use std::{
    fmt::Display,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use rama::{
    Service,
    error::BoxError,
    extensions::{Extensions, ExtensionsRef},
    io::{Bridge, BridgeIo, Io},
    net::client::ConnectorTarget,
    tls::rustls::{client::TlsStream as ServerStream, server},
};
use rustls::{ServerConfig, crypto::CryptoProvider, server::Acceptor, sign::SingleCertAndKey};
use tokio::time::timeout;
use tokio_rustls::{LazyConfigAcceptor, StartHandshake};

use crate::{
    ca::CertAuthority,
    capture::Intercepted,
    connect::{ServerSide, client, connect_tls, http_version, target},
    devices::{Devices, Peer},
    event::{Event, FlowId, Recorder, ServerConnection, Target, TlsSide},
    identity::ServerTls,
    local::local_addr,
    rejection::{Rejection, Rejections},
    rules::Rules,
    send::Own,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Terminates TLS on both sides and hands the plaintext streams to `inner`.
///
/// The server handshake runs first, so the client is only ever offered the
/// protocol the server really speaks.
#[derive(Clone)]
pub(crate) struct TlsIntercept<S, O> {
    pub(crate) terminate: Terminate,
    pub(crate) server_tls: ServerTls,
    pub(crate) rejections: Arc<Rejections>,
    pub(crate) devices: Arc<Devices>,
    pub(crate) rules: Arc<Rules>,
    pub(crate) recorder: Arc<dyn Recorder>,
    pub(crate) inner: S,
    /// Serves an application without a connection to its server.
    pub(crate) alone: O,
}

/// Uses only the side of the application.
#[derive(Clone)]
pub(crate) struct TlsAlone<S, O>(pub(crate) TlsIntercept<S, O>);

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

type PlaintextBridge<I, E> = BridgeIo<server::TlsStream<I>, ServerStream<E>>;

/// Speaks TLS with applications, as whatever server they ask for.
#[derive(Clone)]
pub(crate) struct Terminate {
    pub(crate) ca: Arc<CertAuthority>,
    pub(crate) provider: Arc<CryptoProvider>,
}

/// A client that said what it wants, and waits for an answer.
struct Hello<I> {
    start: StartHandshake<I>,
    host: String,
    /// The protocols it offers, minus those we cannot relay.
    offered: Vec<Vec<u8>>,
}

impl<I: Io + Unpin + ExtensionsRef> Hello<I> {
    async fn read(ingress: I) -> Result<Self, Failure> {
        // Used when the client sends no SNI, as with bare IP addresses. On a
        // reverse port, it asked for the address that it reached.
        let extensions = ingress.extensions();
        let fallback = match extensions.get_ref::<ConnectorTarget>() {
            Some(target) => Some(target.host().to_string()),
            None => local_addr(extensions).map(|addr| addr.ip().to_string()),
        };
        let start = LazyConfigAcceptor::new(Acceptor::default(), ingress)
            .await
            .map_err(|e| Failure::new(None, TlsSide::Client, e))?;
        let hello = start.client_hello();
        let host = hello
            .server_name()
            .map(str::to_owned)
            .or(fallback)
            .ok_or_else(|| Failure::new(None, TlsSide::Client, "no server name"))?;
        let offered = hello
            .alpn()
            .into_iter()
            .flatten()
            .filter(|p| matches!(*p, b"h2" | b"http/1.1"))
            .map(<[u8]>::to_vec)
            .collect();
        Ok(Self {
            start,
            host,
            offered,
        })
    }

    async fn answer(
        self,
        terminate: &Terminate,
        alpn: Vec<Vec<u8>>,
    ) -> Result<server::TlsStream<I>, Failure> {
        let failed = |e: &dyn Display| Failure::new(self.host.clone(), TlsSide::Client, e);
        let leaf = terminate.ca.leaf_for(&self.host).map_err(|e| failed(&e))?;
        let mut config = ServerConfig::builder_with_provider(terminate.provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| failed(&e))?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(leaf)));
        config.alpn_protocols = alpn;
        let stream = self
            .start
            .into_stream(Arc::new(config))
            .await
            .map_err(|e| {
                let mut failure = Failure::new(self.host.clone(), TlsSide::Client, &e);
                failure.answer = Some(e);
                failure
            })?;
        let stream = server::TlsStream::new(stream);
        stream.extensions().insert(Intercepted);
        Ok(stream)
    }
}

/// How a handshake can end well.
enum Plaintext<I, E> {
    Both(Box<PlaintextBridge<I, E>>),
    /// The server refused, but rules may answer in its place.
    ClientOnly(Box<server::TlsStream<I>>),
}

