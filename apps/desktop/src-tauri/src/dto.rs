//! What the window receives. The field names are repeated in `src/api.ts`.

use std::time::Duration;

use peekwire_engine::{Direction, Header, Opened, Payload};
use peekwire_store::{Body, BodyState, Flow, Message, Phases, Summary};
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowDetail {
    #[serde(flatten)]
    summary: Summary,
    pid: Option<u32>,
    app_path: Option<String>,
    request_version: String,
    request_headers: Vec<(String, String)>,
    request_body: BodyInfo,
    response_version: String,
    response_headers: Vec<(String, String)>,
    response_body: BodyInfo,
    server: Option<ServerInfo>,
    phases: PhaseTimes,
    messages_evicted: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BodyInfo {
    size: u64,
    kept: u64,
    state: BodyState,
    evicted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerInfo {
    address: Option<String>,
    tls_version: Option<String>,
    cipher: Option<String>,
    reused: bool,
}

/// In milliseconds.
#[derive(Serialize)]
struct PhaseTimes {
    dns: Option<f64>,
    connect: Option<f64>,
    tls: Option<f64>,
    send: Option<f64>,
    wait: Option<f64>,
    receive: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDto {
    to_server: bool,
    /// `None` for binary messages.
    text: Option<String>,
    /// The start of a binary message.
    bytes: Option<Vec<u8>>,
    size: usize,
    at: f64,
}

/// Longer messages are cut in the list.
const MESSAGE_PREVIEW: usize = 64 * 1024;

impl From<&Flow> for FlowDetail {
    fn from(flow: &Flow) -> Self {
        let app = flow.app.as_deref();
        Self {
            summary: flow.summary(),
            pid: app.map(|app| app.pid),
            app_path: app
                .and_then(|app| app.path.as_ref())
                .map(|path| path.display().to_string()),
            request_version: flow.request_version.clone(),
            request_headers: headers(&flow.request_headers),
            request_body: (&flow.request_body).into(),
            response_version: flow.response_version.clone(),
            response_headers: headers(&flow.response_headers),
            response_body: (&flow.response_body).into(),
            server: flow.server.as_ref().map(|server| {
                let connection = &server.connection;
                let tls = connection.tls.as_ref();
                ServerInfo {
                    address: connection.address.map(|addr| addr.to_string()),
                    tls_version: tls.map(|tls| tls.version.clone()),
                    cipher: tls.map(|tls| tls.cipher.clone()),
                    reused: server.opened == Opened::Earlier,
                }
            }),
            phases: flow.phases().into(),
            messages_evicted: flow.messages_evicted,
        }
    }
}

impl From<&Body> for BodyInfo {
    fn from(body: &Body) -> Self {
        Self {
            size: body.size,
            kept: body.data().len() as u64,
            state: body.state,
            evicted: body.evicted,
        }
    }
}

impl From<Phases> for PhaseTimes {
    fn from(phases: Phases) -> Self {
        let ms = |time: Option<Duration>| time.map(|t| t.as_secs_f64() * 1000.0);
        Self {
            dns: ms(phases.dns),
            connect: ms(phases.connect),
            tls: ms(phases.tls),
            send: ms(phases.send),
            wait: ms(phases.wait),
            receive: ms(phases.receive),
        }
    }
}

impl From<&Message> for MessageDto {
    fn from(message: &Message) -> Self {
        let (text, bytes) = match &message.payload {
            Payload::Text(text) => {
                let end = text.floor_char_boundary(MESSAGE_PREVIEW);
                (Some(text[..end].to_owned()), None)
            }
            Payload::Binary(data) => {
                let end = data.len().min(MESSAGE_PREVIEW);
                (None, Some(data[..end].to_vec()))
            }
        };
        Self {
            to_server: message.direction == Direction::ToServer,
            text,
            bytes,
            size: message.size(),
            at: message.at.as_secs_f64() * 1000.0,
        }
    }
}

fn headers(headers: &[Header]) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|h| {
            let value = String::from_utf8_lossy(&h.value).into_owned();
            (h.name.clone(), value)
        })
        .collect()
}
