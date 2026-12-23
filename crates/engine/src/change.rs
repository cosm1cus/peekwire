use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use peekwire_core::{
    Action, Answer, Header, LocalBody, Request as RequestParts, Response as ResponseParts, Side,
    Url, check_header, find, remove, set,
};
use rama::http::{
    Body, HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Version,
};
use rama::net::uri::Uri;
use tokio::task::spawn_blocking;

use crate::{
    event::{Event, FlowId, Recorder},
    held::Held,
    pace::Pace,
    rules::{Decision, Paused, Plan, Ready, Rules},
};

/// Describe how a body is sent. Rules cannot change them, because they must
/// fit the body.
const FRAMING: [&str; 2] = ["content-length", "transfer-encoding"];

/// Applies the rules to one exchange.
pub(crate) struct Exchange {
    pub(crate) id: FlowId,
    pub(crate) plan: Plan,
    pub(crate) rules: Arc<Rules>,
    pub(crate) recorder: Arc<dyn Recorder>,
    /// As it is sent to the server.
    pub(crate) request: RequestParts,
    pub(crate) version: Version,
}

/// What to do with a request.
pub(crate) enum Next {
    Send(Request),
    /// Answer without the server. The body of the request is still unread.
    Answer(Response, Body),
    /// An answer that no other rule may change.
    Refuse(Response, Body),
    Stop,
}

/// Whether a request can be sent in place of `asked`. The error is meant for
/// the user.
pub(crate) fn check_request(request: &RequestParts, asked: &RequestParts) -> Result<(), String> {
    Url::parse(&request.url).ok_or("the address must look like https://example.com/path")?;
    // Over HTTP/2, applications open WebSockets with it.
    let is_new_connect = request.method == "CONNECT" && asked.method != "CONNECT";
    if Method::from_bytes(request.method.as_bytes()).is_err() || is_new_connect {
        return Err("this method cannot be sent".to_owned());
    }
    check_headers(&request.headers)
}

pub(crate) fn check_response(response: &ResponseParts) -> Result<(), String> {
    if !(200..=599).contains(&response.status) {
        return Err("the status must be a number from 200 to 599".to_owned());
    }
    check_headers(&response.headers)
}

fn check_headers(headers: &[Header]) -> Result<(), String> {
    headers.iter().try_for_each(|header| {
        check_header(&header.name, "")?;
        HeaderValue::from_bytes(&header.value)
            .map(drop)
            .map_err(|_| format!("the value of {} is not valid", header.name))
    })
}

/// Whether a body may go on for as long as the application likes. Waiting for
/// its end could block both sides.
fn is_stream(headers: &[Header]) -> bool {
    find(headers, "content-type").is_some_and(|header| {
        let kind = header.value.to_ascii_lowercase();
        let kinds: [&[u8]; 10] = [
            b"text/event-stream",
            b"application/grpc",
            b"application/connect+",
            b"application/x-ndjson",
            b"application/ndjson",
            b"application/jsonl",
            b"application/x-jsonlines",
            b"application/json-seq",
            b"application/stream+json",
            b"multipart/x-mixed-replace",
        ];
        let watch = b"stream=watch";
        kinds.iter().any(|stream| kind.starts_with(stream))
            || kind.windows(watch.len()).any(|part| part == watch)
    })
}

impl Exchange {
    /// How long to wait, and how fast each body may go.
    pub(crate) fn speed(&self) -> (Duration, Pace, Pace) {
        let Some(rule) = &self.plan.throttle else {
            return (Duration::ZERO, Pace::new(0), Pace::new(0));
        };
        self.applied(rule);
        let delay = match rule.action() {
            Action::Throttle { delay_ms, .. } => Duration::from_millis((*delay_ms).into()),
            _ => Duration::ZERO,
        };
        (delay, rule.upload.clone(), rule.download.clone())
    }

    fn applied(&self, rule: &Ready) {
        self.recorder.record(Event::RuleApplied {
            id: self.id,
            rule: rule.compiled.label(),
        });
    }

    fn note(&self, rule: &Ready, text: &str) {
        self.recorder.record(Event::Note {
            id: self.id,
            text: format!("{}: {text}", rule.compiled.label()),
        });
    }

