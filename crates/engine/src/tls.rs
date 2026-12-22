use std::{fmt::Display, sync::Arc, time::Duration};

use rama::{
    Service,
    extensions::ExtensionsRef,
    http::{Version, conn::TargetHttpVersion},
    io::{Bridge, BridgeIo, Io},
    net::client::ConnectorTarget,
    tls::rustls::{client, server},
};
use rustls::{
    ClientConfig, ServerConfig, pki_types::ServerName, server::Acceptor, sign::SingleCertAndKey,
};
use tokio::time::timeout;
use tokio_rustls::{LazyConfigAcceptor, TlsConnector};

use crate::{
    ca::CertAuthority,
    capture::Intercepted,
    event::{Event, Recorder, TlsSide},
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Terminates TLS on both sides and hands the plaintext streams to `inner`.
///
/// The server handshake runs first, so the client is only ever offered the
/// protocol the server really speaks.
#[derive(Clone)]
pub(crate) struct TlsIntercept<S> {
    pub(crate) ca: Arc<CertAuthority>,
    /// Verifies server certificates. ALPN is filled in per connection.
    pub(crate) client_config: Arc<ClientConfig>,
    pub(crate) recorder: Arc<dyn Recorder>,
    pub(crate) inner: S,
}

struct Failure {
    host: String,
    side: TlsSide,
    error: String,
}

impl Failure {
    fn new(host: &str, side: TlsSide, error: impl Display) -> Self {
        Self {
            host: host.to_owned(),
            side,
            error: error.to_string(),
        }
    }
}

type PlaintextBridge<I, E> = BridgeIo<server::TlsStream<I>, client::TlsStream<E>>;

impl<S> TlsIntercept<S> {
    async fn handshake<I, E>(&self, ingress: I, egress: E) -> Result<PlaintextBridge<I, E>, Failure>
    where
        I: Io + Unpin + ExtensionsRef,
        E: Io + Unpin + ExtensionsRef,
    {
        // Used when the client sends no SNI, as with bare IP addresses.
        let fallback = ingress
            .extensions()
            .get_ref::<ConnectorTarget>()
            .map(|target| target.host().to_string());
        let start = LazyConfigAcceptor::new(Acceptor::default(), ingress)
            .await
            .map_err(|e| Failure::new(fallback.as_deref().unwrap_or("?"), TlsSide::Client, e))?;
        let hello = start.client_hello();
        let host = hello
            .server_name()
            .map(str::to_owned)
            .or(fallback)
            .ok_or_else(|| Failure::new("?", TlsSide::Client, "no server name"))?;
        // Offer the server what the client offered, minus protocols we cannot relay.
        let offered: Vec<Vec<u8>> = hello
            .alpn()
            .into_iter()
            .flatten()
            .filter(|p| matches!(*p, b"h2" | b"http/1.1"))
            .map(<[u8]>::to_vec)
            .collect();

        let name = ServerName::try_from(host.clone())
            .map_err(|e| Failure::new(&host, TlsSide::Client, e))?;
        let mut client_config = ClientConfig::clone(&self.client_config);
        client_config.alpn_protocols = offered;
        let server_side = TlsConnector::from(Arc::new(client_config))
            .connect(name, egress)
            .await
            .map_err(|e| Failure::new(&host, TlsSide::Server, e))?;
        let selected = server_side.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);

        let leaf = self
            .ca
            .leaf_for(&host)
            .map_err(|e| Failure::new(&host, TlsSide::Client, e))?;
        let mut server_config =
            ServerConfig::builder_with_provider(self.client_config.crypto_provider().clone())
                .with_safe_default_protocol_versions()
                .map_err(|e| Failure::new(&host, TlsSide::Client, e))?
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(SingleCertAndKey::from(leaf)));
        server_config.alpn_protocols = selected.iter().cloned().collect();
        let client_side = start
            .into_stream(Arc::new(server_config))
            .await
            .map_err(|e| Failure::new(&host, TlsSide::Client, e))?;

        let egress = client::TlsStream::new(server_side);
        egress
            .extensions()
            .insert(TargetHttpVersion(match selected.as_deref() {
                Some(b"h2") => Version::HTTP_2,
                _ => Version::HTTP_11,
            }));
        let ingress = server::TlsStream::new(client_side);
        ingress.extensions().insert(Intercepted);
        Ok(Bridge::io(ingress, egress))
    }
}

impl<S, I, E> Service<Bridge<I, E>> for TlsIntercept<S>
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
    S: Service<PlaintextBridge<I, E>, Output = ()>,
{
    type Output = ();
    type Error = S::Error;

    async fn serve(&self, Bridge { ingress, egress }: Bridge<I, E>) -> Result<(), S::Error> {
        let result = timeout(HANDSHAKE_TIMEOUT, self.handshake(ingress, egress))
            .await
            .unwrap_or_else(|e| Err(Failure::new("?", TlsSide::Client, e)));
        match result {
            Ok(bridge) => self.inner.serve(bridge).await,
            Err(Failure { host, side, error }) => {
                self.recorder.record(Event::TlsFailed { host, side, error });
                Ok(())
            }
        }
    }
}
