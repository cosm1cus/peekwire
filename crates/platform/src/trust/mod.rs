use rustls_pki_types::{CertificateDer, pem::PemObject};
use serde::Serialize;

use crate::PlatformError;

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod os;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Trust {
    Trusted,
    /// On Linux: by the system, but not by Chromium-based browsers, because
    /// `certutil` is missing.
    NotInBrowsers,
    Untrusted,
}

/// Whether applications of this user accept certificates signed by `cert_pem`.
pub fn trust(cert_pem: &str) -> Result<Trust, PlatformError> {
    os::trust(cert_pem, &der(cert_pem)?)
}

/// Make applications of this user accept the certificate. The operating system
/// asks the user to confirm, so this waits for them.
pub fn install_trust(cert_pem: &str) -> Result<(), PlatformError> {
    os::install(cert_pem, &der(cert_pem)?)
}

/// Undo [`install_trust`]. The operating system may ask the user to confirm.
pub fn remove_trust(cert_pem: &str) -> Result<(), PlatformError> {
    os::remove(cert_pem, &der(cert_pem)?)
}

fn der(cert_pem: &str) -> Result<CertificateDer<'static>, PlatformError> {
    CertificateDer::from_pem_slice(cert_pem.as_bytes()).map_err(|_| PlatformError::Certificate)
}
