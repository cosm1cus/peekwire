//! HAR 1.2, as written and read by browsers and other debuggers.
//!
//! What HAR has no place for goes into `_peekwire`, which others ignore.

use std::{
    collections::VecDeque,
    io::{self, BufWriter, Read, Write},
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, SystemTime},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use peekwire_engine::{
    Direction, FlowId, Header, Opened, Payload, ServerConnection, ServerUse, TlsSession,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    body::{Body, BodyState},
    flow::{ContentNote, Flow, FlowKind, Message, Phases, Timing, header},
    saved::{FileError, certificate_sent, client_certificate},
    store::ClientInfo,
};

/// Of one decoded body.
const MAX_CONTENT: usize = 256 * 1024 * 1024;

/// Our additions.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Extra {
    app: Option<App>,
    error: Option<String>,
    phases: Option<Phases>,
    /// Milliseconds.
    duration: Option<f64>,
    server: Option<Server>,
    request_state: Option<BodyState>,
    response_state: Option<BodyState>,
    /// The bodies are not whole.
    request_missing: bool,
    response_missing: bool,
    /// Headers that followed the bodies.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    request_trailers: Vec<Pair>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    response_trailers: Vec<Pair>,
}

#[derive(Serialize, Deserialize)]
struct App {
    name: String,
    pid: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Server {
    address: Option<SocketAddr>,
    reused: bool,
    tls_version: Option<String>,
    cipher: Option<String>,
    /// Whether one was sent, if the server asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_certificate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy: Option<String>,
}

/// Write the HTTP and WebSocket flows. Others have no place in HAR and are
/// left out. Returns how many were written.
pub fn write_har(
    to: impl Write,
    version: &str,
    flows: impl IntoIterator<Item = Flow>,
) -> Result<usize, FileError> {
    let mut to = BufWriter::new(to);
    let creator = json!({"name": "PeekWire", "version": version});
    write!(
        to,
        "{{\"log\":{{\"version\":\"1.2\",\"creator\":{creator},\"pages\":[],\"entries\":["
    )?;
    let mut count = 0;
    for flow in flows {
        if !matches!(flow.kind, FlowKind::Http | FlowKind::WebSocket) {
            continue;
        }
        to.write_all(if count == 0 { b"\n" } else { b",\n" })?;
        serde_json::to_writer(&mut to, &entry(&flow)).map_err(io::Error::from)?;
        count += 1;
    }
    to.write_all(b"\n]}}\n")?;
    to.flush()?;
    Ok(count)
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

fn entry(flow: &Flow) -> Value {
    let phases = flow.phases();
    let duration = flow
        .timing
        .finished
        .unwrap_or_else(|| flow.timing.clock.elapsed());
    // Readers expect the parts to add up to the whole. A tunnel was opened
    // before its request, so that time is not a part.
    let part_of_request = flow
        .server
        .as_ref()
        .is_none_or(|server| server.opened == Opened::During);
    let opening = |time: Option<Duration>| match time.filter(|_| part_of_request) {
        Some(time) => ms(time),
        None => -1.0,
    };
    let connect = phases
        .connect
        .map(|connect| connect.saturating_add(phases.tls.unwrap_or_default()));
    // Sending may go on while connecting, which must not count twice.
    let known = [phases.wait, phases.receive]
        .into_iter()
        .chain(
            part_of_request
                .then_some([phases.dns, connect])
                .into_iter()
                .flatten(),
        )
        .flatten()
        .fold(Duration::ZERO, Duration::saturating_add);
    let send = phases
        .send
        .unwrap_or_default()
        .min(duration.saturating_sub(known));
    let started = OffsetDateTime::from(flow.timing.started);
    let extra = Extra {
        app: flow.app.as_deref().map(|app| App {
            name: app.name.clone(),
            pid: app.pid,
        }),
        error: flow.error.clone(),
        phases: Some(phases),
        duration: Some(ms(duration)),
        server: flow.server.as_ref().map(|server| {
            let connection = &server.connection;
            Server {
                address: connection.address,
                reused: server.opened == Opened::Earlier,
                tls_version: connection.tls.as_ref().map(|tls| tls.version.clone()),
                cipher: connection.tls.as_ref().map(|tls| tls.cipher.clone()),
                client_certificate: (connection.tls.as_ref())
                    .and_then(|tls| certificate_sent(tls.client_certificate)),
                proxy: connection.proxy.clone(),
            }
        }),
        request_state: Some(flow.request_body.state),
        response_state: Some(flow.response_body.state),
        request_missing: flow.request_body.is_partial(),
        response_missing: flow.response_body.is_partial(),
        request_trailers: named(&flow.request_trailers),
        response_trailers: named(&flow.response_trailers),
    };
    let mut entry = json!({
        "startedDateTime": started.format(&Rfc3339).unwrap_or_default(),
        "time": ms(duration),
        "request": request(flow),
        "response": response(flow),
        "cache": {},
        "timings": {
            "blocked": -1,
            "dns": opening(phases.dns),
            "connect": opening(connect),
            "ssl": opening(phases.tls),
            "send": ms(send),
            "wait": phases.wait.map_or(0.0, ms),
            "receive": phases.receive.map_or(0.0, ms),
        },
        "_peekwire": extra,
    });
    if let Some(address) = flow.server.as_ref().and_then(|s| s.connection.address) {
        entry["serverIPAddress"] = address.ip().to_string().into();
    }
    if flow.kind == FlowKind::WebSocket {
        entry["_resourceType"] = "websocket".into();
        entry["_webSocketMessages"] = flow
            .messages
            .iter()
            .map(|message| socket_message(flow, message))
            .collect();
    }
    entry
}

fn socket_message(flow: &Flow, message: &Message) -> Value {
    let (opcode, data) = match &message.payload {
        Payload::Text(text) => (1, text.clone()),
        Payload::Binary(data) => (2, BASE64_STANDARD.encode(data)),
    };
    let at = flow.timing.started + message.at;
    let at = at.duration_since(SystemTime::UNIX_EPOCH);
    json!({
        "type": if message.direction == Direction::ToServer { "send" } else { "receive" },
        "time": at.unwrap_or_default().as_secs_f64(),
        "opcode": opcode,
        "data": data,
    })
}

fn named(headers: &[Header]) -> Vec<Pair> {
    headers
        .iter()
        .map(|h| Pair {
            name: h.name.clone(),
            value: String::from_utf8_lossy(&h.value).into_owned(),
        })
        .collect()
}

fn from_named(pairs: Vec<Pair>) -> Vec<Header> {
    pairs
        .into_iter()
        .map(|Pair { name, value }| Header {
            name,
            value: value.into(),
        })
        .collect()
}

fn headers(headers: &[Header]) -> Value {
    headers
        .iter()
        .map(|h| json!({"name": h.name, "value": String::from_utf8_lossy(&h.value)}))
        .collect()
}

fn version(version: &str) -> &str {
    // As browsers write it.
    match version {
        "HTTP/2.0" => "h2",
        version => version,
    }
}

fn request(flow: &Flow) -> Value {
    let query = flow.url.split('#').next().and_then(|u| u.split_once('?'));
    let query: Vec<_> = query
        .map(|(_, query)| pairs(query))
        .unwrap_or_default()
        .into_iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let cookies: Vec<_> = flow
        .request_headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("cookie"))
        .flat_map(|h| {
            let value = String::from_utf8_lossy(&h.value).into_owned();
            value.split(';').map(cookie).collect::<Vec<_>>()
        })
        .collect();
    let mut request = json!({
        "method": flow.method,
        "url": flow.url,
        "httpVersion": version(&flow.request_version),
        "headers": headers(&flow.request_headers),
        "queryString": query,
        "cookies": cookies,
        "headersSize": -1,
        "bodySize": body_size(flow, &flow.request_body),
    });
    if flow.request_body.size > 0 && flow.kind == FlowKind::Http {
        let content = flow.raw_content(Direction::ToServer).decode(MAX_CONTENT);
        let mime = header(&flow.request_headers, "content-type").unwrap_or_default();
        let mut post = json!({"mimeType": mime});
        put_text(&mut post, &content.data);
        if content.note == ContentNote::Encoded {
            post["_encoded"] = true.into();
        }
        request["postData"] = post;
    }
    request
}

fn response(flow: &Flow) -> Value {
    let content = flow.raw_content(Direction::ToClient).decode(MAX_CONTENT);
    let is_http = flow.kind == FlowKind::Http;
    let mut body = json!({
        "size": if is_http { content.data.len() } else { 0 },
        "mimeType": header(&flow.response_headers, "content-type").unwrap_or("x-unknown"),
    });
    if !content.data.is_empty() {
        put_text(&mut body, &content.data);
        let saved = content.data.len() as i64 - flow.response_body.size as i64;
        if !flow.response_body.is_partial() && saved > 0 {
            body["compression"] = saved.into();
        }
        if content.note == ContentNote::Encoded {
            body["_encoded"] = true.into();
        }
    }
    let cookies: Vec<_> = flow
        .response_headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("set-cookie"))
        .map(|h| {
            let value = String::from_utf8_lossy(&h.value);
            cookie(value.split(';').next().unwrap_or_default())
        })
        .collect();
    let mut response = json!({
        "status": flow.status.unwrap_or(0),
        "statusText": "",
        "httpVersion": version(&flow.response_version),
        "headers": headers(&flow.response_headers),
        "cookies": cookies,
        "content": body,
        "redirectURL": header(&flow.response_headers, "location").unwrap_or_default(),
        "headersSize": -1,
        "bodySize": body_size(flow, &flow.response_body),
        "_transferSize": flow.response_body.size,
    });
    if let Some(error) = &flow.error {
        response["_error"] = error.as_str().into();
    }
    response
}

