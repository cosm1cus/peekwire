//! What is inside HTTP bodies, in a form people can read.
//!
//! [`look`] recognises GraphQL, server-sent events, gRPC and Protobuf. It never
//! fails: what cannot be read is described as far as possible.

pub mod events;
pub mod graphql;
pub mod grpc;
pub mod protobuf;
mod schema;
mod view;

pub use events::ServerEvent;
pub use graphql::Operation;
pub use schema::{CurrentSchemas, SchemaSource, Schemas};
pub use view::{Part, ProtoMessage, View, look, problem};
