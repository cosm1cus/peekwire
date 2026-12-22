//! Intercepting proxy engine.
//!
//! rama supplies the HTTP/1, HTTP/2 and WebSocket relays. This crate adds TLS
//! interception on rustls and turns the traffic into [`Event`]s. No rama type
//! appears in the public API, so the backend can be replaced.

mod bypass;
mod ca;
mod capture;
mod connect;
mod event;
mod local;
mod proxy;
mod rejection;
mod send;
mod tap;
mod tls;
mod tunnel;

pub use bypass::BypassList;
pub use ca::{CaError, CertAuthority};
pub use event::{
    BodyOutcome, ClientId, Direction, Event, FlowId, Header, Opened, Payload, Recorder,
    ServerConnection, ServerUse, Target, TlsSession, TlsSide, TunnelReason,
};
pub use proxy::{ProxyConfig, ProxyHandle, StartError, start};
pub use rejection::{Rejection, Rejections};
pub use send::{OutgoingRequest, SendError, Sender, Sending};
