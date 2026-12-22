use std::{
    fmt::Display,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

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
    connect::{ServerSide, client, target},
    event::{Event, FlowId, Recorder, ServerConnection, Target, TlsSession, TlsSide},
    rejection::{Rejection, Rejections},
    send::is_own,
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
    pub(crate) rejections: Arc<Rejections>,
    pub(crate) recorder: Arc<dyn Recorder>,
    pub(crate) inner: S,
}

struct Failure {
    /// The name the client asked for, if it got that far.
    host: Option<String>,
    side: TlsSide,
    error: String,
    /// What the client answered to our certificate.
    answer: Option<io::Error>,
}

impl Failure {
    fn new(host: impl Into<Option<String>>, side: TlsSide, error: impl Display) -> Self {
        Self {
            host: host.into(),
            side,
            error: error.to_string(),
            answer: None,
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
            .map_err(|e| Failure::new(None, TlsSide::Client, e))?;
        let hello = start.client_hello();
        let host = hello
            .server_name()
            .map(str::to_owned)
            .or(fallback)
            .ok_or_else(|| Failure::new(None, TlsSide::Client, "no server name"))?;
        // Offer the server what the client offered, minus protocols we cannot relay.
        let offered: Vec<Vec<u8>> = hello
            .alpn()
            .into_iter()
            .flatten()
            .filter(|p| matches!(*p, b"h2" | b"http/1.1"))
            .map(<[u8]>::to_vec)
            .collect();

        let name = ServerName::try_from(host.clone())
            .map_err(|e| Failure::new(host.clone(), TlsSide::Client, e))?;
        let mut client_config = ClientConfig::clone(&self.client_config);
        client_config.alpn_protocols = offered;
        let started = Instant::now();
        let server_side = TlsConnector::from(Arc::new(client_config))
            .connect(name, egress)
            .await
            .map_err(|e| Failure::new(host.clone(), TlsSide::Server, e))?;
        let session = server_side.get_ref().1;
        let selected = session.alpn_protocol().map(<[u8]>::to_vec);
        let tls = TlsSession {
            version: session
                .protocol_version()
                .map(|v| v.as_str().unwrap_or("?").replace('_', "."))
                .unwrap_or_default(),
            cipher: session
                .negotiated_cipher_suite()
                .map(|c| format!("{:?}", c.suite()))
                .unwrap_or_default(),
            handshake: started.elapsed(),
        };

        let leaf = self
            .ca
            .leaf_for(&host)
            .map_err(|e| Failure::new(host.clone(), TlsSide::Client, e))?;
        let mut server_config =
            ServerConfig::builder_with_provider(self.client_config.crypto_provider().clone())
                .with_safe_default_protocol_versions()
                .map_err(|e| Failure::new(host.clone(), TlsSide::Client, e))?
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(SingleCertAndKey::from(leaf)));
        server_config.alpn_protocols = selected.iter().cloned().collect();
        let client_side = start
            .into_stream(Arc::new(server_config))
            .await
            .map_err(|e| {
                let mut failure = Failure::new(host.clone(), TlsSide::Client, &e);
                failure.answer = Some(e);
                failure
            })?;

        let egress = client::TlsStream::new(server_side);
        egress
            .extensions()
            .insert(TargetHttpVersion(match selected.as_deref() {
                Some(b"h2") => Version::HTTP_2,
                _ => Version::HTTP_11,
            }));
        let ingress = server::TlsStream::new(client_side);
        ingress.extensions().insert(Intercepted);
        let connection = ingress.extensions().get_ref::<ServerSide>().map(|side| {
            ServerSide::new(ServerConnection {
                tls: Some(tls),
                ..ServerConnection::clone(&side.connection)
            })
        });
        if let Some(connection) = connection {
            ingress.extensions().insert(connection);
        }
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
        let client = client(ingress.extensions());
        let own = is_own(&ingress);
        let target = target(ingress.extensions().get_ref());
        let started = Instant::now();
        let result = timeout(HANDSHAKE_TIMEOUT, self.handshake(ingress, egress))
            .await
            .unwrap_or_else(|e| Err(Failure::new(None, TlsSide::Client, e)));
        match result {
            Ok(bridge) => {
                if !own {
                    self.rejections.succeeded(client, &target.host).await;
                }
                self.inner.serve(bridge).await
            }
            Err(Failure {
                host,
                side,
                error,
                answer,
            }) => {
                self.recorder.record(Event::TlsFailed {
                    id: FlowId::next(),
                    client,
                    target: Target {
                        host: host.unwrap_or_else(|| target.host.clone()),
                        port: target.port,
                    },
                    side,
                    error,
                    elapsed: started.elapsed(),
                });
                if let Some(answer) = answer.filter(|_| !own)
                    && let Some(Rejection { host, app }) =
                        self.rejections.failed(client, &target.host, &answer).await
                {
                    self.recorder.record(Event::HostRejected { host, app });
                }
                Ok(())
            }
        }
    }
}
