use schannel::{
    cert_context::CertContext,
    cert_store::{CertAdd, CertStore},
};

use super::Trust;
use crate::PlatformError;

/// Trusted roots of the user, which also shows those of the machine.
const STORE: &str = "ROOT";

pub(super) fn trust(_pem: &str, der: &[u8]) -> Result<Trust, PlatformError> {
    let store = CertStore::open_current_user(STORE)?;
    let found = store.certs().any(|cert| cert.to_der() == der);
    Ok(if found {
        Trust::Trusted
    } else {
        Trust::Untrusted
    })
}

pub(super) fn install(_pem: &str, der: &[u8]) -> Result<(), PlatformError> {
    let mut store = CertStore::open_current_user(STORE)?;
    store.add_cert(&CertContext::new(der)?, CertAdd::ReplaceExisting)?;
    Ok(())
}

pub(super) fn remove(_pem: &str, der: &[u8]) -> Result<(), PlatformError> {
    let store = CertStore::open_current_user(STORE)?;
    for cert in store.certs().filter(|cert| cert.to_der() == der) {
        cert.delete()?;
    }
    Ok(())
}
