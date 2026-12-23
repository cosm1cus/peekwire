use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{Stream, StreamExt, future::Either, stream};
use rama::{
    Service,
    dns::client::{DnsConnector, GlobalDnsResolver, resolver::DnsAddressResolver},
    extensions::{Extension, Extensions, ExtensionsRef},
    http::{Version, conn::TargetHttpVersion},
    io::Io,
    net::{
        ConnectorTargetInputExt,
        address::{Domain, Ipv6AddrWithOptZone},
        client::{
            ConnectRequest, ConnectionError, ConnectionErrorKind, ConnectorService,
            ConnectorTarget, EstablishedClientConnection, EstablishedProxyRoute,
        },
        stream::SocketInfo,
    },
    tcp::{TcpStream, client::service::TcpConnector},
    tls::rustls::client::AutoTlsStream,
};
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

use crate::{
    event::{
        ClientId, Event, FlowId, Opened, Recorder, ServerConnection, ServerUse, Target, TlsSession,
    },
    identity::ServerTls,
    rules::Rules,
    upstream::{Handed, Upstream, UpstreamProxy},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Set on every connection accepted from an application.
#[derive(Debug, Clone, Copy, Extension)]
pub(crate) struct Client(pub(crate) ClientId);

pub(crate) fn client(extensions: &Extensions) -> Option<ClientId> {
    extensions.get_ref::<Client>().map(|client| client.0)
}

pub(crate) fn target(target: Option<&ConnectorTarget>) -> Target {
    match target {
        Some(target) => Target {
            host: target.host().to_string(),
            port: target.port(),
        },
        None => Target {
            host: "?".to_owned(),
            port: 0,
        },
    }
}

/// The server connection, readable from both sides of a tunnel.
#[derive(Debug, Clone, Extension)]
pub(crate) struct ServerSide {
    pub(crate) connection: Arc<ServerConnection>,
    used: Arc<AtomicBool>,
    answered: Arc<AtomicBool>,
}

impl ServerSide {
    pub(crate) fn new(connection: ServerConnection) -> Self {
        Self {
            connection: Arc::new(connection),
            used: Arc::default(),
            answered: Arc::default(),
        }
    }

    /// The server answered a request on this connection.
    pub(crate) fn note_answer(&self) {
        self.answered.store(true, Ordering::Relaxed);
    }

    pub(crate) fn has_answered(&self) -> bool {
        self.answered.load(Ordering::Relaxed)
    }

    /// `first` tells how it was opened if no exchange used it yet.
    pub(crate) fn start_use(&self, first: Opened) -> ServerUse {
        ServerUse {
            connection: self.connection.clone(),
            opened: if self.used.swap(true, Ordering::Relaxed) {
                Opened::Earlier
            } else {
                first
            },
        }
    }
}

/// Put on requests that arrive outside a tunnel: their connection is only
/// opened further down, and reported back through this.
#[derive(Debug, Clone, Default, Extension)]
pub(crate) struct ServerSlot(pub(crate) Arc<OnceLock<ServerSide>>);

/// Put on requests that go to an address of their own instead of through the
/// connection of a tunnel.
#[derive(Debug, Clone, Extension)]
pub(crate) struct Route {
    /// Use TLS, and expect a certificate for this name.
    pub(crate) tls: Option<String>,
    /// The newest version to speak with the server.
    pub(crate) version: Version,
}

/// Put on a connection attempt whose failure does not end the tunnel. Its
/// requests will tell what went wrong.
#[derive(Debug, Clone, Copy, Extension)]
pub(crate) struct Quiet;

/// Finds the address and connects, and measures both.
#[derive(Clone)]
pub(crate) struct Connector {
    pub(crate) recorder: Arc<dyn Recorder>,
    pub(crate) rules: Arc<Rules>,
    pub(crate) upstream: Arc<Upstream>,
}

impl Connector {
    async fn open<Input>(
        &self,
        input: Input,
        resolver: TimedResolver,
    ) -> Result<
        (
            EstablishedClientConnection<TcpStream, Input>,
            ServerConnection,
        ),
        ConnectionError,
    >
    where
        Input: ConnectorTargetInputExt + Send + 'static,
        DnsConnector<TcpConnector, TimedResolver>: ConnectorService<Input, Connection = TcpStream>,
    {
        let started = resolver.started;
        let target = target(input.connector_target().as_ref());
        let handed = input.extensions().get_ref::<Handed>().cloned();
        let upstream = match &handed {
            Some(Handed(proxy)) => Some(proxy.clone()),
            None => self.upstream.for_host(&target.host),
        };
        if let Some(proxy) = upstream {
            let host = match resolver.fixed {
                Some(address) => address.to_string(),
                None => target.host,
            };
            let opening = through(&proxy, &host, target.port, handed.is_some());
            let (conn, dns) = timeout(CONNECT_TIMEOUT, opening)
                .await
                .map_err(|e| ConnectionError::transport(e, ConnectionErrorKind::Timeout))??;
            if let Some(address) = handed.and_then(|handed| handed.address()) {
                let route = EstablishedProxyRoute::Forward(address);
                conn.extensions().insert(route);
            }
            let address = conn.extensions().get_ref::<SocketInfo>();
            let connection = ServerConnection {
                address: address.map(|info| info.peer_addr().into()),
                dns,
                connect: started.elapsed().saturating_sub(dns.unwrap_or_default()),
                tls: None,
                proxy: Some(proxy.address()),
            };
            return Ok((EstablishedClientConnection { input, conn }, connection));
        }
        let resolved = resolver.resolved.clone();
        let connector = DnsConnector::with_resolver(TcpConnector::new(), resolver);
        let established = timeout(CONNECT_TIMEOUT, connector.connect(input))
            .await
            .map_err(|e| ConnectionError::transport(e, ConnectionErrorKind::Timeout))??;
        let dns = resolved.get().copied();
        let address = established.conn.extensions().get_ref::<SocketInfo>();
        let connection = ServerConnection {
            address: address.map(|info| info.peer_addr().into()),
            dns,
            connect: started.elapsed().saturating_sub(dns.unwrap_or_default()),
            tls: None,
            proxy: None,
        };
        Ok((established, connection))
    }

    fn resolver<Input: ConnectorTargetInputExt>(&self, input: &Input) -> TimedResolver {
        let target = target(input.connector_target().as_ref());
        TimedResolver::new(self.rules.address_of(&target.host, target.port))
    }
}

/// Connect to another proxy, and unless it gets the request itself, through it
/// to a server. Also tells how long it took to find the proxy's address.
async fn through(
    proxy: &UpstreamProxy,
    host: &str,
    port: u16,
    is_handed: bool,
) -> Result<(TcpStream, Option<Duration>), ConnectionError> {
    let place: ConnectorTarget = proxy.address().parse().map_err(|_| {
        let error = io::Error::other(format!("{} is not an address", proxy.address()));
        ConnectionError::transport(error, ConnectionErrorKind::InvalidInput)
    })?;
    let resolver = TimedResolver::new(None);
    let resolved = resolver.resolved.clone();
    let request = ConnectRequest::for_target(place, Extensions::new());
    let connected = DnsConnector::with_resolver(TcpConnector::new(), resolver)
        .connect(request)
        .await;
    let mut conn = match connected {
        Ok(established) => established.conn,
        Err(error) => {
            let kind = error.kind();
            let text = format!(
                "cannot reach the proxy {}: {}",
                proxy.address(),
                describe(&error)
            );
            return Err(ConnectionError::transport(io::Error::other(text), kind));
        }
    };
    if !is_handed {
        let opened = proxy.open(&mut conn, host, port).await;
        opened.map_err(|e| ConnectionError::transport(e, ConnectionErrorKind::Rejected))?;
    }
    Ok((conn, resolved.get().copied()))
}

impl<Input> Service<Input> for Connector
where
    Input: ConnectorTargetInputExt + Send + 'static,
    DnsConnector<TcpConnector, TimedResolver>: ConnectorService<Input, Connection = TcpStream>,
{
    type Output = EstablishedClientConnection<TcpStream, Input>;
    type Error = ConnectionError;

    async fn serve(&self, input: Input) -> Result<Self::Output, ConnectionError> {
        let is_quiet = input.extensions().get_ref::<Quiet>().is_some();
        let client = client(input.extensions());
        let target = target(input.connector_target().as_ref());
        let resolver = self.resolver(&input);
        let started = resolver.started;
        match self.open(input, resolver).await {
            Ok((established, connection)) => {
                let side = ServerSide::new(connection);
                established.conn.extensions().insert(side);
                Ok(established)
            }
            Err(error) => {
                if !is_quiet {
                    self.recorder.record(Event::ConnectFailed {
                        id: FlowId::next(),
                        client,
                        target,
                        error: describe(&error),
                        elapsed: started.elapsed(),
                    });
                }
                Err(error)
            }
        }
    }
}

/// Connects for a single request, with TLS if it asks for that. Failures are
/// recorded with the request.
#[derive(Clone)]
pub(crate) struct RequestConnector {
    pub(crate) connector: Connector,
    pub(crate) tls: ServerTls,
}

impl<Input> Service<Input> for RequestConnector
where
    Input: ConnectorTargetInputExt + Send + 'static,
    DnsConnector<TcpConnector, TimedResolver>: ConnectorService<Input, Connection = TcpStream>,
{
    type Output = EstablishedClientConnection<AutoTlsStream<TcpStream>, Input>;
    type Error = ConnectionError;

    async fn serve(&self, input: Input) -> Result<Self::Output, ConnectionError> {
        let slot = input.extensions().get_ref::<ServerSlot>().cloned();
        let route = input.extensions().get_ref::<Route>().cloned();
        let upgrades = input
            .extensions()
            .get_ref::<rama::http::proto::ext::Protocol>()
            .is_some();
        let resolver = self.connector.resolver(&input);
        let (established, mut connection) = self.connector.open(input, resolver).await?;
        let EstablishedClientConnection { conn, input } = established;
        let conn = match route {
            Some(Route {
                tls: Some(host),
                version,
            }) => {
                let mut alpn = vec![b"http/1.1".to_vec()];
                if version == Version::HTTP_2 && !upgrades {
                    alpn.insert(0, b"h2".to_vec());
                }
                let failed =
                    |e: io::Error| ConnectionError::transport(e, ConnectionErrorKind::Protocol);
                let handshake = connect_tls(&self.tls, &host, alpn, conn);
                let (stream, tls) = timeout(CONNECT_TIMEOUT, handshake)
                    .await
                    .map_err(|e| ConnectionError::transport(e, ConnectionErrorKind::Timeout))?
                    .map_err(failed)?;
                connection.tls = Some(tls);
                let version = http_version(&stream);
                let stream = AutoTlsStream::secure(stream);
                stream.extensions().insert(version);
                stream
            }
            route => {
                if let Some(route) = route {
                    conn.extensions().insert(TargetHttpVersion(route.version));
                }
                AutoTlsStream::plain(conn)
            }
        };
        if let Some(slot) = slot {
            _ = slot.0.set(ServerSide::new(connection));
        }
        Ok(EstablishedClientConnection { conn, input })
    }
}

/// The protocol that was agreed on.
pub(crate) fn http_version<E>(stream: &TlsStream<E>) -> TargetHttpVersion {
    TargetHttpVersion(match stream.get_ref().1.alpn_protocol() {
        Some(b"h2") => Version::HTTP_2,
        _ => Version::HTTP_11,
    })
}

/// Shake hands with a server.
pub(crate) async fn connect_tls<E>(
    tls: &ServerTls,
    host: &str,
    alpn: Vec<Vec<u8>>,
    stream: E,
) -> io::Result<(TlsStream<E>, TlsSession)>
where
    E: Io + Unpin,
{
    let started = Instant::now();
    let (stream, client_certificate) = tls.connect(host, alpn, stream).await?;
    let session = stream.get_ref().1;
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
        client_certificate,
    };
    Ok((stream, tls))
}

