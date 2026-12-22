//! A request as clients get to see it.

use std::ops::Deref;

use peekwire_engine::{Direction, Header};
use peekwire_protocols::{Part, ProtoMessage, Schemas, View, look, protobuf::Detail};
use peekwire_store::{ContentNote, Flow, secret};
use serde_json::Value;

use crate::view::MAX_CONTENT;

/// A flow without secrets, and what could be read of its binary bodies.
pub(crate) struct Seen {
    flow: Flow,
    to_server: Option<Messages>,
    to_client: Option<Messages>,
}

/// The Protobuf messages in a body, without secrets.
pub(crate) struct Messages {
    pub(crate) list: Vec<ProtoMessage>,
    /// Those inside the body, as in gRPC-Web.
    pub(crate) trailers: Vec<Header>,
    /// The rest is missing.
    pub(crate) cut: bool,
    /// Without a schema, only numbers and kinds of fields are known. Nobody
    /// could tell which of the values are secret.
    pub(crate) no_schema: bool,
}

impl Deref for Seen {
    type Target = Flow;

    fn deref(&self) -> &Flow {
        &self.flow
    }
}

impl Seen {
    pub(crate) fn new(mut flow: Flow, schemas: &Schemas) -> Self {
        // Before hiding, which may damage the frames around the messages.
        let to_server = Messages::read(&flow, Direction::ToServer, schemas);
        let to_client = Messages::read(&flow, Direction::ToClient, schemas);
        secret::hide(&mut flow);
        Self {
            flow,
            to_server,
            to_client,
        }
    }

    pub(crate) fn messages(&self, direction: Direction) -> Option<&Messages> {
        match direction {
            Direction::ToServer => self.to_server.as_ref(),
            Direction::ToClient => self.to_client.as_ref(),
        }
    }
}

impl Messages {
    fn read(flow: &Flow, direction: Direction, schemas: &Schemas) -> Option<Self> {
        let content = flow.raw_content(direction).decode(MAX_CONTENT);
        if content.note == ContentNote::Encoded || content.data.is_empty() {
            return None;
        }
        let part = Part {
            is_request: direction == Direction::ToServer,
            method: &flow.method,
            url: &flow.url,
            headers: flow.headers(direction),
            body: &content.data,
        };
        let View::Messages {
            mut messages,
            trailers,
            cut,
            choose,
        } = look(&part, schemas, None, Detail::Kinds)?
        else {
            // The others are text, which is shown as it is.
            return None;
        };
        for message in &mut messages {
            if message.is_json {
                message.text = secret::hide_text(&message.text, "application/json");
            }
        }
        let trailers: Vec<_> = trailers
            .into_iter()
            .map(|(name, value)| Header {
                name,
                value: value.into(),
            })
            .collect();
        Some(Self {
            list: messages,
            trailers: secret::hide_headers(&trailers),
            cut,
            no_schema: choose,
        })
    }

    /// All of them as one text. A JSON array if they are JSON.
    pub(crate) fn text(&self) -> String {
        let json: Option<Vec<Value>> = self
            .list
            .iter()
            .map(|message| {
                let json = message.is_json.then_some(&message.text)?;
                serde_json::from_str(json).ok()
            })
            .collect();
        match json {
            Some(json) => format!("{:#}", Value::Array(json)),
            None => {
                let texts: Vec<_> = self.list.iter().map(|m| m.text.as_str()).collect();
                texts.join("\n\n")
            }
        }
    }
}
