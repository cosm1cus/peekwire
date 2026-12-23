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
mod devices;
mod event;
mod guest;
mod hang_up;
mod held;
mod hosts;
mod identity;
mod local;
mod network_check;
mod pace;
mod proxy;
mod rejection;
mod reverse;
mod rules;
mod send;
mod socks;
mod tap;
mod tls;
mod tunnel;
mod upstream;

pub use book::RuleBook;
pub use ca::{CaError, CertAuthority};
pub use devices::{Device, Devices};
pub use event::{
    BodyOutcome, ClientCertificate, ClientId, Direction, Event, FlowId, Header, Opened, Payload,
    Recorder, ServerConnection, ServerUse, Side, Target, TlsSession, TlsSide, TunnelReason,
};
pub use hosts::HostList;
pub use identity::{ClientIdentities, ClientIdentity, IdentityError};
pub use proxy::{ProxyConfig, ProxyHandle, StartError, start};
pub use rejection::{Rejection, Rejections};
pub use reverse::Reverse;
pub use rules::{Decision, Paused, Rules};
pub use send::{OutgoingRequest, SendError, Sender, Sending};
pub use upstream::{Upstream, UpstreamKind, UpstreamProxy};