/// The error with its causes, outermost first. rama appends notes for its
/// developers, as in `timed out | "tcp connector: ..."`. Those are left out.
pub(crate) fn describe(error: &(dyn std::error::Error + 'static)) -> String {
    let clean = |error: &dyn std::error::Error| {
        let text = error.to_string();
        let end = text.find(" | \"").unwrap_or(text.len());
        text[..end].trim().to_owned()
    };
    let mut text = clean(error);
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = clean(cause);
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

/// The usual resolver, unless a rule knows the address. Notes when the first address was found.
#[derive(Debug, Clone)]
pub(crate) struct TimedResolver {
    inner: GlobalDnsResolver,
    fixed: Option<IpAddr>,
    started: Instant,
    resolved: Arc<OnceLock<Duration>>,
}

impl TimedResolver {
    fn new(fixed: Option<IpAddr>) -> Self {
        Self {
            inner: GlobalDnsResolver::new(),
            fixed,
            started: Instant::now(),
            resolved: Arc::default(),
        }
    }

    fn note<T, E>(&self, result: &Result<T, E>) {
        if result.is_ok() {
            let _ = self.resolved.set(self.started.elapsed());
        }
    }
}

impl DnsAddressResolver for TimedResolver {
    type Error = <GlobalDnsResolver as DnsAddressResolver>::Error;

    fn lookup_ipv4(
        &self,
        domain: Domain,
    ) -> impl Stream<Item = Result<Ipv4Addr, Self::Error>> + Send + '_ {
        let fixed = self.fixed.map(|address| match address {
            IpAddr::V4(address) => Some(Ok(address)),
            IpAddr::V6(_) => None,
        });
        match fixed {
            Some(fixed) => Either::Left(stream::iter(fixed)),
            None => Either::Right(self.inner.lookup_ipv4(domain)),
        }
        .inspect(|r| self.note(r))
    }

    fn lookup_ipv6(
        &self,
        domain: Domain,
    ) -> impl Stream<Item = Result<Ipv6AddrWithOptZone, Self::Error>> + Send + '_ {
        let fixed = self.fixed.map(|address| match address {
            IpAddr::V6(address) => Some(Ok(address.into())),
            IpAddr::V4(_) => None,
        });
        match fixed {
            Some(fixed) => Either::Left(stream::iter(fixed)),
            None => Either::Right(self.inner.lookup_ipv6(domain)),
        }
        .inspect(|r| self.note(r))
    }
}
