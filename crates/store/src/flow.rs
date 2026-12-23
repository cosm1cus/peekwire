use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use peekwire_core::{DecodeError, decode};
use peekwire_engine::{
    ClientId, Direction, FlowId, Header, Opened, Payload, ServerUse, Side, TunnelReason,
};
use peekwire_protocols::{graphql, problem};
use serde::{Deserialize, Serialize};

use crate::{
    body::{Body, BodyState},
    store::ClientInfo,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FlowKind {
    Http,
    WebSocket,
    /// Passed on without a look inside.
    Tunnel,
    /// Opened and closed again without any content. Applications that do not
    /// accept the certificate do this, and browsers with spare connections.
    Unused,
    /// The server could not be reached.
    ConnectFailed,
    /// The TLS handshake with the application failed.
    ClientTlsFailed,
    /// The TLS handshake with the server failed.
    ServerTlsFailed,
}

/// Moments of an exchange, counted from its start.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub started: SystemTime,
    pub(crate) clock: Instant,
    pub request_sent: Option<Duration>,
    pub response_started: Option<Duration>,
    pub finished: Option<Duration>,
}

impl Timing {
    /// Of something that failed after `elapsed`.
    pub(crate) fn over(elapsed: Duration) -> Self {
        let now = SystemTime::now();
        Self {
            started: now.checked_sub(elapsed).unwrap_or(now),
            finished: Some(elapsed),
            ..Self::start()
        }
    }

    pub(crate) fn start() -> Self {
        Self {
            started: SystemTime::now(),
            clock: Instant::now(),
            request_sent: None,
            response_started: None,
            finished: None,
        }
    }

    pub fn started_ms(&self) -> u64 {
        self.started
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}

/// Where the time of an exchange went. A phase is `None` if it did not happen
/// or has not ended yet.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Phases {
    pub dns: Option<Duration>,
    pub connect: Option<Duration>,
    pub tls: Option<Duration>,
    pub send: Option<Duration>,
    /// For the first byte of the response.
    pub wait: Option<Duration>,
    pub receive: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub direction: Direction,
    pub payload: Payload,
    /// Counted from the start of the flow.
    pub at: Duration,
}

impl Message {
    pub fn size(&self) -> usize {
        match &self.payload {
            Payload::Text(text) => text.len(),
            Payload::Binary(data) => data.len(),
        }
    }
}

/// The recorded bytes of a body, not decoded yet.
pub struct RawContent {
    data: Vec<u8>,
    encoding: String,
}

/// What the end of a [`Content`] means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentNote {
    Whole,
    /// Cut at the limit that was asked for.
    Cut,
    /// Decoded up to a damaged place.
    Damaged,
    /// Not decoded, because the encoding is unknown.
    Encoded,
}

#[derive(Debug, Clone)]
pub struct Content {
    pub data: Vec<u8>,
    pub note: ContentNote,
}

impl RawContent {
    pub fn decode(self, limit: usize) -> Content {
        // Answers without a body still name the encoding it would have.
        if self.data.is_empty() {
            return Content {
                data: self.data,
                note: ContentNote::Whole,
            };
        }
        let (note, mut data) = match decode(&self.data, &self.encoding, limit) {
            Ok(decoded) if decoded.truncated => (ContentNote::Cut, decoded.data),
            Ok(decoded) => (ContentNote::Whole, decoded.data),
            Err(DecodeError::Damaged(partial)) => (ContentNote::Damaged, partial),
            Err(DecodeError::UnknownEncoding(_)) => (ContentNote::Encoded, self.data),
        };
        data.truncate(limit);
        Content { data, note }
    }
}

/// The most lines that rules can add to one flow.
const MAX_NOTES: usize = 200;

/// What an application asked for, if rules made something else of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub method: String,
    pub url: String,
}

