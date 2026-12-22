//! Recorded traffic.
//!
//! [`Store`] turns engine events into [`Flow`]s and keeps them within a memory
//! budget. Lists use the small [`Summary`]; bodies are read one at a time.

mod body;
mod flow;
mod store;

pub use body::{Body, BodyState, DecodeError, Decoded, decode};
pub use flow::{Flow, FlowKind, Message, Phases, Summary, Timing};
pub use store::{Changes, ClientInfo, Limits, Store};