    pub(crate) async fn on_request(&mut self, req: Request) -> Next {
        let asked = self.request.clone();
        if let Some(rule) = &self.plan.dns {
            self.applied(rule);
        }
        if let Some(rule) = self.plan.blocked.take() {
            let text = format!("PeekWire blocked this request.\n{rule}\n");
            self.recorder
                .record(Event::RuleApplied { id: self.id, rule });
            return Next::Refuse(self.plain(StatusCode::FORBIDDEN, text), req.into_body());
        }
        if let Some(rule) = self.plan.map.clone() {
            self.applied(&rule);
            if let Action::MapLocal(answer) = rule.action() {
                let answer = self.local(&rule, answer).await;
                return Next::Answer(answer, req.into_body());
            }
            if let Some(url) = rule.compiled.redirect(&self.request.url) {
                self.change_request(&rule, |request| request.url = url);
            }
        }
        if let Some(rule) = self.plan.no_cache.clone() {
            self.applied(&rule);
            self.request.without_cache();
        }

        let (mut parts, body) = req.into_parts();
        let held = if self.plan.needs_body(Side::Request) && !is_stream(&self.request.headers) {
            self.hold(body, &self.request.headers).await
        } else {
            Held::untouched(body)
        };
        self.request.body.clone_from(&held.text);
        for rule in self.plan.rewrites.clone() {
            if self.change_request(&rule, |request| rule.compiled.edit_request(request)) {
                self.applied(&rule);
            }
        }
        for rule in self.plan.scripts.clone() {
            let Some(script) = rule.script.clone().filter(|s| s.handles(Side::Request)) else {
                continue;
            };
            let mut request = self.request.clone();
            let ran = spawn_blocking(move || (script.on_request(&mut request), request)).await;
            let Ok((outcome, request)) = ran else {
                continue;
            };
            self.report(&rule, &outcome);
            if let Some(answer) = outcome.answer {
                self.applied(&rule);
                return Next::Answer(self.answer(answer), held.original);
            }
            if self.change_request(&rule, |old| *old = request) {
                self.applied(&rule);
            }
        }
        if let Some(rule) = self.plan.breakpoint(Side::Request).cloned() {
            self.applied(&rule);
            // Shown in the list while it waits.
            self.record_change(&asked);
            match self.pause(&rule, None, held.opaque).await {
                Decision::Continue => {}
                Decision::Request(request) => {
                    self.change_request(&rule, |old| *old = request);
                }
                Decision::Response(answer) => {
                    return Next::Answer(self.answer(answer), held.original);
                }
                Decision::Stop => return Next::Stop,
            }
        }

        let replaced = self.request.body != held.text;
        let body = match self.request.body.clone().filter(|_| replaced) {
            Some(text) => {
                replace_framing(&mut self.request.headers, text.len());
                Body::from(text)
            }
            None => {
                keep_framing(&mut self.request.headers, &asked.headers);
                held.original
            }
        };
        if self.request.method != asked.method {
            // Was checked when it changed.
            parts.method = Method::from_bytes(self.request.method.as_bytes()).unwrap_or_default();
        }
        if self.request.url != asked.url
            && let Ok(uri) = self.request.url.parse::<Uri>()
        {
            parts.uri = uri;
        }
        if self.request.headers != asked.headers {
            parts.headers = header_map(&self.request.headers);
        }
        self.record_change(&asked);
        Next::Send(Request::from_parts(parts, body))
    }

    fn record_change(&self, asked: &RequestParts) {
        let new = &self.request;
        if (&new.method, &new.url, &new.headers) != (&asked.method, &asked.url, &asked.headers) {
            self.recorder.record(Event::RequestChanged {
                id: self.id,
                method: new.method.clone(),
                uri: new.url.clone(),
                headers: new.headers.clone(),
            });
        }
    }

