use peekwire_core::{Header, find};
use serde::Serialize;
use serde_json::Value;

use crate::{
    Operation, Schemas, ServerEvent, events, graphql,
    grpc::{self, Framing},
    protobuf::{self, Detail},
    schema,
};

const MAX_EVENTS: usize = 5_000;
const MAX_MESSAGES: usize = 2_000;
/// Of one decompressed message.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// The request or the response of an exchange, with its `Content-Encoding` undone.
#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    pub is_request: bool,
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [Header],
    pub body: &'a [u8],
}

/// One message in a body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtoMessage {
    /// Bytes on the way, maybe compressed.
    pub size: usize,
    /// The type it was read as, if a schema is known.
    pub type_name: Option<String>,
    /// JSON if `is_json`. Otherwise fields by number, or nothing if this is not
    /// Protobuf at all.
    pub text: String,
    pub is_json: bool,
    /// Something to know about it, such as that it does not fit the schema.
    pub note: Option<&'static str>,
}

/// What a body turned out to be.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum View {
    GraphQl {
        operations: Vec<Operation>,
    },
    Events {
        events: Vec<ServerEvent>,
        /// There are more than these.
        more: bool,
    },
    Messages {
        messages: Vec<ProtoMessage>,
        /// Those inside the body, as in gRPC-Web.
        trailers: Vec<(String, String)>,
        /// The rest is missing or was left out.
        cut: bool,
        /// The type was not found, so the user may choose it.
        choose: bool,
    },
}

/// Find out what is in a body. `None` if it is nothing special. `chosen` is the
/// type of its Protobuf messages, if the user knows it.
pub fn look(
    part: &Part<'_>,
    schemas: &Schemas,
    chosen: Option<&str>,
    detail: Detail,
) -> Option<View> {
    let content_type = find(part.headers, "content-type")
        .map(|header| String::from_utf8_lossy(&header.value).into_owned())
        .unwrap_or_default();
    let kind = content_type.to_ascii_lowercase();
    if kind.starts_with("text/event-stream") {
        let text = String::from_utf8_lossy(part.body);
        let mut events = events::parse(&text, MAX_EVENTS + 1);
        let more = events.len() > MAX_EVENTS;
        events.truncate(MAX_EVENTS);
        return Some(View::Events { events, more });
    }
    if let Some(format) = grpc::format(&kind) {
        return Some(messages(
            part,
            format,
            &content_type,
            schemas,
            chosen,
            detail,
        ));
    }
    if part.is_request {
        let operations = graphql::operations(part.method, part.url, &kind, part.body);
        if !operations.is_empty() {
            return Some(View::GraphQl { operations });
        }
    }
    None
}

/// Why an answer is a failure although its status says otherwise. Expects the
/// body with its `Content-Encoding` undone, or nothing if that is not at hand.
pub fn problem(
    headers: &[Header],
    trailers: &[Header],
    body: &[u8],
    is_graphql: bool,
) -> Option<String> {
    if is_graphql {
        let mut errors = graphql::errors(body).into_iter();
        let first = errors.next()?;
        return Some(match errors.len() {
            0 => first,
            more => format!("{first} +{more}"),
        });
    }
    let content_type = std::str::from_utf8(&find(headers, "content-type")?.value).ok()?;
    let format = grpc::format(content_type)?;
    // Without any message, the server sends headers only.
    let at_the_end = |name: &str| {
        let header = find(trailers, name).or_else(|| find(headers, name))?;
        std::str::from_utf8(&header.value).ok()
    };
    grpc::problem(at_the_end)
        .or_else(|| grpc::frames(body, format.framing, headers, usize::MAX, MAX_MESSAGE).problem())
}

fn messages(
    part: &Part<'_>,
    format: grpc::Format,
    content_type: &str,
    schemas: &Schemas,
    chosen: Option<&str>,
    detail: Detail,
) -> View {
    let path = part.url.split(['?', '#']).next().unwrap_or(part.url);
    let descriptor = chosen
        .and_then(|name| schemas.message(name))
        .or_else(|| schemas.of_method(path, part.is_request))
        .or_else(|| schemas.message(declared(content_type)?));
    let found = grpc::frames(
        part.body,
        format.framing,
        part.headers,
        MAX_MESSAGES,
        MAX_MESSAGE,
    );
    let show = |frame: grpc::Frame| {
        let mut message = ProtoMessage {
            size: frame.size,
            type_name: None,
            text: String::new(),
            is_json: false,
            note: None,
        };
        if frame.is_packed {
            message.note = Some("It is compressed in an unknown way.");
            return message;
        }
        if format.is_json {
            message.is_json = true;
            message.text = match serde_json::from_slice::<Value>(&frame.data) {
                Ok(value) => format!("{value:#}"),
                Err(_) => String::from_utf8_lossy(&frame.data).into_owned(),
            };
            return message;
        }
        if let Some(descriptor) = &descriptor {
            let name = descriptor.full_name();
            if let Some((json, has_unknown)) = schema::to_json(&frame.data, descriptor.clone()) {
                message.type_name = Some(name.to_owned());
                message.text = json;
                message.is_json = true;
                message.note =
                    has_unknown.then_some("It has fields that are not in the .proto files.");
                return message;
            }
            message.note = Some("It does not fit its type in the .proto files.");
        }
        match protobuf::describe(&frame.data, detail) {
            Some(text) => message.text = text,
            None => message.note = Some("This is not a whole Protobuf message."),
        }
        message
    };
    View::Messages {
        choose: descriptor.is_none() && !format.is_json,
        messages: found.messages.into_iter().map(show).collect(),
        trailers: found.trailers,
        cut: found.is_cut && format.framing != Framing::None,
    }
}

