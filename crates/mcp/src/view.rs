//! What an AI gets to see: short, and without secrets.

use std::collections::BTreeMap;

use peekwire_engine::{ClientCertificate, Direction, Header, Opened, Payload, TunnelReason};
use peekwire_store::{BodyState, ContentNote, Flow, FlowKind, Message, header};
use serde_json::{Map, Value, json};

use crate::seen::{Messages, Seen};

/// Of a decoded body, for working with it.
pub(crate) const MAX_CONTENT: usize = 8 * 1024 * 1024;
const MAX_URL: usize = 400;
const MAX_HEADER: usize = 300;
const MAX_PREVIEW: usize = 1_500;
const MAX_MESSAGE: usize = 300;
const MAX_MESSAGES: usize = 20;
const MAX_NOTES: usize = 20;
/// Messages of a stream that are shown at once.
const MAX_PROTO: usize = 5;
const MAX_DEPTH: usize = 6;
const MAX_FIELDS: usize = 40;

/// The first `limit` characters, and a note about the rest.
pub(crate) fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => {
            let more = text[end..].chars().count();
            format!("{}… ({more} more characters)", &text[..end])
        }
        None => text.to_owned(),
    }
}

fn kind(flow: &Flow) -> &'static str {
    match flow.kind {
        FlowKind::Http => "http",
        FlowKind::WebSocket => "websocket",
        FlowKind::Tunnel => "tunnel, not decrypted",
        FlowKind::Unused => "connection opened and closed without a request",
        FlowKind::ConnectFailed => "could not connect to the server",
        FlowKind::ClientTlsFailed => "application refused the PeekWire certificate",
        FlowKind::ServerTlsFailed => "TLS with the server failed",
    }
}

fn put(row: &mut Value, name: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        row[name] = value.into();
    }
}

fn time_of_day(ms: u64) -> String {
    let seconds = ms / 1000;
    format!(
        "{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        ms % 1000
    )
}

/// One line of a list. Expects a flow whose secrets are hidden.
pub(crate) fn row(flow: &Flow) -> Value {
    let summary = flow.summary();
    let mut row = json!({
        "id": summary.id,
        "time": time_of_day(summary.started),
        "method": summary.method,
        "url": cut(&summary.url, MAX_URL),
    });
    put(&mut row, "graphql", summary.operation);
    put(&mut row, "status", summary.status);
    if flow.kind != FlowKind::Http {
        row["kind"] = kind(flow).into();
    }
    put(&mut row, "app", summary.app);
    put(&mut row, "ms", summary.duration.map(f64::round));
    put(&mut row, "type", summary.mime);
    if summary.response_size > 0 {
        row["response_bytes"] = summary.response_size.into();
    }
    put(&mut row, "error", summary.error);
    put(&mut row, "failure_in_answer", summary.problem);
    if flow.status.is_none() && flow.error.is_none() && summary.duration.is_none() {
        row["state"] = match flow.paused {
            Some(_) => "waiting at a breakpoint, see paused_requests",
            None => "waiting for a response",
        }
        .into();
    }
    row
}

fn headers(headers: &[Header]) -> Vec<String> {
    let line = |h: &Header| format!("{}: {}", h.name, String::from_utf8_lossy(&h.value));
    headers.iter().map(|h| cut(&line(h), MAX_HEADER)).collect()
}

