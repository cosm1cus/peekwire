use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
pub use peekwire_core::{Header, Side};

/// Identifies one request/response exchange, or one opaque tunnel, within a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FlowId(pub u64);

/// Identifies one connection from an application to the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientId(pub u64);

impl ClientId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl FlowId {
    /// Also for flows that did not come from the proxy, such as those in a file.
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    ToServer,
    ToClient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyOutcome {
    Complete,
    Error,
    /// The connection went away before the end of the body was seen.
    Aborted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    Text(String),
    Binary(Bytes),
}

/// The side of the proxy on which a TLS handshake failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsSide {
    /// Usually the client does not trust our certificate or pins its own.
    Client,
    /// Includes origins whose certificate does not verify.
    Server,
}

/// Where a request or tunnel wants to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsSession {
    /// Such as `TLSv1.3`.
    pub version: String,
    pub cipher: String,
    pub handshake: Duration,
    pub client_certificate: ClientCertificate,
}

/// Whether the server wanted to see a certificate from its client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClientCertificate {
    #[default]
    NotAsked,
    /// It asked, but none fits this host.
    Missing,
    Sent,
}

/// How a connection to a server came about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConnection {
    pub address: Option<SocketAddr>,
    /// Until the first address was found. `None` if no lookup was
    /// needed, as for IP addresses and `localhost`.
    pub dns: Option<Duration>,
    pub connect: Duration,
    pub tls: Option<TlsSession>,
    /// The other proxy it leads through. Then `address` belongs to that.
    pub proxy: Option<String>,
}

/// When a server connection was opened, seen from an exchange on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// For this exchange, but before its request arrived: in a tunnel.
    Before,
    /// While the request was waiting.
    During,
    /// For an earlier exchange.
    Earlier,
}

/// The server connection an exchange ran on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUse {
    pub connection: Arc<ServerConnection>,
    pub opened: Opened,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelReason {
    /// The host is on the list of hosts that are not intercepted.
    Bypassed,
    /// The application kept rejecting our certificate for this host.
    Rejected,
    /// The content is not HTTP.
    NotHttp,
    /// A phone looked whether the network leads to the internet.
    NetworkCheck,
    /// The user chose to look only into another application.
    OtherApp,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// An application connected to the proxy. Its process can be found by `addr`
    /// as long as the connection is open.
    ClientConnected {
        client: ClientId,
        addr: SocketAddr,
        /// Made by a [`Sender`](crate::Sender), not by an application.
        own: bool,
        /// How it introduced itself, if it is an app inside an emulator whose
        /// connections are redirected: the emulator and the user id of the app,
        /// such as `emulator-5554/10143`. Or a captured program of this
        /// computer, such as `program/1234` with its process id.
        guest: Option<String>,
    },
    Request {
        id: FlowId,
        client: Option<ClientId>,
        method: String,
        /// Absolute, including the scheme and host.
        uri: String,
        version: String,
        headers: Vec<Header>,
    },
    /// Rules changed the request before it is sent.
    RequestChanged {
        id: FlowId,
        method: String,
        uri: String,
        headers: Vec<Header>,
    },
    /// A rule did something to this exchange.
    RuleApplied {
        id: FlowId,
        rule: String,
    },
    /// Something a rule wants the user to know, such as a line from a script.
    Note {
        id: FlowId,
        text: String,
    },
    /// The exchange waits at a breakpoint. See [`Rules::paused`](crate::Rules::paused).
    Paused {
        id: FlowId,
        side: Side,
    },
    Resumed {
        id: FlowId,
    },
    Response {
        id: FlowId,
        status: u16,
        version: String,
        headers: Vec<Header>,
        server: Option<ServerUse>,
    },
    /// No response was received.
    Failed {
        id: FlowId,
        error: String,
        server: Option<ServerUse>,
    },
    BodyChunk {
        id: FlowId,
        direction: Direction,
        data: Bytes,
    },
    /// Headers that followed a body.
    Trailers {
        id: FlowId,
        direction: Direction,
        headers: Vec<Header>,
    },
    BodyEnd {
        id: FlowId,
        direction: Direction,
        outcome: BodyOutcome,
    },
    WebSocketMessage {
        /// `None` if the message could not be tied to its upgrade request.
        id: Option<FlowId>,
        direction: Direction,
        payload: Payload,
    },
    WebSocketClosed {
        id: FlowId,
    },
    /// A tunnel could not be opened, so no request was ever seen.
    ConnectFailed {
        id: FlowId,
        client: Option<ClientId>,
        target: Target,
        error: String,
        /// How long it was tried.
        elapsed: Duration,
    },
    TlsFailed {
        id: FlowId,
        client: Option<ClientId>,
        target: Target,
        side: TlsSide,
        error: String,
        /// How long both handshakes took together.
        elapsed: Duration,
    },
    /// A tunnel whose content is passed on without being recorded.
    TunnelOpened {
        id: FlowId,
        client: Option<ClientId>,
        target: Target,
        reason: TunnelReason,
        server: Option<Arc<ServerConnection>>,
    },
    TunnelClosed {
        id: FlowId,
        to_server: u64,
        to_client: u64,
    },
    /// From now on, connections of this application to this host are passed on
    /// untouched. See [`Rejections`](crate::Rejections).
    HostRejected {
        host: String,
        app: Option<String>,
    },
}

/// Receives everything the proxy observes.
///
/// Called on the proxy's own tasks, so it must return quickly and not block.
pub trait Recorder: Send + Sync + 'static {
    fn record(&self, event: Event);
}

impl<F: Fn(Event) + Send + Sync + 'static> Recorder for F {
    fn record(&self, event: Event) {
        self(event);
    }
}
