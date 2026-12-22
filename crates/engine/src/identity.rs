use std::{
    cell::Cell,
    fmt, io,
    sync::{Arc, PoisonError, RwLock},
};

use peekwire_core::wildcard;
use rustls::{
    ClientConfig, SignatureScheme,
    client::{ResolvesClientCert, Resumption},
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
    sign::CertifiedKey,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

use crate::event::ClientCertificate;

/// A certificate that servers on some hosts want to see from their clients.
#[derive(Clone)]
pub struct ClientIdentity {
    hosts: String,
    key: Arc<CertifiedKey>,
}

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("there is no certificate in it")]
    NoCertificate,
    #[error("there is no private key in it, or the key has a password")]
    NoKey,
    #[error("the certificate and the private key do not belong together")]
    Mismatch,
    #[error("the private key cannot be used: {0}")]
    Key(rustls::Error),
}

impl ClientIdentity {
    /// From PEM text with a certificate, any intermediate ones, and its key.
    /// `hosts` is a pattern such as `*.example.com`.
    pub fn from_pem(hosts: &str, pem: &str) -> Result<Self, IdentityError> {
        let certs: Vec<_> = CertificateDer::pem_slice_iter(pem.as_bytes())
            .filter_map(Result::ok)
            .collect();
        if certs.is_empty() {
            return Err(IdentityError::NoCertificate);
        }
        let key = PrivateKeyDer::from_pem_slice(pem.as_bytes());
        let key = key.map_err(|_| IdentityError::NoKey)?;
        let key = CertifiedKey::from_der(certs, key, &aws_lc_rs::default_provider());
        let key = key.map_err(|error| match error {
            rustls::Error::InconsistentKeys(_) => IdentityError::Mismatch,
            error => IdentityError::Key(error),
        })?;
        Ok(Self {
            hosts: hosts.trim().to_ascii_lowercase(),
            key: Arc::new(key),
        })
    }
}

/// Client certificates by host. Can be changed while they are in use.
#[derive(Default)]
pub struct ClientIdentities(RwLock<Vec<ClientIdentity>>);

impl ClientIdentities {
    pub fn set(&self, identities: Vec<ClientIdentity>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = identities;
    }

    /// The first that fits.
    fn for_host(&self, host: &str) -> Option<Arc<CertifiedKey>> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let identities = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let found = identities
            .iter()
            .find(|identity| wildcard(&identity.hosts, &host).is_some());
        found.map(|identity| identity.key.clone())
    }
}

struct Handshake {
    key: Option<Arc<CertifiedKey>>,
    outcome: Cell<ClientCertificate>,
}

tokio::task_local! {
    /// The handshake that is running. rustls resumes sessions only between
    /// configurations with the same resolver, so there is one for all hosts.
    static HANDSHAKE: Handshake;
}

struct Resolver;

impl fmt::Debug for Resolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Resolver")
    }
}

impl ResolvesClientCert for Resolver {
    fn resolve(&self, _: &[&[u8]], schemes: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        HANDSHAKE
            .try_with(|handshake| {
                let key = handshake.key.clone();
                let key = key.filter(|key| key.key.choose_scheme(schemes).is_some());
                handshake.outcome.set(match key {
                    Some(_) => ClientCertificate::Sent,
                    None => ClientCertificate::Missing,
                });
                key
            })
            .ok()
            .flatten()
    }

    fn has_certs(&self) -> bool {
        true
    }
}

/// Speaks TLS with servers.
#[derive(Clone)]
pub(crate) struct ServerTls {
    /// Verifies server certificates. ALPN is filled in per connection.
    config: Arc<ClientConfig>,
    identities: Arc<ClientIdentities>,
}

impl ServerTls {
    pub(crate) fn new(mut config: ClientConfig, identities: Arc<ClientIdentities>) -> Self {
        config.client_auth_cert_resolver = Arc::new(Resolver);
        Self {
            config: Arc::new(config),
            identities,
        }
    }

    pub(crate) fn provider(&self) -> &Arc<rustls::crypto::CryptoProvider> {
        self.config.crypto_provider()
    }

    pub(crate) async fn connect<E>(
        &self,
        host: &str,
        alpn: Vec<Vec<u8>>,
        stream: E,
    ) -> io::Result<(TlsStream<E>, ClientCertificate)>
    where
        E: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
        let mut config = ClientConfig::clone(&self.config);
        config.alpn_protocols = alpn;
        let key = self.identities.for_host(host);
        if key.is_some() {
            // An earlier session may have begun without the certificate.
            config.resumption = Resumption::disabled();
        }
        let handshake = Handshake {
            key,
            outcome: Cell::new(ClientCertificate::NotAsked),
        };
        HANDSHAKE
            .scope(handshake, async {
                let stream = TlsConnector::from(Arc::new(config))
                    .connect(name, stream)
                    .await;
                let outcome = HANDSHAKE.with(|handshake| handshake.outcome.get());
                match stream {
                    Ok(stream) => Ok((stream, outcome)),
                    Err(error) if outcome == ClientCertificate::Missing => {
                        Err(io::Error::other(format!(
                            "{error}. The server wants a client certificate, and none is set up for this host"
                        )))
                    }
                    Err(error) => Err(error),
                }
            })
            .await
    }
}