/// One row of the traffic list: an exchange, a tunnel or a failed connection.
#[derive(Debug, Clone)]
pub struct Flow {
    pub id: FlowId,
    pub kind: FlowKind,
    pub client: Option<ClientId>,
    pub app: Option<Arc<ClientInfo>>,
    pub method: String,
    pub url: String,
    pub host: String,
    pub request_version: String,
    pub request_headers: Vec<Header>,
    pub request_body: Body,
    /// Headers that followed the body.
    pub request_trailers: Vec<Header>,
    pub status: Option<u16>,
    pub response_version: String,
    pub response_headers: Vec<Header>,
    pub response_body: Body,
    pub response_trailers: Vec<Header>,
    /// What a GraphQL request asks for, such as `query Me`.
    pub operation: Option<String>,
    /// A failure reported inside a successful response, as GraphQL and gRPC do.
    pub problem: Option<String>,
    pub messages: VecDeque<Message>,
    /// Messages removed later to free memory.
    pub messages_evicted: u64,
    pub error: Option<String>,
    /// Why a tunnel was not looked into.
    pub tunnel: Option<TunnelReason>,
    pub server: Option<ServerUse>,
    pub timing: Timing,
    /// Set if rules changed the address or the method.
    pub asked: Option<Asked>,
    /// The rules that did something here, in their order.
    pub rules: Vec<String>,
    /// What rules have to tell, such as the output of scripts.
    pub notes: Vec<String>,
    /// Waits at a breakpoint.
    pub paused: Option<Side>,
    /// Known from a file instead of being measured.
    pub(crate) known_phases: Option<Phases>,
    /// The file this was opened from.
    pub source: Option<Arc<str>>,
    pub(crate) revision: u64,
}

impl Flow {
    pub(crate) fn new(id: FlowId, kind: FlowKind, method: &str, url: String) -> Self {
        Self {
            id,
            kind,
            client: None,
            app: None,
            method: method.to_owned(),
            host: host_of(&url).to_owned(),
            url,
            request_version: String::new(),
            request_headers: Vec::new(),
            request_body: Body::default(),
            request_trailers: Vec::new(),
            status: None,
            response_version: String::new(),
            response_headers: Vec::new(),
            response_body: Body::default(),
            response_trailers: Vec::new(),
            operation: None,
            problem: None,
            messages: VecDeque::new(),
            messages_evicted: 0,
            error: None,
            tunnel: None,
            server: None,
            timing: Timing::start(),
            asked: None,
            rules: Vec::new(),
            notes: Vec::new(),
            paused: None,
            known_phases: None,
            source: None,
            revision: 0,
        }
    }

    /// A quick copy with only what identifies the flow: no headers, bodies or
    /// messages.
    pub fn clone_without_content(&self) -> Self {
        Self {
            status: self.status,
            error: self.error.clone(),
            operation: self.operation.clone(),
            problem: self.problem.clone(),
            ..Self::new(self.id, self.kind, &self.method, self.url.clone())
        }
    }

    pub fn summary(&self) -> Summary {
        Summary {
            id: self.id.0,
            kind: self.kind,
            method: self.method.clone(),
            url: self.url.clone(),
            host: self.host.clone(),
            app: self.app.as_ref().map(|app| app.name.clone()),
            status: self.status,
            mime: self.mime(),
            request_size: self.request_body.size,
            response_size: self.response_body.size,
            messages: self.messages.len() as u64 + self.messages_evicted,
            started: self.timing.started_ms(),
            duration: self.timing.finished.map(|d| d.as_secs_f64() * 1000.0),
            error: self.error.clone(),
            operation: self.operation.clone(),
            problem: self.problem.clone(),
            source: self.source.clone(),
            by_rules: !self.rules.is_empty(),
            paused: self.paused.is_some(),
        }
    }

