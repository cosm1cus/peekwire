//! Recorded traffic.
//!
//! [`Store`] turns engine events into [`Flow`]s and keeps them within a memory
//! budget. Lists use the small [`Summary`]; bodies are read one at a time.

mod body;
mod charles;
mod curl;
mod flow;
mod har;
mod repeat;
mod saved;
pub mod secret;
mod store;

pub use body::{Body, BodyState};
pub use charles::{CharlesFormat, read_charles};
pub use curl::{Shell, curl};
pub use flow::{
    Asked, Content, ContentNote, Flow, FlowKind, Message, Phases, RawContent, Summary, Timing,
    header,
};
pub use har::{read_har, write_har};
pub use repeat::Draft;
pub use saved::{FileError, is_session, read_session, write_session};
pub use store::{Changes, ClientInfo, Limits, Store};