fn body_size(flow: &Flow, body: &Body) -> i64 {
    // For sockets, our number counts messages.
    if flow.kind == FlowKind::Http {
        body.size as i64
    } else {
        0
    }
}

fn put_text(content: &mut Value, data: &[u8]) {
    match std::str::from_utf8(data) {
        Ok(text) => content["text"] = text.into(),
        Err(_) => {
            content["text"] = BASE64_STANDARD.encode(data).into();
            content["encoding"] = "base64".into();
        }
    }
}

fn cookie(cookie: &str) -> Value {
    let (name, value) = cookie.split_once('=').unwrap_or((cookie, ""));
    json!({"name": name.trim(), "value": value.trim()})
}

/// The decoded parameters of a query.
fn pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (unescape(name), unescape(value))
        })
        .collect()
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = bytes
            .get(at + 1..at + 3)
            .filter(|hex| bytes[at] == b'%' && hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (hex, bytes[at]) {
            (Some(byte), _) => {
                out.push(byte);
                at += 2;
            }
            (None, b'+') => out.push(b' '),
            (None, byte) => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// Reading. Every field may be missing: writers take liberties.

#[derive(Deserialize)]
struct File {
    log: Log,
}

#[derive(Deserialize)]
struct Log {
    entries: Vec<Entry>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entry {
    started_date_time: String,
    time: Option<f64>,
    request: Side,
    response: Side,
    timings: Timings,
    #[serde(rename = "serverIPAddress")]
    server_ip_address: Option<String>,
    #[serde(rename = "_webSocketMessages")]
    messages: Option<Vec<SocketMessage>>,
    #[serde(rename = "_peekwire")]
    extra: Extra,
}

/// A request or a response.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Side {
    method: String,
    url: String,
    status: Option<f64>,
    http_version: Option<String>,
    headers: Vec<Pair>,
    post_data: Option<Text>,
    content: Option<Text>,
    body_size: Option<f64>,
    #[serde(rename = "_transferSize")]
    transfer_size: Option<f64>,
    #[serde(rename = "_error")]
    error: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Pair {
    name: String,
    value: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Text {
    mime_type: Option<String>,
    size: Option<f64>,
    text: Option<String>,
    encoding: Option<String>,
    params: Vec<Pair>,
    #[serde(rename = "_encoded")]
    encoded: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Timings {
    blocked: Option<f64>,
    dns: Option<f64>,
    connect: Option<f64>,
    ssl: Option<f64>,
    send: Option<f64>,
    wait: Option<f64>,
    receive: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SocketMessage {
    r#type: String,
    time: f64,
    opcode: f64,
    data: String,
}

/// Read a HAR file. Flows get new ids.
pub fn read_har(mut from: impl Read, mut each: impl FnMut(Flow)) -> Result<(), FileError> {
    let mut data = Vec::new();
    from.read_to_end(&mut data)?;
    // Some Windows programs begin files with this mark.
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    let file: File = serde_json::from_slice(data).map_err(|_| FileError::Unknown)?;
    for entry in file.log.entries {
        each(entry.into_flow());
    }
    Ok(())
}

/// A year. Longer times are mistakes, and enormous ones cannot be added up.
const MAX_MS: f64 = 366.0 * 24.0 * 3600.0 * 1000.0;

/// A time in milliseconds. HAR uses -1 for what does not apply.
pub(crate) fn duration(ms: Option<f64>) -> Option<Duration> {
    ms.filter(|ms| (0.0..=MAX_MS).contains(ms))
        .and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok())
}

impl Entry {
    fn into_flow(self) -> Flow {
        let Self {
            request,
            response,
            timings,
            extra,
            ..
        } = self;
        let kind = if self.messages.is_some() {
            FlowKind::WebSocket
        } else {
            FlowKind::Http
        };
        let started = OffsetDateTime::parse(&self.started_date_time, &Rfc3339)
            .ok()
            // Some programs write the year 1 for an unknown time.
            .filter(|time| (1970..2200).contains(&time.year()))
            .map_or(SystemTime::UNIX_EPOCH, SystemTime::from);
        let method = Some(request.method.as_str()).filter(|m| !m.is_empty());
        let mut flow = Flow::new(
            FlowId::next(),
            kind,
            method.unwrap_or("GET"),
            request.url.clone(),
        );
        flow.app = extra.app.map(|app| {
            Arc::new(ClientInfo {
                name: app.name,
                pid: app.pid,
                path: None,
            })
        });
        flow.request_version = request.version();
        flow.response_version = response.version();
        flow.status = response
            .status
            .map(|status| status as u16)
            .filter(|status| *status > 0);
        flow.error = extra.error.or(response.error.clone());
        flow.request_trailers = from_named(extra.request_trailers);
        flow.response_trailers = from_named(extra.response_trailers);

        let state = |state: Option<BodyState>| state.unwrap_or(BodyState::Complete);
        let is_socket = kind == FlowKind::WebSocket;
        (flow.request_headers, flow.request_body) =
            request.into_parts(state(extra.request_state), extra.request_missing);
        (flow.response_headers, flow.response_body) =
            response.into_parts(state(extra.response_state), extra.response_missing);

        // HAR counts TLS as a part of connecting.
        let tls = duration(timings.ssl);
        let phases = extra.phases.unwrap_or_else(|| Phases {
            dns: duration(timings.dns),
            connect: duration(timings.connect).map(|c| c.saturating_sub(tls.unwrap_or_default())),
            tls,
            send: duration(timings.send),
            wait: duration(timings.wait),
            receive: duration(timings.receive),
        });
        let total = duration(extra.duration.or(self.time)).unwrap_or_default();
        let blocked = duration(timings.blocked).unwrap_or_default();
        flow.known_phases = Some(phases);
        flow.timing = Timing {
            started,
            request_sent: phases.send.map(|send| blocked.saturating_add(send)),
            response_started: phases
                .receive
                .map(|receive| total.saturating_sub(receive))
                .filter(|_| flow.status.is_some()),
            finished: Some(total),
            ..Timing::start()
        };
        flow.server = server(extra.server, self.server_ip_address, &phases);

        let messages: VecDeque<_> = self
            .messages
            .unwrap_or_default()
            .into_iter()
            .map(|message| message.into_message(started))
            .collect();
        if is_socket {
            // Those of the handshake, which has no content.
            flow.request_body.size = 0;
            flow.response_body.size = 0;
            for message in &messages {
                flow.body_mut(message.direction).size += message.size() as u64;
            }
        }
        flow.messages = messages;
        flow
    }
}

fn server(known: Option<Server>, ip: Option<String>, phases: &Phases) -> Option<ServerUse> {
    let known = known.map(|known| known.into_use(phases));
    known.or_else(|| {
        // Browsers write IPv6 addresses in brackets.
        let ip: IpAddr = ip?.trim_matches(['[', ']']).parse().ok()?;
        Some(server_at(SocketAddr::new(ip, 0), None, phases))
    })
}

impl Server {
    fn into_use(self, phases: &Phases) -> ServerUse {
        let known = self;
        ServerUse {
            opened: if known.reused {
                Opened::Earlier
            } else {
                Opened::Before
            },
            connection: Arc::new(ServerConnection {
                address: known.address,
                dns: phases.dns,
                connect: phases.connect.unwrap_or_default(),
                tls: known.tls_version.map(|version| TlsSession {
                    version,
                    cipher: known.cipher.unwrap_or_default(),
                    handshake: phases.tls.unwrap_or_default(),
                    client_certificate: client_certificate(known.client_certificate),
                }),
                proxy: known.proxy,
            }),
        }
    }
}

/// As PeekWire writes it.
pub(crate) fn known_version(text: &str) -> String {
    match text.to_ascii_lowercase().as_str() {
        "h2" | "http/2" | "http/2.0" => "HTTP/2.0",
        "h3" | "http/3" | "http/3.0" => "HTTP/3.0",
        "http/1.1" => "HTTP/1.1",
        "http/1.0" => "HTTP/1.0",
        _ => text,
    }
    .to_owned()
}

/// For files that know only this much about the connection.
pub(crate) fn server_at(
    address: SocketAddr,
    tls: Option<(String, Option<String>)>,
    phases: &Phases,
) -> ServerUse {
    let (tls_version, cipher) = tls.unzip();
    let known = Server {
        address: Some(address),
        reused: phases.connect.is_none(),
        tls_version,
        cipher: cipher.flatten(),
        client_certificate: None,
        proxy: None,
    };
    known.into_use(phases)
}

impl Side {
    fn version(&self) -> String {
        known_version(self.http_version.as_deref().unwrap_or_default())
    }

    fn into_parts(self, state: BodyState, missing: bool) -> (Vec<Header>, Body) {
        let headers = from_named(self.headers);
        let size = |size: Option<f64>| size.filter(|size| *size >= 0.0).map(|size| size as u64);
        let wire = size(self.body_size).filter(|size| *size > 0);
        let wire = wire.or(size(self.transfer_size));
        let text = self.post_data.or(self.content).unwrap_or_default();
        let content_size = size(text.size);
        let encoded = text.encoded;
        let data = text.into_data();
        // Some programs give the size of a request body but leave the content out.
        let left_out = content_size.is_none()
            && data.is_empty()
            && self.body_size.is_some_and(|size| size > 0.0);
        let missing =
            missing || left_out || content_size.is_some_and(|size| size > data.len() as u64);
        let body = Body {
            size: wire.or(content_size).unwrap_or(0).max(if missing {
                1
            } else {
                // Reported as nothing if it came from a cache.
                u64::from(!data.is_empty())
            }),
            state,
            evicted: false,
            decoded: !encoded,
            missing,
            data,
        };
        (headers, body)
    }
}

impl Text {
    fn into_data(self) -> Vec<u8> {
        let base64 = self.encoding.is_some_and(|e| e == "base64");
        match self.text {
            Some(text) if base64 => BASE64_STANDARD
                .decode(&text)
                .unwrap_or_else(|_| text.into_bytes()),
            Some(text) if !text.is_empty() => text.into_bytes(),
            _ => {
                let form = self
                    .mime_type
                    .is_some_and(|mime| mime.contains("x-www-form-urlencoded"));
                let params = self.params.iter().filter(|_| form);
                let pairs: Vec<_> = params.map(|p| format!("{}={}", p.name, p.value)).collect();
                pairs.join("&").into_bytes()
            }
        }
    }
}

impl SocketMessage {
    fn into_message(self, started: SystemTime) -> Message {
        let at = Duration::try_from_secs_f64(self.time)
            .ok()
            .and_then(|at| SystemTime::UNIX_EPOCH.checked_add(at));
        Message {
            direction: if self.r#type == "send" {
                Direction::ToServer
            } else {
                Direction::ToClient
            },
            payload: if self.opcode == 1.0 {
                Payload::Text(self.data)
            } else {
                let data = BASE64_STANDARD.decode(&self.data);
                Payload::Binary(data.unwrap_or_else(|_| self.data.into_bytes()).into())
            },
            at: at
                .and_then(|at| at.duration_since(started).ok())
                .unwrap_or_default(),
        }
    }
}