pub(crate) enum Shown {
    /// Decoded text.
    Text(String),
    Binary,
    /// Why there is nothing to show.
    None(&'static str),
}

/// The text of a body whose secrets are hidden.
pub(crate) fn text(flow: &Flow, direction: Direction, limit: usize) -> Shown {
    let body = flow.body(direction);
    if body.data().is_empty() {
        return Shown::None(match body.size {
            0 => "empty",
            _ => "not kept",
        });
    }
    let content = flow.raw_content(direction).decode(limit);
    if content.note == ContentNote::Encoded {
        return Shown::Binary;
    }
    match String::from_utf8(content.data) {
        Ok(text) => Shown::Text(text),
        // The limit may have cut a character in two.
        Err(error) if error.utf8_error().error_len().is_none() => {
            let end = error.utf8_error().valid_up_to();
            let mut data = error.into_bytes();
            data.truncate(end);
            Shown::Text(String::from_utf8(data).unwrap_or_default())
        }
        Err(_) => Shown::Binary,
    }
}

fn proto(out: &mut Value, messages: &Messages) {
    let shown = messages.list.iter().take(MAX_PROTO).map(|message| {
        let mut one = json!({});
        put(&mut one, "type", message.type_name.clone());
        put(&mut one, "note", message.note);
        match serde_json::from_str::<Value>(&message.text) {
            Ok(json) if message.is_json && message.text.len() > MAX_PREVIEW => {
                one["json_shape"] = shape(&json, 0);
            }
            Ok(json) if message.is_json => one["json"] = json,
            _ if message.text.is_empty() => {}
            _ => one["fields"] = cut(&message.text, MAX_PREVIEW).into(),
        }
        one
    });
    out["messages"] = shown.collect();
    out["message_count"] = messages.list.len().into();
    if messages.cut {
        out["incomplete"] = "more messages follow that cannot be shown".into();
    }
    if !messages.trailers.is_empty() {
        out["trailers"] = json!(headers(&messages.trailers));
    }
    if messages.no_schema && !messages.list.is_empty() {
        out["hint"] = "Names and values are unknown without the .proto files. The user can add them in PeekWire under Settings.".into();
    }
}

fn body(flow: &Seen, direction: Direction) -> Value {
    let body = flow.body(direction);
    let mut out = json!({"bytes": body.size});
    let mime = header(flow.headers(direction), "content-type");
    put(&mut out, "type", mime);
    if body.is_partial() {
        out["incomplete"] = "PeekWire did not keep all of it".into();
    }
    if body.state == BodyState::Broken {
        out["broken_off"] = "the connection ended before the body did".into();
    }
    if let Some(messages) = flow.messages(direction) {
        proto(&mut out, messages);
        return out;
    }
    match text(flow, direction, MAX_CONTENT) {
        Shown::None(why) => out["content"] = why.into(),
        Shown::Binary => out["content"] = "binary".into(),
        Shown::Text(text) => {
            match serde_json::from_str::<Value>(&text) {
                // The shape says more than the first characters.
                Ok(json) if text.len() > MAX_PREVIEW => {
                    out["json_shape"] = shape(&json, 0);
                    out["start"] = cut(&text, MAX_PREVIEW / 3).into();
                }
                _ => out["text"] = cut(&text, MAX_PREVIEW).into(),
            }
        }
    }
    out
}

/// The structure of JSON without its values.
pub(crate) fn shape(value: &Value, depth: usize) -> Value {
    match value {
        Value::Null => "null".into(),
        Value::Bool(_) => "boolean".into(),
        Value::Number(_) => "number".into(),
        Value::String(_) => "string".into(),
        Value::Array(items) if depth >= MAX_DEPTH => format!("array of {}", items.len()).into(),
        Value::Array(items) => {
            // Usually, all items look alike.
            let mut shapes: Vec<(Value, usize)> = Vec::new();
            for item in items.iter().take(100) {
                let shape = shape(item, depth + 1);
                match shapes.iter_mut().find(|(known, _)| *known == shape) {
                    Some((_, count)) => *count += 1,
                    None => shapes.push((shape, 1)),
                }
            }
            shapes.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            let examples: Vec<_> = shapes.into_iter().take(3).map(|(shape, _)| shape).collect();
            json!({"array_of": items.len(), "items": examples})
        }
        Value::Object(fields) if depth >= MAX_DEPTH => {
            format!("object with {} fields", fields.len()).into()
        }
        Value::Object(fields) => {
            let mut out: Map<_, _> = fields
                .iter()
                .take(MAX_FIELDS)
                .map(|(name, value)| (cut(name, 80), shape(value, depth + 1)))
                .collect();
            if fields.len() > MAX_FIELDS {
                let more = format!("{} more fields", fields.len() - MAX_FIELDS);
                out.insert("…".to_owned(), more.into());
            }
            out.into()
        }
    }
}

fn message(message: &Message) -> Value {
    let content = match &message.payload {
        Payload::Text(text) => cut(text, MAX_MESSAGE),
        Payload::Binary(data) => format!("binary, {} bytes", data.len()),
    };
    let from = match message.direction {
        Direction::ToServer => "application",
        Direction::ToClient => "server",
    };
    json!({"at_ms": message.at.as_millis() as u64, "from": from, "content": content})
}

pub(crate) fn tunnel_reason(reason: TunnelReason) -> &'static str {
    match reason {
        TunnelReason::Bypassed => "the user told PeekWire not to decrypt this host",
        TunnelReason::Rejected => {
            "this application kept refusing the PeekWire certificate, so its connections to this host are passed on without decrypting"
        }
        TunnelReason::OtherApp => "the user chose to look only into another application",
        TunnelReason::NotHttp => "the content is not HTTP",
        TunnelReason::NetworkCheck => {
            "a phone checked whether the network leads to the internet, which works only with the original certificate"
        }
    }
}