    pub(crate) async fn on_response(&mut self, res: Response) -> Option<Response> {
        let has_work = self.plan.no_cache.is_some()
            || !self.plan.rewrites.is_empty()
            || !self.plan.scripts.is_empty()
            || self.plan.breakpoint(Side::Response).is_some();
        if !has_work || res.status().is_informational() {
            return Some(res);
        }
        let (mut parts, body) = res.into_parts();
        let before = headers(&parts.headers);
        let mut response = ResponseParts {
            status: parts.status.as_u16(),
            headers: before.clone(),
            body: None,
        };
        let held = if self.plan.needs_body(Side::Response) && !is_stream(&before) {
            self.hold(body, &before).await
        } else {
            Held::untouched(body)
        };
        response.body.clone_from(&held.text);

        if self.plan.no_cache.is_some() {
            response.without_cache();
        }
        for rule in self.plan.rewrites.clone() {
            let old = response.clone();
            rule.compiled.edit_response(&mut response);
            if response != old {
                self.applied(&rule);
            }
        }
        for rule in self.plan.scripts.clone() {
            let Some(script) = rule.script.clone().filter(|s| s.handles(Side::Response)) else {
                continue;
            };
            let (request, mut new) = (self.request.clone(), response.clone());
            let ran = spawn_blocking(move || (script.on_response(&request, &mut new), new)).await;
            let Ok((outcome, new)) = ran else {
                continue;
            };
            self.report(&rule, &outcome);
            if new != response {
                self.applied(&rule);
                response = new;
            }
        }
        if let Some(rule) = self.plan.breakpoint(Side::Response).cloned() {
            self.applied(&rule);
            match self.pause(&rule, Some(response.clone()), held.opaque).await {
                Decision::Response(new) => response = new,
                Decision::Continue | Decision::Request(_) => {}
                Decision::Stop => return None,
            }
        }

        let has_body = self.request.method != "HEAD" && !matches!(response.status, 204 | 304);
        let replaced = response.body != held.text && has_body;
        let body = match response.body.filter(|_| replaced) {
            Some(text) => {
                replace_framing(&mut response.headers, text.len());
                Body::from(text)
            }
            None => {
                keep_framing(&mut response.headers, &before);
                held.original
            }
        };
        if let Ok(status) = StatusCode::from_u16(response.status) {
            parts.status = status;
        }
        if response.headers != before {
            parts.headers = header_map(&response.headers);
        }
        Some(Response::from_parts(parts, body))
    }

    /// Change the request, unless the result could not be sent. Returns whether
    /// anything is different.
    fn change_request(&mut self, rule: &Ready, change: impl FnOnce(&mut RequestParts)) -> bool {
        let before = self.request.clone();
        change(&mut self.request);
        if self.request == before {
            return false;
        }
        if let Err(error) = check_request(&self.request, &before) {
            self.note(rule, &format!("not applied, because {error}"));
            self.request = before;
            return false;
        }
        let (Some(old), Some(new)) = (Url::parse(&before.url), Url::parse(&self.request.url))
        else {
            return true;
        };
        if old.same_origin(&new) {
            return true;
        }
        // The user allowed the address of a Map Remote rule, and decides at a
        // breakpoint. AI clients cannot choose another server there.
        let is_allowed = matches!(
            rule.action(),
            Action::MapRemote { .. } | Action::Breakpoint { .. }
        );
        if rule.compiled.rule.by_ai && !is_allowed {
            self.note(rule, "made by AI, so it may not send requests elsewhere");
            self.request = before;
            return false;
        }
        // The new server expects its own name, unless the rule gave another.
        let host = |request: &RequestParts| find(&request.headers, "host").cloned();
        if host(&before).is_some() && host(&before) == host(&self.request) {
            set(&mut self.request.headers, "Host", new.authority);
        }
        true
    }

    async fn hold(&self, body: Body, headers: &[Header]) -> Held {
        let held = Held::read(body, headers).await;
        if let Some(reason) = held.gave_up {
            self.recorder.record(Event::Note {
                id: self.id,
                text: format!("The body {reason} for rules, so they left it as it is."),
            });
        }
        held
    }

    async fn pause(
        &self,
        rule: &Ready,
        response: Option<ResponseParts>,
        opaque_body: bool,
    ) -> Decision {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let paused = Paused {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            flow: self.id,
            rule: rule.compiled.label(),
            since: SystemTime::now(),
            request: self.request.clone(),
            response,
            opaque_body,
        };
        self.rules.pause(paused, &self.recorder).await
    }

