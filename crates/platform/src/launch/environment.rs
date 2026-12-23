//! Most command line tools take their proxy and certificates from variables.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use rustls_pki_types::CertificateDer;

use super::Launcher;
use crate::{PlatformError, private::to_pem};

impl Launcher<'_> {
    /// The variables that send a program through PeekWire. Writes the files
    /// that they name.
    pub fn environment(&self) -> Result<Vec<(&'static str, String)>, PlatformError> {
        let dir = self.dir.join("terminal");
        fs::create_dir_all(&dir)?;
        #[cfg(windows)]
        let dir = short(dir);
        let ours = dir.join("peekwire-ca.pem");
        write(&ours, self.cert_pem)?;
        // Most tools can only replace their list. Hosts that are not decrypted
        // still show certificates of the usual authorities.
        let all = dir.join("all-certificates.pem");
        write(&all, &(usual_certificates() + self.cert_pem))?;

        let proxy = format!("http://{}", self.proxy);
        let mut variables: Vec<(&'static str, String)> = Vec::new();
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            variables.push((name, proxy.clone()));
        }
        // Windows does not tell these apart from the ones above.
        if cfg!(unix) {
            for name in ["http_proxy", "https_proxy", "all_proxy"] {
                variables.push((name, proxy.clone()));
            }
            variables.push(("no_proxy", String::new()));
        }
        variables.push(("NO_PROXY", String::new()));
        for name in [
            "SSL_CERT_FILE",
            "CURL_CA_BUNDLE",
            "REQUESTS_CA_BUNDLE",
            "PIP_CERT",
            "GIT_SSL_CAINFO",
            "CARGO_HTTP_CAINFO",
            "AWS_CA_BUNDLE",
        ] {
            variables.push((name, text(&all)));
        }
        for name in ["NODE_EXTRA_CA_CERTS", "DENO_CERT"] {
            variables.push((name, text(&ours)));
        }
        variables.push(("NODE_USE_ENV_PROXY", "1".to_owned()));
        if cfg!(windows) {
            self.add_for_windows(&dir, &all, &mut variables)?;
        }
        Ok(variables)
    }

    /// The TLS of Windows only looks at files if it is told to, and wants to ask
    /// the issuer whether a certificate was revoked.
    fn add_for_windows(
        &self,
        dir: &Path,
        all: &Path,
        variables: &mut Vec<(&'static str, String)>,
    ) -> Result<(), PlatformError> {
        for (name, value) in [
            ("CARGO_HTTP_CHECK_REVOKE", "false"),
            ("GIT_CONFIG_COUNT", "2"),
            ("GIT_CONFIG_KEY_0", "http.schannelUseSSLCAInfo"),
            ("GIT_CONFIG_VALUE_0", "true"),
            ("GIT_CONFIG_KEY_1", "http.schannelCheckRevoke"),
            ("GIT_CONFIG_VALUE_1", "false"),
        ] {
            variables.push((name, value.to_owned()));
        }
        // No variable is enough for curl, but one can name a folder with settings.
        let usual = usual_curl_settings()
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_default();
        let path = text(all).replace('\\', "/");
        let settings = format!("{usual}\ncacert = \"{path}\"\nssl-revoke-best-effort\n");
        write(&dir.join(".curlrc"), &settings)?;
        variables.push(("CURL_HOME", text(dir)));
        Ok(())
    }
}

/// What the user already told curl.
fn usual_curl_settings() -> Option<PathBuf> {
    let names = [".curlrc", "_curlrc"];
    ["CURL_HOME", "HOME", "USERPROFILE", "APPDATA"]
        .iter()
        .filter_map(env::var_os)
        .flat_map(|dir| names.map(|name| Path::new(&dir).join(name)))
        // Unless PeekWire itself was started from such a terminal.
        .find(|path| path.is_file() && !path.with_file_name("peekwire-ca.pem").exists())
}

/// The authorities that this system trusts, as PEM text.
fn usual_certificates() -> String {
    let found = rustls_native_certs::load_native_certs().certs;
    let pem = |cert: &CertificateDer| to_pem("CERTIFICATE", cert);
    found.iter().map(pem).collect()
}

/// Some programs, such as curl, cannot open paths with letters that are missing in
/// the old character set of this Windows. Folders have a short name without them,
/// unless the disk does not keep those.
#[cfg(windows)]
fn short(path: PathBuf) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    if path.as_os_str().is_ascii() {
        return path;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut short = [0; 1024];
    // SAFETY: the path ends with a zero, and the length is that of the buffer.
    #[allow(unsafe_code)]
    let length =
        unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), short.len() as u32) };
    match short.get(..length as usize) {
        Some(short) if !short.is_empty() => std::ffi::OsString::from_wide(short).into(),
        _ => path,
    }
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

/// Started programs may be reading the file, so it is only touched if it changes.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    fs::write(path, text)
}