/// Everything about a flow except long bodies.
pub(crate) fn detail(flow: &Seen) -> Value {
    let mut out = row(flow);
    put(
        &mut out,
        "not_decrypted_because",
        flow.tunnel.map(tunnel_reason),
    );
    if let Some(asked) = &flow.asked {
        out["asked_for"] = format!("{} {}", asked.method, cut(&asked.url, MAX_URL)).into();
    }
    if !flow.rules.is_empty() {
        out["changed_by_rules"] = json!(flow.rules);
    }
    if !flow.notes.is_empty() {
        let notes = flow.notes.iter().take(MAX_NOTES);
        out["notes_from_rules"] = notes.map(|note| cut(note, MAX_MESSAGE)).collect();
    }
    if let Some(server) = &flow.server {
        let connection = &server.connection;
        let mut about = json!({"reused_connection": server.opened == Opened::Earlier});
        put(
            &mut about,
            "address",
            connection.address.map(|a| a.to_string()),
        );
        let tls = connection.tls.as_ref();
        put(&mut about, "tls", tls.map(|tls| tls.version.clone()));
        put(&mut about, "through_proxy", connection.proxy.clone());
        put(
            &mut about,
            "client_certificate",
            tls.and_then(|tls| match tls.client_certificate {
                ClientCertificate::NotAsked => None,
                ClientCertificate::Sent => Some("asked for, and sent"),
                ClientCertificate::Missing => Some("asked for, but there is none for this host"),
            }),
        );
        out["server"] = about;
    }
    let phases = flow.phases();
    let phases = [
        ("dns", phases.dns),
        ("connect", phases.connect),
        ("tls", phases.tls),
        ("send", phases.send),
        ("wait", phases.wait),
        ("receive", phases.receive),
    ];
    let phases: BTreeMap<_, _> = phases
        .into_iter()
        .filter_map(|(name, time)| Some((name, (time?.as_secs_f64() * 10_000.0).round() / 10.0)))
        .collect();
    if !phases.is_empty() {
        out["timing_ms"] = json!(phases);
    }
    if matches!(flow.kind, FlowKind::Http | FlowKind::WebSocket) {
        out["request"] = json!({
            "version": flow.request_version,
            "headers": headers(&flow.request_headers),
        });
        if flow.status.is_some() {
            out["response"] = json!({
                "version": flow.response_version,
                "headers": headers(&flow.response_headers),
            });
        }
    }
    if flow.kind == FlowKind::Http {
        out["request"]["body"] = body(flow, Direction::ToServer);
        if flow.status.is_some() {
            out["response"]["body"] = body(flow, Direction::ToClient);
        }
        for (side, trailers) in [
            ("request", &flow.request_trailers),
            ("response", &flow.response_trailers),
        ] {
            if !trailers.is_empty() {
                out[side]["trailers"] = json!(headers(trailers));
            }
        }
    }
    if flow.kind == FlowKind::WebSocket {
        let count = flow.messages.len();
        let skip = count.saturating_sub(MAX_MESSAGES);
        out["messages"] = flow.messages.iter().skip(skip).map(message).collect();
        out["message_count"] = (count as u64 + flow.messages_evicted).into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_leave_out_values() {
        let json = json!({
            "items": [{"id": 1, "name": "a"}, {"id": 2, "name": "b"}, {"id": 3}],
            "next": null,
        });
        assert_eq!(
            shape(&json, 0),
            json!({
                "items": {
                    "array_of": 3,
                    "items": [{"id": "number", "name": "string"}, {"id": "number"}],
                },
                "next": "null",
            })
        );
    }

    #[test]
    fn long_text_is_cut_between_characters() {
        assert_eq!(cut("їжак", 4), "їжак");
        assert_eq!(cut("їжак", 2), "їж… (2 more characters)");
        assert_eq!(time_of_day(1_797_926_400_500), "08:00:00.500Z");
    }
}
