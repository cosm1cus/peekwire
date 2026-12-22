use std::{
    net::Ipv4Addr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{Stream, StreamExt};
use rama::{
    Service,
    dns::client::{DnsConnector, GlobalDnsResolver, resolver::DnsAddressResolver},
    extensions::{Extension, Extensions, ExtensionsRef},
    net::{
        ConnectorTargetInputExt,
        address::{Domain, Ipv6AddrWithOptZone},
        client::{
            ConnectionError, ConnectionErrorKind, ConnectorService, ConnectorTarget,
            EstablishedClientConnection,
        },
        stream::SocketInfo,
    },
    tcp::{TcpStream, client::service::TcpConnector},
};
use tokio::time::timeout;

use crate::event::{
    ClientId, Event, FlowId, Opened, Recorder, ServerConnection, ServerUse, Target,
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
}

impl ServerSide {
    pub(crate) fn new(connection: ServerConnection) -> Self {
        Self {
            connection: Arc::new(connection),
            used: Arc::default(),
        }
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

/// Finds the address and connects, and measures both.
#[derive(Clone)]
pub(crate) struct Connector {
    pub(crate) recorder: Arc<dyn Recorder>,
}

impl<Input> Service<Input> for Connector
where
    Input: ConnectorTargetInputExt + Send + 'static,
    DnsConnector<TcpConnector, TimedResolver>: ConnectorService<Input, Connection = TcpStream>,
{
    type Output = EstablishedClientConnection<TcpStream, Input>;
    type Error = ConnectionError;

    async fn serve(&self, input: Input) -> Result<Self::Output, ConnectionError> {
        let slot = input.extensions().get_ref::<ServerSlot>().cloned();
        let client = client(input.extensions());
        let target = target(input.connector_target().as_ref());
        let resolver = TimedResolver::new();
        let started = resolver.started;
        let resolved = resolver.resolved.clone();
        let connector = DnsConnector::with_resolver(TcpConnector::new(), resolver);

        let error = match timeout(CONNECT_TIMEOUT, connector.connect(input)).await {
            Ok(Ok(established)) => {
                let dns = resolved.get().copied();
                let side = ServerSide::new(ServerConnection {
                    address: established
                        .conn
                        .extensions()
                        .get_ref::<SocketInfo>()
                        .map(|info| info.peer_addr().into()),
                    dns,
                    connect: started.elapsed().saturating_sub(dns.unwrap_or_default()),
                    tls: None,
                });
                match slot {
                    Some(slot) => _ = slot.0.set(side),
                    None => _ = established.conn.extensions().insert(side),
                }
                return Ok(established);
            }
            Ok(Err(error)) => error,
            Err(elapsed) => ConnectionError::transport(elapsed, ConnectionErrorKind::Timeout),
        };
        // Outside a tunnel, the failure is recorded with its request.
        if slot.is_none() {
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

/// The usual resolver, noting when the first address was found.
#[derive(Debug, Clone)]
pub(crate) struct TimedResolver {
    inner: GlobalDnsResolver,
    started: Instant,
    resolved: Arc<OnceLock<Duration>>,
}

impl TimedResolver {
    fn new() -> Self {
        Self {
            inner: GlobalDnsResolver::new(),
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
        self.inner.lookup_ipv4(domain).inspect(|r| self.note(r))
    }

    fn lookup_ipv6(
        &self,
        domain: Domain,
    ) -> impl Stream<Item = Result<Ipv6AddrWithOptZone, Self::Error>> + Send + '_ {
        self.inner.lookup_ipv6(domain).inspect(|r| self.note(r))
    }
}
