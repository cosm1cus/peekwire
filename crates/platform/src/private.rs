//! Files that only the user may read.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use p12_keystore::{KeyStore, Pkcs12ImportPolicy};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};

pub(crate) fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Write a new file that only the user can read. On Windows, the user's data
/// folder ensures that.
pub(crate) fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(text.as_bytes())
}

/// Keep a secret in a file of its own. `None` removes it.
pub fn save_secret(dir: &Path, name: &str, text: Option<&str>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(name);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    match text {
        Some(text) => write_new(&path, text),
        None => Ok(()),
    }
}

pub fn load_secret(dir: &Path, name: &str) -> io::Result<Option<String>> {
    read(&dir.join(name))
}

#[derive(Debug, thiserror::Error)]
pub enum CertificateFileError {
    #[error("cannot read the file: {0}")]
    Io(#[from] io::Error),
    #[error("the password is wrong")]
    Password,
    #[error("the file has a password")]
    NeedsPassword,
    #[error("there is no certificate with a private key in it")]
    Empty,
    #[error("this is neither a .p12 or .pfx file nor PEM text")]
    Unknown,
}

/// Real ones are a few kilobytes.
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// Read a client certificate and its key as PEM text from a `.p12`, `.pfx` or
/// PEM file.
pub fn read_certificate(path: &Path, password: &str) -> Result<String, CertificateFileError> {
    if fs::metadata(path)?.len() > MAX_FILE {
        return Err(CertificateFileError::Unknown);
    }
    let data = fs::read(path)?;
    if let Ok(text) = std::str::from_utf8(&data)
        && text.contains("-----BEGIN ")
    {
        return Ok(text.to_owned());
    }
    // Every such file is one ASN.1 sequence.
    if data.first() != Some(&0x30) {
        return Err(CertificateFileError::Unknown);
    }
    let store = KeyStore::from_pkcs12(&data, password, Pkcs12ImportPolicy::Relaxed);
    let store = store.map_err(|error| match error {
        p12_keystore::error::Error::MacError(_) if password.is_empty() => {
            CertificateFileError::NeedsPassword
        }
        p12_keystore::error::Error::MacError(_) => CertificateFileError::Password,
        _ => CertificateFileError::Unknown,
    })?;
    let (_, chain) = store
        .private_key_chain()
        .filter(|(_, chain)| !chain.certs().is_empty())
        .ok_or(CertificateFileError::Empty)?;
    let mut pem = to_pem(
        "PRIVATE KEY",
        PrivatePkcs8KeyDer::from(chain.key().as_der()).secret_pkcs8_der(),
    );
    for cert in chain.certs() {
        pem.push_str(&to_pem("CERTIFICATE", &CertificateDer::from(cert.as_der())));
    }
    Ok(pem)
}

pub(crate) fn to_pem(kind: &str, der: &[u8]) -> String {
    use base64::{Engine, prelude::BASE64_STANDARD};
    let text = BASE64_STANDARD.encode(der);
    let mut pem = format!("-----BEGIN {kind}-----\n");
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let (line, after) = rest.split_at(rest.len().min(64));
        pem.push_str(line);
        pem.push('\n');
        rest = after;
    }
    pem + &format!("-----END {kind}-----\n")
}

#[cfg(test)]
mod tests {
    use p12_keystore::{Certificate, KeyStoreEntry, PrivateKey, PrivateKeyChain};
    use peekwire_engine::ClientIdentity;

    use super::*;

    #[test]
    fn certificates_come_from_files_with_a_password() {
        let made = rcgen::generate_simple_self_signed(["client".to_owned()]).unwrap();
        let key = PrivateKey::from_der(&made.signing_key.serialize_der()).unwrap();
        let cert = Certificate::from_der(made.cert.der()).unwrap();
        let mut store = KeyStore::new();
        let chain = PrivateKeyChain::new(vec![1], key, [cert]);
        store.add_entry("me", KeyStoreEntry::PrivateKeyChain(chain));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("me.p12");
        fs::write(&file, store.writer("letmein").write().unwrap()).unwrap();

        let pem = read_certificate(&file, "letmein").unwrap();
        ClientIdentity::from_pem("*", &pem).unwrap();
        let error = |password| read_certificate(&file, password).unwrap_err();
        assert!(matches!(error("wrong"), CertificateFileError::Password));
        assert!(matches!(error(""), CertificateFileError::NeedsPassword));

        fs::write(&file, &pem).unwrap();
        assert_eq!(read_certificate(&file, "").unwrap(), pem);
        for other in [&b"hello"[..], b"", b"\x30\x03abc"] {
            fs::write(&file, other).unwrap();
            let error = read_certificate(&file, "").unwrap_err();
            assert!(matches!(error, CertificateFileError::Unknown), "{error}");
        }
    }

    #[test]
    fn secrets_are_replaced_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let load = || load_secret(dir.path(), "x").unwrap();
        assert_eq!(load(), None);
        for text in [Some("one"), Some("2"), None, None] {
            save_secret(dir.path(), "x", text).unwrap();
            assert_eq!(load().as_deref(), text);
        }
    }
}
