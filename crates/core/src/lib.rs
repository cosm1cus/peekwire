//! What rules are and what they do to a message.
//!
//! Nothing here opens a connection or reads a file, so the window, a command
//! line and AI clients all share the same meaning of a rule.

mod decode;
mod edit;
mod message;
mod pattern;
mod rule;
mod url;

pub use decode::{DecodeError, Decoded, decode};
pub use edit::{Change, Edit, Side, check_header};
pub use message::{Header, Request, Response, find, remove, set};
pub use pattern::wildcard;
pub use rule::{Action, Answer, Compiled, LocalBody, Matcher, Rule, RuleFileError, RuleSet};
pub use url::Url;