    /// The host this went to, and the one it was meant for.
    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        let asked = self.asked.as_ref().map(|asked| host_of(&asked.url));
        std::iter::once(self.host.as_str()).chain(asked)
    }

    /// Rules made something else of the request.
    pub(crate) fn change(&mut self, method: String, url: String, headers: Vec<Header>) {
        if self.asked.is_none() && (&self.method, &self.url) != (&method, &url) {
            self.asked = Some(Asked {
                method: self.method.clone(),
                url: self.url.clone(),
            });
        }
        host_of(&url).clone_into(&mut self.host);
        self.method = method;
        self.url = url;
        self.request_headers = headers;
    }

    pub(crate) fn add_rule(&mut self, rule: String) {
        // Many work on both the request and the response.
        if !self.rules.contains(&rule) {
            self.rules.push(rule);
        }
    }

    pub(crate) fn add_note(&mut self, note: String) {
        if self.notes.len() < MAX_NOTES {
            self.notes.push(note);
        }
    }

    pub fn phases(&self) -> Phases {
        if let Some(phases) = self.known_phases {
            return phases;
        }
        let mut phases = Phases::default();
        let mut opening = Duration::ZERO;
        if let Some(server) = &self.server
            && server.opened != Opened::Earlier
        {
            let connection = &server.connection;
            phases.dns = connection.dns;
            phases.connect = Some(connection.connect);
            phases.tls = connection.tls.as_ref().map(|tls| tls.handshake);
            if server.opened == Opened::During {
                opening = connection.dns.unwrap_or_default() + connection.connect;
            }
        }
        let timing = &self.timing;
        phases.send = timing.request_sent;
        if let Some(response) = timing.response_started {
            // A server may answer before it has read everything.
            let sent = timing.request_sent.unwrap_or_default().min(response);
            // Without a body, the request counts as sent before connecting.
            phases.wait = Some(response.saturating_sub(sent.max(opening)));
            phases.receive = timing.finished.map(|end| end.saturating_sub(response));
        }
        phases
    }

    pub fn headers(&self, direction: Direction) -> &[Header] {
        match direction {
            Direction::ToServer => &self.request_headers,
            Direction::ToClient => &self.response_headers,
        }
    }

    /// Headers that followed the body.
    pub fn trailers(&self, direction: Direction) -> &[Header] {
        match direction {
            Direction::ToServer => &self.request_trailers,
            Direction::ToClient => &self.response_trailers,
        }
    }

    pub fn body(&self, direction: Direction) -> &Body {
        match direction {
            Direction::ToServer => &self.request_body,
            Direction::ToClient => &self.response_body,
        }
    }

    /// What is needed to decode a body, to do it after [`Store::read`].
    ///
    /// [`Store::read`]: crate::Store::read
    pub fn raw_content(&self, direction: Direction) -> RawContent {
        let body = self.body(direction);
        let encoding: Vec<_> = self
            .headers(direction)
            .iter()
            .filter(|h| !body.decoded && h.name.eq_ignore_ascii_case("content-encoding"))
            .map(|h| String::from_utf8_lossy(&h.value))
            .collect();
        RawContent {
            data: body.data.clone(),
            encoding: encoding.join(","),
        }
    }

    /// The media type of the response, without parameters.
    pub fn mime(&self) -> Option<String> {
        let value = header(&self.response_headers, "content-type")?;
        let mime = value.split(';').next().unwrap_or_default().trim();
        Some(mime.to_ascii_lowercase())
    }

    /// Bytes that stay until the flow itself is removed.
    pub(crate) fn metadata_size(&self) -> usize {
        let headers = (self.request_headers.iter())
            .chain(&self.request_trailers)
            .chain(&self.response_headers)
            .chain(&self.response_trailers);
        size_of::<Self>()
            + 2 * self.url.len()
            + self
                .rules
                .iter()
                .chain(&self.notes)
                .chain(&self.operation)
                .chain(&self.problem)
                .map(String::len)
                .sum::<usize>()
            + headers
                .map(|h| size_of::<Header>() + h.name.len() + h.value.len())
                .sum::<usize>()
    }

    pub(crate) fn content_size(&self) -> usize {
        self.request_body.data.len()
            + self.response_body.data.len()
            + self.messages.iter().map(message_cost).sum::<usize>()
    }

    /// Whether the response may end without its body ever being read.
    pub(crate) fn body_is_whole(&self) -> bool {
        let body = &self.response_body;
        self.method == "HEAD"
            || matches!(self.status, Some(100..=199 | 204 | 304))
            || header(&self.response_headers, "content-length")
                .and_then(|length| length.trim().parse().ok())
                .is_some_and(|length: u64| length == body.size)
    }

    pub(crate) fn finish(&mut self) {
        let elapsed = self.timing.clock.elapsed();
        self.timing.finished.get_or_insert(elapsed);
    }

    pub(crate) fn body_mut(&mut self, direction: Direction) -> &mut Body {
        match direction {
            Direction::ToServer => &mut self.request_body,
            Direction::ToClient => &mut self.response_body,
        }
    }

    pub(crate) fn end_body(&mut self, direction: Direction, complete: bool) {
        let complete = match direction {
            Direction::ToServer => {
                let elapsed = self.timing.clock.elapsed();
                self.timing.request_sent.get_or_insert(elapsed);
                complete || self.request_body.size == 0
            }
            Direction::ToClient => {
                // A WebSocket goes on after its empty response.
                if self.kind != FlowKind::WebSocket {
                    self.finish();
                }
                complete || self.body_is_whole()
            }
        };
        self.body_mut(direction).state = if complete {
            BodyState::Complete
        } else {
            BodyState::Broken
        };
        self.recognise(direction);
    }

    pub(crate) fn set_trailers(&mut self, direction: Direction, trailers: Vec<Header>) {
        match direction {
            Direction::ToServer => self.request_trailers = trailers,
            Direction::ToClient => self.response_trailers = trailers,
        }
        // They may come after the end of the body.
        self.recognise(direction);
    }

    /// Find out what the list shows about the content.
    pub(crate) fn recognise(&mut self, direction: Direction) {
        if self.kind != FlowKind::Http {
            return;
        }
        // The proxy waits meanwhile, so no more than a glance.
        let text = if self.body(direction).data.len() <= MAX_GLANCE {
            self.raw_content(direction).decode(4 * MAX_GLANCE).data
        } else {
            Vec::new()
        };
        match direction {
            Direction::ToServer => {
                let kind = header(&self.request_headers, "content-type").unwrap_or_default();
                let kind = kind.to_ascii_lowercase();
                let found = graphql::operations(&self.method, &self.url, &kind, &text);
                self.operation = graphql::label(&found);
            }
            Direction::ToClient => {
                self.problem = problem(
                    &self.response_headers,
                    &self.response_trailers,
                    &text,
                    self.operation.is_some(),
                )
                .map(|problem| problem.chars().take(MAX_PROBLEM).collect());
            }
        }
    }
}

