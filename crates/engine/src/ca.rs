use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::{
    crypto::aws_lc_rs::sign::any_supported_type,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
    sign::CertifiedKey,
};
use time::{Duration, OffsetDateTime};

const CA_NAME: &str = "PeekWire Local CA";
/// Apple platforms reject leaf certificates valid for more than 398 days.
const LEAF_VALIDITY: Duration = Duration::days(365);
/// Tolerates clients whose clock is behind.
const BACKDATE: Duration = Duration::days(2);
/// Bounds the cache; it is simply cleared when full.
const MAX_CACHED_LEAVES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum CaError {
    #[error("certificate error: {0}")]
    Certificate(#[from] rcgen::Error),
    #[error("signing key error: {0}")]
    Key(#[from] rustls::Error),
}

/// The local root certificate, which signs a leaf for every intercepted host.
pub struct CertAuthority {
    issuer: Issuer<'static, KeyPair>,
    cert_pem: String,
    leaf_key: KeyPair,
    leaves: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl CertAuthority {
    /// Create a new root with a fresh random key.
    pub fn generate() -> Result<Self, CaError> {
        let now = OffsetDateTime::now_utc();
        let mut params = CertificateParams::default();
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, CA_NAME);
        name.push(DnType::OrganizationName, "PeekWire");
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.not_before = now - BACKDATE;
        params.not_after = now + Duration::days(3650);

        let key = KeyPair::generate()?;
        let cert_pem = params.self_signed(&key)?.pem();
        Self::build(Issuer::new(params, key), cert_pem)
    }

    /// Load a root saved from [`cert_pem`](Self::cert_pem) and [`key_pem`](Self::key_pem).
    pub fn from_pem(cert_pem: &str, key_pem: &str) -> Result<Self, CaError> {
        let key = KeyPair::from_pem(key_pem)?;
        Self::build(
            Issuer::from_ca_cert_pem(cert_pem, key)?,
            cert_pem.to_owned(),
        )
    }

    fn build(issuer: Issuer<'static, KeyPair>, cert_pem: String) -> Result<Self, CaError> {
        Ok(Self {
            issuer,
            cert_pem,
            leaf_key: KeyPair::generate()?,
            leaves: Mutex::default(),
        })
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    /// The private key. Whoever holds it can impersonate any site to this machine.
    pub fn key_pem(&self) -> String {
        self.issuer.key().serialize_pem()
    }

    pub(crate) fn leaf_for(&self, host: &str) -> Result<Arc<CertifiedKey>, CaError> {
        if let Some(leaf) = self.lock_leaves().get(host) {
            return Ok(leaf.clone());
        }
        let leaf = Arc::new(self.issue(host)?);
        let mut leaves = self.lock_leaves();
        if leaves.len() >= MAX_CACHED_LEAVES {
            leaves.clear();
        }
        leaves.insert(host.to_owned(), leaf.clone());
        Ok(leaf)
    }

    fn lock_leaves(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<CertifiedKey>>> {
        // Every update is a single insert or clear, so a poisoned map is still valid.
        self.leaves.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn issue(&self, host: &str) -> Result<CertifiedKey, CaError> {
        let now = OffsetDateTime::now_utc();
        // Puts IP addresses in an IP entry and everything else in a DNS entry.
        let mut params = CertificateParams::new(vec![host.to_owned()])?;
        let mut name = DistinguishedName::new();
        // A common name is limited to 64 characters; clients only read the SAN.
        if host.len() <= 64 {
            name.push(DnType::CommonName, host);
        }
        params.distinguished_name = name;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        params.not_before = now - BACKDATE;
        params.not_after = now + LEAF_VALIDITY - BACKDATE;

        let cert = params.signed_by(&self.leaf_key, &self.issuer)?;
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.leaf_key.serialize_der()));
        Ok(CertifiedKey::new(
            vec![cert.der().clone()],
            any_supported_type(&key)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reloaded_root_keeps_its_certificate_and_key() {
        let ca = CertAuthority::generate().unwrap();
        let loaded = CertAuthority::from_pem(ca.cert_pem(), &ca.key_pem()).unwrap();
        assert_eq!(loaded.cert_pem(), ca.cert_pem());
        assert_eq!(loaded.key_pem(), ca.key_pem());
    }

    #[test]
    fn every_root_has_its_own_key() {
        let (a, b) = (
            CertAuthority::generate().unwrap(),
            CertAuthority::generate().unwrap(),
        );
        assert_ne!(a.key_pem(), b.key_pem());
    }

    #[test]
    fn leaves_are_cached_per_host() {
        let ca = CertAuthority::generate().unwrap();
        let first = ca.leaf_for("example.com").unwrap();
        assert!(Arc::ptr_eq(&first, &ca.leaf_for("example.com").unwrap()));
        assert_ne!(first.cert, ca.leaf_for("example.org").unwrap().cert);
    }
}
