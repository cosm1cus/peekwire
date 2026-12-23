//! A local MCP server through which AI clients read recorded traffic, change it
//! with rules, and send requests.
//!
//! Clients need a token, see only the hosts that the user allowed, and never see
//! credentials. Whatever changes something waits until the user agrees. Every
//! call is reported to the user.

mod act;
mod approval;
mod compare;
mod explain;
mod filter;
mod seen;
mod server;
mod tools;
mod view;

pub use approval::{Approval, Approvals};
pub use server::{Server, start};
pub use tools::{Access, Action, ProxyState};