/// Some servers name the type in the content type.
fn declared(content_type: &str) -> Option<&str> {
    content_type.split(';').skip(1).find_map(|parameter| {
        let (name, value) = parameter.split_once('=')?;
        let name = name.trim().to_ascii_lowercase();
        matches!(name.as_str(), "messagetype" | "proto" | "message")
            .then(|| value.trim().trim_matches('"'))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const SHOP: &str = r#"
        syntax = "proto3";
        package shop.v1;
        import "common/money.proto";
        import "google/protobuf/timestamp.proto";
        service Cart { rpc Add (AddRequest) returns (stream AddReply); }
        message AddRequest { string item_id = 1; int64 count = 2; }
        message AddReply { common.Money total = 1; google.protobuf.Timestamp at = 2; }
    "#;
    const MONEY: &str = r#"
        syntax = "proto3";
        package common;
        message Money { string currency = 1; int32 units = 2; }
    "#;
    const URL: &str = "https://a/api/shop.v1.Cart/Add?x=1";

    fn view(url: &str, kind: &str, body: &[u8], is_request: bool, schemas: &Schemas) -> View {
        let headers = [Header::new("Content-Type", kind)];
        let part = Part {
            is_request,
            method: "POST",
            url,
            headers: &headers,
            body,
        };
        look(&part, schemas, None, Detail::Values).unwrap()
    }

    fn first(view: View) -> (ProtoMessage, bool) {
        let View::Messages {
            messages, choose, ..
        } = view
        else {
            panic!("{view:?}");
        };
        (messages[0].clone(), choose)
    }

    #[test]
    fn schemas_give_names_to_fields() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::create_dir(root.join("common")).unwrap();
        fs::write(root.join("shop.proto"), SHOP).unwrap();
        fs::write(root.join("common/money.proto"), MONEY).unwrap();
        fs::write(root.join("broken.proto"), "message {").unwrap();
        let schemas = Schemas::load(&[root.to_owned(), root.join("gone.proto")]);
        let [good, gone] = schemas.sources() else {
            panic!();
        };
        assert_eq!((good.messages, good.errors.len()), (3, 1), "{good:?}");
        assert!(good.errors[0].starts_with("broken.proto: "), "{good:?}");
        assert_eq!((gone.messages, gone.errors.len()), (0, 1));
        assert_eq!(
            schemas.messages(),
            ["common.Money", "shop.v1.AddReply", "shop.v1.AddRequest"]
        );

        let grpc = |message: &[u8]| [&[0, 0, 0, 0, message.len() as u8], message].concat();
        let request = grpc(b"\x0a\x02ab\x10\x07");
        let (message, choose) = first(view(URL, "application/grpc", &request, true, &schemas));
        assert_eq!(message.type_name.as_deref(), Some("shop.v1.AddRequest"));
        assert_eq!(
            message.text,
            "{\n  \"itemId\": \"ab\",\n  \"count\": \"7\"\n}"
        );
        assert!(message.is_json && !choose);

        let reply = grpc(b"\x0a\x05\x0a\x03EUR\x12\x02\x08\x01\x18\x05");
        let (message, _) = first(view(URL, "application/grpc", &reply, false, &schemas));
        assert!(
            message.text.contains("\"currency\": \"EUR\""),
            "{message:?}"
        );
        assert!(message.text.contains("1970-01-01T00:00:01Z"), "{message:?}");
        assert!(message.note.is_some(), "field 3 is unknown");

        // The name of the type may come with the content, or from the user.
        let kind = "application/x-protobuf; messageType=\"common.Money\"";
        let (message, _) = first(view("https://a/b", kind, b"\x10\x05", false, &schemas));
        assert_eq!(message.text, "{\n  \"units\": 5\n}");
        let (message, choose) = first(view(
            "https://a/b",
            "application/protobuf",
            b"\x10\x05",
            false,
            &schemas,
        ));
        assert_eq!((message.text.as_str(), choose), ("2: 5\n", true));

        // Not of this type: a string where a message is expected.
        let (message, _) = first(view(
            URL,
            "application/grpc",
            &grpc(b"\x0a\x02ab"),
            false,
            &schemas,
        ));
        assert_eq!(message.text, "1: \"ab\"\n");
        assert!(message.note.is_some());
    }

    #[test]
    fn bodies_are_recognised() {
        let none = Schemas::default();
        let events = view(
            "https://a/",
            "text/event-stream; charset=utf-8",
            b"data: 1\n\n",
            false,
            &none,
        );
        assert!(matches!(events, View::Events { ref events, more: false } if events.len() == 1));
        let query = view(
            "https://a/",
            "application/json",
            b"{\"query\":\"{a}\"}",
            true,
            &none,
        );
        assert!(matches!(query, View::GraphQl { .. }));
        let json = view(
            "https://a/x",
            "application/connect+json",
            b"\0\0\0\0\x07{\"a\":1}",
            true,
            &none,
        );
        assert_eq!(first(json).0.text, "{\n  \"a\": 1\n}");

        let headers = [Header::new("content-type", "text/html")];
        let part = Part {
            is_request: false,
            method: "GET",
            url: "https://a/",
            headers: &headers,
            body: b"<html>",
        };
        assert_eq!(look(&part, &none, None, Detail::Values), None);
    }
}
