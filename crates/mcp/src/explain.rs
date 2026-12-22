//! Reasons for failures that follow from the traffic itself.

use std::collections::BTreeSet;

use peekwire_engine::{ClientCertificate, Direction, Header};
use peekwire_store::{BodyState, Flow, FlowKind, header};
use serde_json::{Value, json};

use crate::{
    filter::failed,
    seen::Seen,
    view::{MAX_CONTENT, Shown, cut, detail, text, tunnel_reason},
};

/// Slower answers are worth a remark.
const SLOW_MS: f64 = 10_000.0;
/// Differ between any two requests.
const NOISE: [&str; 10] = [
    "connection",
    "content-length",
    "date",
    "host",
    "if-modified-since",
    "if-none-match",
    "priority",
    "referer",
    "traceparent",
    "x-request-id",
];

/// `success` is an earlier request to the same place that worked.
pub(crate) fn explain(flow: &Seen, success: Option<&Seen>) -> Value {
    let mut findings = findings(flow);
    if let Some(success) = success {
        findings.extend(differences(flow, success));
    }
    let mut out = json!({
        "failed": failed(flow),
        "findings": findings,
        "request": detail(flow),
    });
    if let Some(success) = success {
        out["last_success_id"] = success.id.0.into();
    }
    out
}

fn findings(flow: &Flow) -> Vec<String> {
    let mut found = Vec::new();
    let error = flow.error.as_deref().unwrap_or("unknown error");
    let request = |name| header(&flow.request_headers, name);
    let response = |name| header(&flow.response_headers, name);
    match flow.kind {
        FlowKind::ConnectFailed => found.push(connect_failure(error)),
        FlowKind::ServerTlsFailed => found.push(format!(
            "PeekWire refused the certificate or TLS setup of the server ({error}). The application never got an answer. If the server is under development and uses its own certificate, that certificate has to be trusted by the operating system."
        )),
        FlowKind::ClientTlsFailed => found.push(format!(
            "The application did not accept the PeekWire certificate ({error}), so the request was never sent. Either the application uses its own list of trusted certificates (Node.js: NODE_EXTRA_CA_CERTS, Python requests: REQUESTS_CA_BUNDLE, Java: its own key store), or it accepts only one fixed certificate. In the second case the host has to be passed on without decrypting, which PeekWire does by itself after several refusals."
        )),
        FlowKind::Tunnel => {
            let reason = flow.tunnel.map_or("the reason is unknown", tunnel_reason);
            found.push(format!("The content is not known: {reason}."));
        }
        FlowKind::Unused => found.push(
            "The connection was closed before any request was sent. Browsers do this with spare connections. It also happens when an application does not accept the PeekWire certificate.".to_owned(),
        ),
        FlowKind::Http | FlowKind::WebSocket => {}
    }
    if flow.kind == FlowKind::Http && flow.status.is_none() {
        found.push(match &flow.error {
            Some(error) => format!("The server gave no response: {error}."),
            None => "The server has not answered yet.".to_owned(),
        });
    }
    if let Some(status) = flow.status {
        found.extend(status_finding(status, &request, &response));
    }
    if let Some(problem) = &flow.problem {
        found.push(format!(
            "The answer itself reports a failure, whatever its status says: {problem}."
        ));
    }
    let tls = flow.server.as_ref().and_then(|s| s.connection.tls.as_ref());
    if tls.is_some_and(|tls| tls.client_certificate == ClientCertificate::Missing) {
        found.push("The server asked for a client certificate, and PeekWire has none for this host. The certificate of the application cannot pass through PeekWire, so the user has to add it under Settings.".to_owned());
    }
    if let Some(proxy) = flow
        .server
        .as_ref()
        .and_then(|s| s.connection.proxy.as_ref())
        && failed(flow)
    {
        found.push(format!(
            "The connection went through another proxy, {proxy}."
        ));
    }
    if is_preflight(flow) && response("access-control-allow-origin").is_none() {
        found.push("This is a CORS preflight request, and the response has no Access-Control-Allow-Origin header. A browser will not send the actual request.".to_owned());
    } else if let Some(origin) = request("origin")
        && flow.status.is_some()
        && flow.kind == FlowKind::Http
        && response("access-control-allow-origin").is_none_or(|a| a != "*" && a != origin)
        && !same_origin(origin, &flow.url)
    {
        found.push(format!("The request came from a page at {origin}, and the response does not allow that origin (Access-Control-Allow-Origin: {}). A browser hides such a response from the page.", response("access-control-allow-origin").unwrap_or("missing")));
    }
    if flow.kind == FlowKind::Http && flow.response_body.state == BodyState::Broken {
        found.push("The response broke off before its end.".to_owned());
    }
    if flow.status.is_some_and(|status| status >= 400)
        && let Shown::Text(text) = text(flow, Direction::ToClient, MAX_CONTENT)
        && let Some(message) = error_message(&text)
    {
        found.push(format!("The server says: {}", cut(&message, 500)));
    }
    let wait = flow.phases().wait.map(|wait| wait.as_secs_f64() * 1000.0);
    if let Some(wait) = wait.filter(|wait| *wait > SLOW_MS) {
        found.push(format!(
            "The server took {:.0} seconds to begin its answer.",
            wait / 1000.0
        ));
    }
    if found.is_empty() {
        found.push("Nothing in the traffic points to a failure.".to_owned());
    }
    found
}

