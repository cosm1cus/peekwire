//! Intercepting proxy engine.
//!
//! rama supplies the HTTP/1, HTTP/2 and WebSocket relays. This crate adds TLS
//! interception on rustls and turns the traffic into [`Event`]s. No rama type
//! appears in the public API, so the backend can be replaced.

mod book;
mod ca;
mod capture;
mod change;
mod connect;
mod event;
mod held;
mod hosts;
mod local;
mod pace;
mod proxy;
mod rejection;
mod rules;
mod send;
mod tap;
mod tls;
mod tunnel;

pub use book::RuleBook;
pub use ca::{CaError, CertAuthority};
pub use event::{
    BodyOutcome, ClientId, Direction, Event, FlowId, Header, Opened, Payload, Recorder,
    ServerConnection, ServerUse, Side, Target, TlsSession, TlsSide, TunnelReason,
};
pub use hosts::HostList;
pub use proxy::{ProxyConfig, ProxyHandle, StartError, start};
pub use rejection::{Rejection, Rejections};
pub use rules::{Decision, Paused, Rules};
pub use send::{OutgoingRequest, SendError, Sender, Sending};