    fn report(&self, rule: &Ready, outcome: &peekwire_script::Outcome) {
        for text in outcome.log.iter().chain(&outcome.error) {
            self.note(rule, text);
        }
    }

    fn plain(&self, status: StatusCode, text: String) -> Response {
        self.answer(ResponseParts {
            status: status.as_u16(),
            headers: vec![Header::new("Content-Type", "text/plain; charset=utf-8")],
            body: Some(text),
        })
    }

    fn answer(&self, mut answer: ResponseParts) -> Response {
        let body = answer.body.unwrap_or_default();
        replace_framing(&mut answer.headers, body.len());
        self.build(answer.status, &answer.headers, body.into())
    }

    fn build(&self, status: u16, headers: &[Header], body: Body) -> Response {
        let mut response = Response::new(body);
        *response.version_mut() = self.version;
        *response.headers_mut() = header_map(headers);
        *response.status_mut() = StatusCode::from_u16(status).unwrap_or_default();
        response
    }

    async fn local(&self, rule: &Ready, answer: &Answer) -> Response {
        let mut headers: Vec<_> = answer
            .headers
            .iter()
            .map(|(name, value)| Header::new(name, value.as_str()))
            .collect();
        let content = match &answer.body {
            LocalBody::Text(text) => text.clone().into_bytes(),
            LocalBody::File(path) => match self.read(rule, path).await {
                Ok((path, content)) => {
                    if find(&headers, "content-type").is_none() {
                        headers.push(Header::new("Content-Type", content_type(&path)));
                    }
                    content
                }
                Err(error) => {
                    self.note(rule, &error);
                    return self.plain(StatusCode::NOT_FOUND, format!("PeekWire: {error}\n"));
                }
            },
        };
        let encoding = find(&headers, "content-encoding").cloned();
        replace_framing(&mut headers, content.len());
        // A file is sent as it is, so the user may know that it is compressed.
        if matches!(answer.body, LocalBody::File(_)) {
            headers.extend(encoding);
        }
        self.build(answer.status, &headers, content.into())
    }

    async fn read(&self, rule: &Ready, path: &Path) -> Result<(PathBuf, Vec<u8>), String> {
        let inside = rule.compiled.file_in(path, &self.request.url);
        let path = path.to_owned();
        let read = move || {
            let path = if path.is_dir() {
                inside.ok_or("this address leads out of the folder")?
            } else {
                path
            };
            let content = std::fs::read(&path);
            let content = content.map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            Ok((path, content))
        };
        spawn_blocking(read).await.map_err(|e| e.to_string())?
    }
}

/// Make the headers fit a body that was written anew.
fn replace_framing(headers: &mut Vec<Header>, length: usize) {
    remove(headers, "transfer-encoding");
    remove(headers, "content-encoding");
    set(headers, "Content-Length", &length.to_string());
}

/// The body is the same, so what describes it must be, too.
fn keep_framing(headers: &mut Vec<Header>, before: &[Header]) {
    let framing = |headers: &[Header]| -> Vec<Header> {
        let is_framing = |h: &&Header| FRAMING.iter().any(|f| h.name.eq_ignore_ascii_case(f));
        headers.iter().filter(is_framing).cloned().collect()
    };
    let old = framing(before);
    if framing(headers) != old {
        FRAMING.iter().for_each(|name| remove(headers, name));
        headers.extend(old);
    }
}

pub(crate) fn headers(map: &HeaderMap) -> Vec<Header> {
    // `iter` would group repeated names together.
    map.ordered_iter()
        .map(|(name, value)| Header {
            name: name.as_original_str().into_owned(),
            value: bytes::Bytes::copy_from_slice(value.as_bytes()),
        })
        .collect()
}

fn header_map(headers: &[Header]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for header in headers {
        // Both were checked when they changed.
        if let Ok(name) = HeaderName::from_bytes(header.name.as_bytes())
            && let Ok(value) = HeaderValue::from_bytes(&header.value)
        {
            map.append(name, value);
        }
    }
    map
}

fn content_type(path: &Path) -> &'static str {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" | "md" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}
