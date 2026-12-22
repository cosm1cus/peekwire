//! A local MCP server through which AI clients read recorded traffic.
//!
//! It only reads. Clients need a token, see only the hosts that the user
//! allowed, and never see credentials. Every call is reported to the user.

mod explain;
mod filter;
mod server;
mod tools;
mod view;

pub use server::{Server, start};
pub use tools::{Access, Action, ProxyState};
