//! The session file: everything recorded, exactly as it was.
//!
//! A line of JSON names the format, so that it can be told apart without
//! reading the rest. A zstd stream follows, with one record per flow: the
//! length of its JSON, the JSON, and the bytes of both bodies.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::SocketAddr,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use peekwire_engine::{
    ClientCertificate, Direction, FlowId, Header, Opened, Payload, ServerConnection, ServerUse,
    TlsSession, TunnelReason,
};
use serde::{Deserialize, Serialize};

use crate::{
    body::{Body, BodyState},
    flow::{Asked, Flow, FlowKind, Message, Phases, Timing, message_cost},
    store::ClientInfo,
};

/// Raised when older programs could no longer read the file.
const FORMAT_VERSION: u32 = 1;
const FORMAT: &str = "peekwire-session";
/// Protect against absurd lengths in a damaged file.
const MAX_FIRST_LINE: u64 = 4096;
const MAX_JSON: u64 = 512 * 1024 * 1024;
/// As much as a HAR file can bring. A few bytes can claim, and even hold, far more.
const MAX_BODY: u64 = 256 * 1024 * 1024;
const COMPRESSION: i32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("this is not a file that PeekWire can open")]
    Unknown,
    #[error("this file was made by a newer PeekWire. Update PeekWire to open it")]
    Newer,
    #[error("only Charles itself can read this file. Open it there and save it in the JSON format")]
    OldCharles,
}

#[derive(Serialize, Deserialize)]
struct Head {
    format: String,
    format_version: u32,
}

/// Times are in nanoseconds.
#[derive(Serialize, Deserialize)]
struct Record {
    kind: FlowKind,
    app: Option<App>,
    method: String,
    url: String,
    request_version: String,
    request_headers: Vec<Pair>,
    request_body: BodyRecord,
    status: Option<u16>,
    response_version: String,
    response_headers: Vec<Pair>,
    response_body: BodyRecord,
    messages: Vec<MessageRecord>,
    messages_evicted: u64,
    error: Option<String>,
    tunnel: Option<Tunnel>,
    server: Option<Server>,
    started: u64,
    request_sent: Option<u64>,
    response_started: Option<u64>,
    finished: Option<u64>,
    known_phases: Option<Phases>,
    // Since 0.2. Older programs leave them out and pass over them.
    #[serde(default)]
    asked: Option<Asked>,
    #[serde(default)]
    rules: Vec<String>,
    #[serde(default)]
    notes: Vec<String>,
    // Since 0.3.
    #[serde(default)]
    request_trailers: Vec<Pair>,
    #[serde(default)]
    response_trailers: Vec<Pair>,
}

/// A header. Values can hold any bytes, so each byte becomes one character.
#[derive(Serialize, Deserialize)]
struct Pair(String, String);