impl<S, O> TlsIntercept<S, O> {
    async fn handshake<I, E>(&self, ingress: I, egress: E) -> Result<Plaintext<I, E>, Failure>
    where
        I: Io + Unpin + ExtensionsRef,
        E: Io + Unpin + ExtensionsRef,
    {
        let hello = Hello::read(ingress).await?;
        let offered = hello.offered.clone();
        let connected = connect_tls(&self.server_tls, &hello.host, offered, egress).await;
        let (egress, tls) = match connected {
            Ok(connected) => connected,
            Err(_) if self.rules.may_answer(&hello.host) => {
                let offered = hello.offered.clone();
                let ingress = hello.answer(&self.terminate, offered).await?;
                return Ok(Plaintext::ClientOnly(Box::new(ingress)));
            }
            Err(error) => return Err(Failure::new(hello.host, TlsSide::Server, error)),
        };
        let version = http_version(&egress);
        let selected = egress.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
        let ingress = hello
            .answer(&self.terminate, selected.into_iter().collect())
            .await?;
        let egress = ServerStream::new(egress);
        egress.extensions().insert(version);
        let connection = ingress.extensions().get_ref::<ServerSide>().map(|side| {
            ServerSide::new(ServerConnection {
                tls: Some(tls),
                ..ServerConnection::clone(&side.connection)
            })
        });
        if let Some(connection) = connection {
            ingress.extensions().insert(connection);
        }
        Ok(Plaintext::Both(Box::new(Bridge::io(ingress, egress))))
    }

    /// Remember that an application accepts our certificate.
    async fn accepted(&self, extensions: &Extensions) {
        if extensions.get_ref::<Own>().is_some() {
            return;
        }
        // Reverse ports have none.
        if let Some(target) = extensions.get_ref::<ConnectorTarget>() {
            let host = target.host().to_string();
            self.rejections.succeeded(client(extensions), &host).await;
        }
        self.devices.accepted(Peer::from(extensions));
    }

    /// Record why a handshake failed, and give up on an application that keeps
    /// refusing our certificate.
    async fn failed(&self, failure: Failure, extensions: &Extensions, elapsed: Duration) {
        let client = client(extensions);
        let target = target(extensions.get_ref());
        self.recorder.record(Event::TlsFailed {
            id: FlowId::next(),
            client,
            target: Target {
                host: failure.host.unwrap_or_else(|| target.host.clone()),
                port: target.port,
            },
            side: failure.side,
            error: failure.error,
            elapsed,
        });
        // Own requests accept it everywhere, and a reverse port never passes on.
        let counts = extensions.get_ref::<Own>().is_none()
            && extensions.get_ref::<ConnectorTarget>().is_some();
        let trusts = self.devices.trusts(Peer::from(extensions));
        if let Some(answer) = failure.answer.filter(|_| counts)
            && let Some(Rejection { host, app }) = self
                .rejections
                .failed(client, trusts, &target.host, &answer)
                .await
        {
            self.recorder.record(Event::HostRejected { host, app });
        }
    }
}

impl<S, O, I, E> Service<Bridge<I, E>> for TlsIntercept<S, O>
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
    S: Service<PlaintextBridge<I, E>, Output = (), Error: Into<BoxError>>,
    O: Service<server::TlsStream<I>, Error: Into<BoxError>>,
{
    type Output = ();
    type Error = BoxError;

    async fn serve(&self, Bridge { ingress, egress }: Bridge<I, E>) -> Result<(), BoxError> {
        let extensions = ingress.extensions().clone();
        let started = Instant::now();
        let result = timeout(HANDSHAKE_TIMEOUT, self.handshake(ingress, egress))
            .await
            .unwrap_or_else(|e| Err(Failure::new(None, TlsSide::Client, e)));
        match result {
            Ok(plaintext) => {
                self.accepted(&extensions).await;
                match plaintext {
                    Plaintext::Both(bridge) => self.inner.serve(*bridge).await.map_err(Into::into),
                    Plaintext::ClientOnly(ingress) => self
                        .alone
                        .serve(*ingress)
                        .await
                        .map(drop)
                        .map_err(Into::into),
                }
            }
            Err(failure) => {
                self.failed(failure, &extensions, started.elapsed()).await;
                Ok(())
            }
        }
    }
}

impl<S, O, I> Service<I> for TlsAlone<S, O>
where
    I: Io + Unpin + ExtensionsRef,
    S: Clone + Send + Sync + 'static,
    O: Service<server::TlsStream<I>, Error: Into<BoxError>>,
{
    type Output = ();
    type Error = BoxError;

    async fn serve(&self, ingress: I) -> Result<(), BoxError> {
        let extensions = ingress.extensions().clone();
        let started = Instant::now();
        let handshake = async {
            let hello = Hello::read(ingress).await?;
            let offered = hello.offered.clone();
            hello.answer(&self.0.terminate, offered).await
        };
        let result = timeout(HANDSHAKE_TIMEOUT, handshake)
            .await
            .unwrap_or_else(|e| Err(Failure::new(None, TlsSide::Client, e)));
        match result {
            Ok(ingress) => {
                self.0.accepted(&extensions).await;
                let served = self.0.alone.serve(ingress).await;
                served.map(drop).map_err(Into::into)
            }
            Err(failure) => {
                let elapsed = started.elapsed();
                self.0.failed(failure, &extensions, elapsed).await;
                Ok(())
            }
        }
    }
}
