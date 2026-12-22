use std::{env, io::Write};

use aws_lc_rs::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};

use super::Trust;
use crate::{PlatformError, run};

const TOOL: &str = "/usr/bin/security";

pub(super) fn trust(pem: &str, _der: &[u8]) -> Result<Trust, PlatformError> {
    let file = file(pem)?;
    // The certificate is its own issuer, so it verifies exactly if it is trusted.
    let verified = run(
        TOOL,
        &["verify-cert", "-l", "-L", "-p", "ssl", "-c", file.path()],
    );
    Ok(if verified.is_ok() {
        Trust::Trusted
    } else {
        Trust::Untrusted
    })
}

pub(super) fn install(pem: &str, _der: &[u8]) -> Result<(), PlatformError> {
    let file = file(pem)?;
    let keychain = keychain();
    let args = [
        "add-trusted-cert",
        "-r",
        "trustRoot",
        "-k",
        &keychain,
        file.path(),
    ];
    run(TOOL, &args).map(drop)
}

pub(super) fn remove(_pem: &str, der: &[u8]) -> Result<(), PlatformError> {
    let hash: String = digest(&SHA1_FOR_LEGACY_USE_ONLY, der)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    // `-t` also removes the user's trust setting.
    run(
        TOOL,
        &["delete-certificate", "-Z", &hash, "-t", &keychain()],
    )
    .map(drop)
}

fn keychain() -> String {
    let home = env::var("HOME").unwrap_or_default();
    format!("{home}/Library/Keychains/login.keychain-db")
}

/// The tool only reads certificates from files. This one is removed on drop.
struct CertFile {
    file: tempfile::NamedTempFile,
}

impl CertFile {
    fn path(&self) -> &str {
        // Temporary folders of macOS have plain ASCII names.
        self.file.path().to_str().unwrap_or_default()
    }
}

fn file(pem: &str) -> Result<CertFile, PlatformError> {
    let mut file = tempfile::Builder::new().suffix(".pem").tempfile()?;
    file.write_all(pem.as_bytes())?;
    Ok(CertFile { file })
}