/// Bodies above this size are not looked at while recording.
const MAX_GLANCE: usize = 256 * 1024;
const MAX_PROBLEM: usize = 500;

pub(crate) fn message_cost(message: &Message) -> usize {
    size_of::<Message>() + message.size()
}

pub fn header<'a>(headers: &'a [Header], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .and_then(|h| std::str::from_utf8(&h.value).ok())
}

/// The host of an absolute URL or a `host:port` pair, without the port.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    match authority.rsplit_once(':') {
        // The colons inside an IPv6 address are not followed by a port.
        Some((host, port)) if !port.contains(']') => host,
        _ => authority,
    }
}

/// What the traffic list shows of a flow.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: u64,
    pub kind: FlowKind,
    pub method: String,
    pub url: String,
    pub host: String,
    pub app: Option<String>,
    pub status: Option<u16>,
    pub mime: Option<String>,
    pub request_size: u64,
    pub response_size: u64,
    pub messages: u64,
    /// Milliseconds since 1970.
    pub started: u64,
    /// Milliseconds, once finished.
    pub duration: Option<f64>,
    pub error: Option<String>,
    /// What a GraphQL request asks for.
    pub operation: Option<String>,
    /// A failure reported inside a successful response.
    pub problem: Option<String>,
    pub source: Option<Arc<str>>,
    /// Rules did something here.
    pub by_rules: bool,
    /// Waits at a breakpoint.
    pub paused: bool,
}

#[cfg(test)]
mod tests {
    use peekwire_engine::ServerConnection;

    use super::*;

    #[test]
    fn opening_counts_as_waiting_only_if_it_was_waited_for() {
        let ms = Duration::from_millis;
        let mut flow = Flow::new(FlowId(1), FlowKind::Http, "GET", "http://a/".into());
        flow.timing.request_sent = Some(ms(1));
        flow.timing.response_started = Some(ms(100));
        flow.timing.finished = Some(ms(130));
        for (opened, connect, wait) in [
            (Opened::Before, Some(ms(20)), ms(99)),
            (Opened::During, Some(ms(20)), ms(70)),
            (Opened::Earlier, None, ms(99)),
        ] {
            flow.server = Some(ServerUse {
                connection: Arc::new(ServerConnection {
                    address: None,
                    dns: Some(ms(10)),
                    connect: ms(20),
                    tls: None,
                    proxy: None,
                }),
                opened,
            });
            let phases = flow.phases();
            assert_eq!((phases.connect, phases.wait), (connect, Some(wait)));
            assert_eq!(phases.receive, Some(ms(30)));
        }
    }

    #[test]
    fn hosts() {
        for (url, host) in [
            ("https://example.com/a:b?c@d", "example.com"),
            ("http://example.com:8080", "example.com"),
            ("http://user:pass@example.com:80/", "example.com"),
            ("https://[::1]:8443/x", "[::1]"),
            ("https://[::1]/x", "[::1]"),
            ("https://example.com?x=1", "example.com"),
            ("example.com:443", "example.com"),
        ] {
            assert_eq!(host_of(url), host, "{url}");
        }
    }
}