fn connect_failure(error: &str) -> String {
    let lower = error.to_lowercase();
    let hint = if lower.contains("refused") {
        "Nothing listens at that address and port. Is the server running?"
    } else if lower.contains("dns") || lower.contains("resolve") || lower.contains("no such host") {
        "The host name could not be resolved. Check its spelling and the network."
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "The server did not react in time. A firewall or a wrong address are likely."
    } else {
        "The server could not be reached."
    };
    format!("{hint} ({error})")
}

fn status_finding<'a>(
    status: u16,
    request: &dyn Fn(&'static str) -> Option<&'a str>,
    response: &dyn Fn(&'static str) -> Option<&'a str>,
) -> Option<String> {
    let credentials = match (request("authorization"), request("cookie")) {
        (Some(_), _) => {
            "An Authorization header was sent, so the credentials are probably expired or wrong."
        }
        (None, Some(_)) => {
            "No Authorization header was sent, only cookies. The session may have ended."
        }
        (None, None) => "Neither an Authorization header nor cookies were sent.",
    };
    Some(match status {
        400 | 422 => "The server did not accept the content of the request. Compare the body with what it expects.".to_owned(),
        401 => {
            let wanted = response("www-authenticate").map_or(String::new(), |kind| format!(" The server asks for: {kind}."));
            format!("The request is not authenticated. {credentials}{wanted}")
        }
        403 => format!("The server understood the request but refuses it. {credentials}"),
        404 | 410 => "Nothing exists at this address. Check the path and the identifiers in it.".to_owned(),
        405 => format!("This address does not support this method. Allowed: {}.", response("allow").unwrap_or("not stated")),
        406 => format!("The server cannot answer in the requested form (Accept: {}).", request("accept").unwrap_or("missing")),
        408 | 504 => "Time ran out before the request was answered.".to_owned(),
        409 => "The request conflicts with the current state of the resource.".to_owned(),
        413 => "The body of the request is larger than the server allows.".to_owned(),
        415 => format!("The server does not accept this kind of body (Content-Type: {}).", request("content-type").unwrap_or("missing")),
        429 => format!("Too many requests. Try again after: {}.", response("retry-after").unwrap_or("not stated")),
        502 | 503 => "The server behind this address is not available.".to_owned(),
        500..=599 => "The server failed while handling the request. Its own log has the details.".to_owned(),
        400..=499 => format!("The server rejected the request with status {status}."),
        _ => return None,
    })
}

fn is_preflight(flow: &Flow) -> bool {
    flow.method == "OPTIONS"
        && header(&flow.request_headers, "access-control-request-method").is_some()
}

fn same_origin(origin: &str, url: &str) -> bool {
    url.strip_prefix(origin)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// The message in a JSON error, in the places where it usually is.
fn error_message(text: &str) -> Option<String> {
    let json: Value = serde_json::from_str(text).ok()?;
    let names = [
        "message",
        "error_description",
        "detail",
        "title",
        "error",
        "errors",
    ];
    let find = |json: &Value| {
        names
            .iter()
            .filter_map(|name| json.get(name))
            .find_map(|value| value.as_str().map(str::to_owned))
    };
    find(&json)
        .or_else(|| json.get("error").and_then(find))
        .or_else(|| json.get("errors").map(ToString::to_string))
}

/// How a failed request differs from one that worked.
fn differences(flow: &Flow, success: &Flow) -> Vec<String> {
    let names = |headers: &[Header]| -> BTreeSet<String> {
        headers
            .iter()
            .map(|h| h.name.to_ascii_lowercase())
            .filter(|name| !NOISE.contains(&name.as_str()))
            .collect()
    };
    let (now, before) = (
        names(&flow.request_headers),
        names(&success.request_headers),
    );
    let list = |names: Vec<&String>| {
        let names: Vec<_> = names.into_iter().map(String::as_str).collect();
        names.join(", ")
    };
    let id = success.id.0;
    let mut out = Vec::new();
    let missing = list(before.difference(&now).collect());
    if !missing.is_empty() {
        out.push(format!(
            "Request {id} to the same address worked and had headers that are missing here: {missing}."
        ));
    }
    let added = list(now.difference(&before).collect());
    if !added.is_empty() {
        out.push(format!(
            "Request {id} to the same address worked without these headers: {added}."
        ));
    }
    if let (Shown::Text(now), Shown::Text(before)) = (
        text(flow, Direction::ToServer, MAX_CONTENT),
        text(success, Direction::ToServer, MAX_CONTENT),
    ) && let (Ok(now), Ok(before)) = (
        serde_json::from_str::<Value>(&now),
        serde_json::from_str::<Value>(&before),
    ) && let (Some(now), Some(before)) = (now.as_object(), before.as_object())
    {
        let missing: Vec<_> = before.keys().filter(|k| !now.contains_key(*k)).collect();
        if !missing.is_empty() {
            out.push(format!(
                "Request {id} to the same address worked and its body had fields that are missing here: {}.",
                list(missing)
            ));
        }
    }
    out
}

/// Whether two flows ask for the same thing, whatever the parameters.
pub(crate) fn same_place(a: &Flow, b: &Flow) -> bool {
    let place = |flow: &Flow| {
        let end = flow.url.find(['?', '#']).unwrap_or(flow.url.len());
        flow.url[..end].to_owned()
    };
    a.kind == b.kind && a.method == b.method && a.operation == b.operation && place(a) == place(b)
}