#[derive(Serialize, Deserialize)]
struct App {
    name: String,
    pid: u32,
    path: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct BodyRecord {
    kept: u64,
    size: u64,
    state: BodyState,
    evicted: bool,
    decoded: bool,
    missing: bool,
}

#[derive(Serialize, Deserialize)]
struct MessageRecord {
    to_server: bool,
    text: Option<String>,
    base64: Option<String>,
    at: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Tunnel {
    Bypassed,
    Rejected,
    NotHttp,
    NetworkCheck,
    OtherApp,
}

#[derive(Serialize, Deserialize)]
struct Server {
    address: Option<SocketAddr>,
    dns: Option<u64>,
    connect: u64,
    tls: Option<Tls>,
    opened: OpenedRecord,
    /// Since 0.3.
    #[serde(default)]
    proxy: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Tls {
    version: String,
    cipher: String,
    handshake: u64,
    /// Whether one was sent, if the server asked. Since 0.3.
    #[serde(default)]
    client_certificate: Option<bool>,
}

/// What files say about [`ClientCertificate`].
pub(crate) fn certificate_sent(certificate: ClientCertificate) -> Option<bool> {
    match certificate {
        ClientCertificate::NotAsked => None,
        ClientCertificate::Missing => Some(false),
        ClientCertificate::Sent => Some(true),
    }
}

pub(crate) fn client_certificate(sent: Option<bool>) -> ClientCertificate {
    match sent {
        None => ClientCertificate::NotAsked,
        Some(false) => ClientCertificate::Missing,
        Some(true) => ClientCertificate::Sent,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OpenedRecord {
    Before,
    During,
    Earlier,
}

fn nanos(time: Duration) -> u64 {
    time.as_nanos() as u64
}

/// Write flows to a session file.
pub fn write_session(
    mut to: impl Write,
    flows: impl IntoIterator<Item = Flow>,
) -> Result<(), FileError> {
    let head = Head {
        format: FORMAT.to_owned(),
        format_version: FORMAT_VERSION,
    };
    serde_json::to_writer(&mut to, &head).map_err(io::Error::from)?;
    to.write_all(b"\n")?;
    let mut to = zstd::stream::write::Encoder::new(to, COMPRESSION)?;
    for mut flow in flows {
        fit(&mut flow, MAX_JSON, MAX_BODY)?;
        let json = serde_json::to_vec(&Record::from(&flow)).map_err(io::Error::from)?;
        to.write_all(&(json.len() as u64).to_le_bytes())?;
        to.write_all(&json)?;
        to.write_all(flow.request_body.data())?;
        to.write_all(flow.response_body.data())?;
    }
    to.finish()?.flush()?;
    Ok(())
}

/// Leave out what [`read_flow`] would refuse, because everything after it would
/// be lost as well: the oldest messages, and the end of a body.
fn fit(flow: &mut Flow, max_json: u64, max_body: u64) -> io::Result<()> {
    for body in [&mut flow.request_body, &mut flow.response_body] {
        if body.data.len() as u64 > max_body {
            body.data.truncate(max_body as usize);
            body.missing = true;
        }
    }
    // No byte takes more than six in JSON, and few flows come near the limit.
    let size: usize = flow.messages.iter().map(message_cost).sum();
    if (size as u64).saturating_mul(6) <= max_json / 2 {
        return Ok(());
    }
    let mut messages = std::mem::take(&mut flow.messages);
    let mut left = max_json
        .saturating_sub(json_size(&Record::from(&*flow))?)
        // The number of messages left out grows.
        .saturating_sub(20);
    let mut kept = 0;
    for message in messages.iter().rev() {
        // And a comma.
        let size = json_size(&MessageRecord::from(message))? + 1;
        if size > left {
            break;
        }
        left -= size;
        kept += 1;
    }
    let left_out = messages.len() - kept;
    messages.drain(..left_out);
    flow.messages_evicted += left_out as u64;
    flow.messages = messages;
    Ok(())
}

fn json_size(value: &impl Serialize) -> io::Result<u64> {
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0 += data.len() as u64;
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

/// Whether the file starts like a session file.
pub fn is_session(start: &[u8]) -> bool {
    start.starts_with(format!("{{\"format\":\"{FORMAT}\"").as_bytes())
}

/// Read a session file. Flows get new ids. Returns `false` if the end of the
/// file is missing or damaged, in which case everything before it is still read.
pub fn read_session(from: impl Read, mut each: impl FnMut(Flow)) -> Result<bool, FileError> {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    from.by_ref()
        .take(MAX_FIRST_LINE)
        .read_until(b'\n', &mut line)?;
    let head: Head = serde_json::from_slice(&line).map_err(|_| FileError::Unknown)?;
    if head.format != FORMAT {
        return Err(FileError::Unknown);
    }
    if head.format_version > FORMAT_VERSION {
        return Err(FileError::Newer);
    }
    let mut from = BufReader::new(zstd::stream::read::Decoder::with_buffer(from)?);
    loop {
        match from.fill_buf() {
            Ok([]) => return Ok(true),
            Ok(_) => {}
            Err(_) => return Ok(false),
        }
        match read_flow(&mut from) {
            Ok(flow) => each(flow),
            Err(_) => return Ok(false),
        }
    }
}

fn read_flow(from: &mut impl Read) -> io::Result<Flow> {
    let mut length = [0; 8];
    from.read_exact(&mut length)?;
    let length = u64::from_le_bytes(length);
    if length > MAX_JSON {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut take = |length: u64| {
        let mut data = Vec::new();
        // Grows with what is really there, not with what the file claims.
        from.by_ref().take(length).read_to_end(&mut data)?;
        if data.len() as u64 == length {
            Ok(data)
        } else {
            Err(io::Error::from(io::ErrorKind::UnexpectedEof))
        }
    };
    let record: Record = serde_json::from_slice(&take(length)?)?;
    if record.request_body.kept.max(record.response_body.kept) > MAX_BODY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let request = take(record.request_body.kept)?;
    let response = take(record.response_body.kept)?;
    Ok(record.into_flow(request, response))
}

impl From<&Flow> for Record {
    fn from(flow: &Flow) -> Self {
        let timing = &flow.timing;
        // What still runs ends here for whoever opens the file.
        let finished = timing.finished.unwrap_or_else(|| timing.clock.elapsed());
        Self {
            kind: flow.kind,
            app: flow.app.as_deref().map(|app| App {
                name: app.name.clone(),
                pid: app.pid,
                path: app.path.as_ref().map(|path| path.display().to_string()),
            }),
            method: flow.method.clone(),
            url: flow.url.clone(),
            request_version: flow.request_version.clone(),
            request_headers: pairs(&flow.request_headers),
            request_body: (&flow.request_body).into(),
            status: flow.status,
            response_version: flow.response_version.clone(),
            response_headers: pairs(&flow.response_headers),
            response_body: (&flow.response_body).into(),
            messages: flow.messages.iter().map(Into::into).collect(),
            messages_evicted: flow.messages_evicted,
            error: flow.error.clone(),
            tunnel: flow.tunnel.map(|reason| match reason {
                TunnelReason::Bypassed => Tunnel::Bypassed,
                TunnelReason::Rejected => Tunnel::Rejected,
                TunnelReason::NotHttp => Tunnel::NotHttp,
                TunnelReason::NetworkCheck => Tunnel::NetworkCheck,
                TunnelReason::OtherApp => Tunnel::OtherApp,
            }),
            server: flow.server.as_ref().map(Into::into),
            started: nanos(
                timing
                    .started
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default(),
            ),
            request_sent: timing.request_sent.map(nanos),
            response_started: timing.response_started.map(nanos),
            finished: Some(nanos(finished)),
            known_phases: flow.known_phases,
            asked: flow.asked.clone(),
            rules: flow.rules.clone(),
            notes: flow.notes.clone(),
            request_trailers: pairs(&flow.request_trailers),
            response_trailers: pairs(&flow.response_trailers),
        }
    }
}

impl Record {
    fn into_flow(self, request: Vec<u8>, response: Vec<u8>) -> Flow {
        let time = |time: Option<u64>| time.map(Duration::from_nanos);
        let mut flow = Flow::new(FlowId::next(), self.kind, &self.method, self.url);
        flow.app = self.app.map(|app| {
            Arc::new(ClientInfo {
                name: app.name,
                pid: app.pid,
                path: app.path.map(Into::into),
            })
        });
        flow.request_version = self.request_version;
        flow.request_headers = headers(self.request_headers);
        flow.request_body = self.request_body.into_body(request);
        flow.status = self.status;
        flow.response_version = self.response_version;
        flow.response_headers = headers(self.response_headers);
        flow.response_body = self.response_body.into_body(response);
        flow.messages = self.messages.into_iter().map(Into::into).collect();
        flow.messages_evicted = self.messages_evicted;
        flow.error = self.error;
        flow.tunnel = self.tunnel.map(|reason| match reason {
            Tunnel::Bypassed => TunnelReason::Bypassed,
            Tunnel::Rejected => TunnelReason::Rejected,
            Tunnel::NotHttp => TunnelReason::NotHttp,
            Tunnel::NetworkCheck => TunnelReason::NetworkCheck,
            Tunnel::OtherApp => TunnelReason::OtherApp,
        });
        flow.server = self.server.map(Into::into);
        flow.known_phases = self.known_phases;
        flow.asked = self.asked;
        flow.rules = self.rules;
        flow.notes = self.notes;
        flow.request_trailers = headers(self.request_trailers);
        flow.response_trailers = headers(self.response_trailers);
        flow.timing = Timing {
            started: UNIX_EPOCH
                .checked_add(Duration::from_nanos(self.started))
                .unwrap_or(UNIX_EPOCH),
            request_sent: time(self.request_sent),
            response_started: time(self.response_started),
            finished: time(self.finished),
            ..Timing::start()
        };
        flow
    }
}

fn pairs(headers: &[Header]) -> Vec<Pair> {
    headers
        .iter()
        .map(|h| Pair(h.name.clone(), h.value.iter().map(|b| *b as char).collect()))
        .collect()
}

fn headers(pairs: Vec<Pair>) -> Vec<Header> {
    pairs
        .into_iter()
        .map(|Pair(name, value)| Header {
            name,
            value: value.chars().map(|c| c as u8).collect::<Vec<_>>().into(),
        })
        .collect()
}

impl From<&Body> for BodyRecord {
    fn from(body: &Body) -> Self {
        Self {
            kept: body.data.len() as u64,
            size: body.size,
            state: match body.state {
                BodyState::Open => BodyState::Broken,
                state => state,
            },
            evicted: body.evicted,
            decoded: body.decoded,
            missing: body.missing,
        }
    }
}

impl BodyRecord {
    fn into_body(self, data: Vec<u8>) -> Body {
        Body {
            data,
            size: self.size,
            state: self.state,
            evicted: self.evicted,
            decoded: self.decoded,
            missing: self.missing,
        }
    }
}

impl From<&Message> for MessageRecord {
    fn from(message: &Message) -> Self {
        let (text, base64) = match &message.payload {
            Payload::Text(text) => (Some(text.to_string()), None),
            Payload::Binary(data) => (None, Some(BASE64_STANDARD.encode(data))),
        };
        Self {
            to_server: message.direction == Direction::ToServer,
            text,
            base64,
            at: nanos(message.at),
        }
    }
}

impl From<MessageRecord> for Message {
    fn from(record: MessageRecord) -> Self {
        let binary = record.base64.map(|data| {
            let data = BASE64_STANDARD.decode(data).unwrap_or_default();
            Payload::Binary(data.into())
        });
        Self {
            direction: if record.to_server {
                Direction::ToServer
            } else {
                Direction::ToClient
            },
            payload: binary.unwrap_or_else(|| Payload::Text(record.text.unwrap_or_default())),
            at: Duration::from_nanos(record.at),
        }
    }
}

impl From<&ServerUse> for Server {
    fn from(server: &ServerUse) -> Self {
        let connection = &server.connection;
        Self {
            address: connection.address,
            dns: connection.dns.map(nanos),
            connect: nanos(connection.connect),
            tls: connection.tls.as_ref().map(|tls| Tls {
                version: tls.version.clone(),
                cipher: tls.cipher.clone(),
                handshake: nanos(tls.handshake),
                client_certificate: certificate_sent(tls.client_certificate),
            }),
            proxy: connection.proxy.clone(),
            opened: match server.opened {
                Opened::Before => OpenedRecord::Before,
                Opened::During => OpenedRecord::During,
                Opened::Earlier => OpenedRecord::Earlier,
            },
        }
    }
}

impl From<Server> for ServerUse {
    fn from(server: Server) -> Self {
        Self {
            connection: Arc::new(ServerConnection {
                address: server.address,
                dns: server.dns.map(Duration::from_nanos),
                connect: Duration::from_nanos(server.connect),
                tls: server.tls.map(|tls| TlsSession {
                    version: tls.version,
                    cipher: tls.cipher,
                    handshake: Duration::from_nanos(tls.handshake),
                    client_certificate: client_certificate(tls.client_certificate),
                }),
                proxy: server.proxy,
            }),
            opened: match server.opened {
                OpenedRecord::Before => Opened::Before,
                OpenedRecord::During => Opened::During,
                OpenedRecord::Earlier => Opened::Earlier,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_could_not_be_read_again_is_left_out() {
        let mut flow = Flow::new(FlowId(1), FlowKind::WebSocket, "GET", "wss://a/".into());
        for number in 0..100 {
            flow.messages.push_back(Message {
                direction: Direction::ToClient,
                payload: if number % 2 == 0 {
                    Payload::Text(format!("{number}\u{1}\"é"))
                } else {
                    Payload::Binary(vec![number; 50].into())
                },
                at: Duration::from_secs(1),
            });
        }
        flow.response_body.push(b"abcdef", 100);
        let whole = json_size(&Record::from(&flow)).unwrap();
        let mut same = flow.clone();
        fit(&mut same, whole + 100, 6).unwrap();
        assert_eq!((same.messages.len(), same.messages_evicted), (100, 0));
        assert!(!same.response_body.is_partial());

        fit(&mut flow, whole / 2, 5).unwrap();
        let size = json_size(&Record::from(&flow)).unwrap();
        assert!(size <= whole / 2 && size > whole / 2 - 200, "{size}");
        let kept = flow.messages.len();
        assert!(kept > 0);
        assert_eq!(flow.messages_evicted, 100 - kept as u64);
        // The newest ones stay.
        assert_eq!(flow.messages[kept - 1].size(), 50);
        assert_eq!(flow.response_body.data(), b"abcde");
        assert!(flow.response_body.is_partial());
    }
}
