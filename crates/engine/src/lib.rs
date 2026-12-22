//! Intercepting proxy engine.
//!
//! rama supplies the HTTP/1, HTTP/2 and WebSocket relays. This crate adds TLS
//! interception on rustls and turns the traffic into [`Event`]s. No rama type
//! appears in the public API, so the backend can be replaced.

mod ca;
mod capture;
mod event;
mod proxy;
mod tls;

pub use ca::{CaError, CertAuthority};
pub use event::{BodyOutcome, Direction, Event, FlowId, Header, Payload, Recorder, TlsSide};
pub use proxy::{ProxyConfig, ProxyHandle, StartError, start};
