use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;

/// Identifies one request/response exchange within a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FlowId(pub u64);

impl FlowId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// One header line, spelled as it was on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: Bytes,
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

#[derive(Debug, Clone)]
pub enum Event {
    Request {
        id: FlowId,
        method: String,
        /// Absolute, including the scheme and host.
        uri: String,
        version: String,
        headers: Vec<Header>,
    },
    Response {
        id: FlowId,
        status: u16,
        version: String,
        headers: Vec<Header>,
    },
    /// No response was received.
    Failed { id: FlowId, error: String },
    BodyChunk {
        id: FlowId,
        direction: Direction,
        data: Bytes,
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
    TlsFailed {
        host: String,
        side: TlsSide,
        error: String,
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
