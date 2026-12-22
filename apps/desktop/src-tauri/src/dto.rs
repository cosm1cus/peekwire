//! What the window receives. The field names are repeated in `src/api.ts`.

use std::time::Duration;

use peekwire_core::{Request, Response, Rule};
use peekwire_engine::{
    Decision, Direction, Header, Opened, OutgoingRequest, Paused, Payload, RuleBook, TunnelReason,
};
use peekwire_mcp::Approval;
use peekwire_store::{Body, BodyState, Draft, Flow, Message, Phases, Summary};
use serde::{Deserialize, Serialize};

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
    /// Why a tunnel was not decrypted.
    tunnel: Option<&'static str>,
    /// The method and address before rules changed them.
    asked: Option<(String, String)>,
    /// The rules that did something.
    rules: Vec<String>,
    /// What they have to tell.
    notes: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BodyInfo {
    size: u64,
    kept: u64,
    partial: bool,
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
            tunnel: flow.tunnel.map(|reason| match reason {
                TunnelReason::Bypassed => "bypassed",
                TunnelReason::Rejected => "rejected",
                TunnelReason::NotHttp => "notHttp",
            }),
            asked: flow
                .asked
                .as_ref()
                .map(|asked| (asked.method.clone(), asked.url.clone())),
            rules: flow.rules.clone(),
            notes: flow.notes.clone(),
        }
    }
}

impl From<&Body> for BodyInfo {
    fn from(body: &Body) -> Self {
        Self {
            size: body.size,
            kept: body.data().len() as u64,
            partial: body.is_partial(),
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

/// A request to start editing from.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftDto {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    /// `None` if the body can only be sent as it is.
    body: Option<String>,
    http1_only: bool,
}

impl DraftDto {
    pub fn new(request: OutgoingRequest, body: Draft) -> Self {
        Self {
            method: request.method,
            url: request.url,
            headers: headers(&request.headers),
            body: match body {
                Draft::Text(text) => Some(text),
                Draft::Opaque => None,
            },
            http1_only: request.http1_only,
        }
    }
}

/// An edited request.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendDto {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    /// Send the body of this recorded request instead.
    pub body_of: Option<u64>,
    http1_only: bool,
}

impl SendDto {
    pub fn into_request(self, original: Option<OutgoingRequest>) -> OutgoingRequest {
        OutgoingRequest {
            method: self.method,
            url: self.url,
            headers: from_pairs(self.headers),
            body: original.map_or_else(|| self.body.into(), |original| original.body),
            http1_only: self.http1_only,
        }
    }
}

fn from_pairs(headers: Vec<(String, String)>) -> Vec<Header> {
    let header = |(name, value): (String, String)| Header {
        name,
        value: value.into(),
    };
    headers.into_iter().map(header).collect()
}

/// All rules, and what is wrong with them.
#[derive(Serialize)]
pub struct RulesDto {
    enabled: bool,
    rules: Vec<Rule>,
    /// Rules that do nothing, with the reason.
    wrong: Vec<(u64, String)>,
    /// Why the file with the rules could not be read.
    problem: Option<String>,
}

impl From<&RuleBook> for RulesDto {
    fn from(book: &RuleBook) -> Self {
        let set = book.list();
        Self {
            enabled: set.enabled,
            rules: set.rules,
            wrong: book.wrong(),
            problem: book.problem(),
        }
    }
}

/// What needs the user.
#[derive(Serialize)]
pub struct WaitingDto {
    pub paused: Vec<PausedDto>,
    pub approvals: Vec<Approval>,
    /// Changes together with the rules, which AI clients can do, too.
    pub rules: u64,
}

/// A message at a breakpoint, without its content.
#[derive(Serialize)]
pub struct PausedDto {
    id: u64,
    flow: u64,
    rule: String,
    response: bool,
    method: String,
    url: String,
}

impl From<Paused> for PausedDto {
    fn from(paused: Paused) -> Self {
        Self {
            id: paused.id,
            flow: paused.flow.0,
            rule: paused.rule,
            response: paused.response.is_some(),
            method: paused.request.method,
            url: paused.request.url,
        }
    }
}

/// The content of a message at a breakpoint.
#[derive(Serialize)]
pub struct PausedMessage {
    /// Only for responses.
    status: Option<u16>,
    headers: Vec<(String, String)>,
    /// `None` if it cannot be shown as text.
    body: Option<String>,
}

impl From<Paused> for PausedMessage {
    fn from(paused: Paused) -> Self {
        let status = paused.response.as_ref().map(|response| response.status);
        let (list, body) = match paused.response {
            Some(response) => (response.headers, response.body),
            None => (paused.request.headers, paused.request.body),
        };
        Self {
            status,
            headers: headers(&list),
            body: body.or_else(|| (!paused.opaque_body).then(String::new)),
        }
    }
}

/// What the user did to a message at a breakpoint. Fields are `None` if they
/// were left as they are.
#[derive(Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Edits {
    method: Option<String>,
    url: Option<String>,
    status: Option<u16>,
    headers: Option<Vec<(String, String)>>,
    body: Option<String>,
}

impl Edits {
    pub fn apply(self, paused: Paused) -> Decision {
        if self == Self::default() {
            return Decision::Continue;
        }
        if let Some(response) = paused.response {
            return Decision::Response(Response {
                status: self.status.unwrap_or(response.status),
                headers: self.headers.map_or(response.headers, from_pairs),
                body: self.body.or(response.body),
            });
        }
        let request = paused.request;
        Decision::Request(Request {
            method: self.method.unwrap_or(request.method),
            url: self.url.unwrap_or(request.url),
            headers: self.headers.map_or(request.headers, from_pairs),
            body: self.body.or(request.body),
        })
    }
}
