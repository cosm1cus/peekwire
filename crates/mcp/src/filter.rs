use peekwire_engine::Direction;
use peekwire_store::{Flow, FlowKind, secret};
use rmcp::schemars;
use serde::{Deserialize, Serialize};

use crate::{
    seen::Seen,
    view::{Shown, text as shown},
};

/// Bodies are searched up to this size.
const MAX_SEARCHED: usize = 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Filter {
    /// Part of the host name, such as "api.example.com".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Part of the URL, such as "/v1/orders".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// HTTP method, such as "POST".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// A status code ("404"), a class ("5xx"), or "failed" for every request that
    /// ended with status 400 or higher, without any response, or with an answer that
    /// reports a failure, as GraphQL and gRPC do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Part of the kind and name of a GraphQL operation, such as "mutation AddItem".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// Part of the name of the application that sent the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Text to look for in headers, bodies and WebSocket messages. Hidden values are
    /// not searched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Contains `part`, ignoring case. An empty part is in everything.
fn has(whole: &str, part: &Option<String>) -> bool {
    part.as_ref()
        .is_none_or(|part| whole.to_lowercase().contains(&part.to_lowercase()))
}

pub(crate) fn failed(flow: &Flow) -> bool {
    match flow.kind {
        FlowKind::ConnectFailed | FlowKind::ClientTlsFailed | FlowKind::ServerTlsFailed => true,
        FlowKind::Tunnel | FlowKind::Unused => false,
        FlowKind::Http | FlowKind::WebSocket => {
            flow.error.is_some()
                || flow.problem.is_some()
                || flow.status.is_some_and(|status| status >= 400)
        }
    }
}

impl Filter {
    /// Returns an explanation if the filter makes no sense.
    pub(crate) fn check(&self) -> Result<(), String> {
        let Some(status) = &self.status else {
            return Ok(());
        };
        let class = status
            .strip_suffix("xx")
            .is_some_and(|class| matches!(class, "1" | "2" | "3" | "4" | "5"));
        if status == "failed" || class || status.parse::<u16>().is_ok() {
            Ok(())
        } else {
            Err(format!(
                "status {status:?} is not understood: use a code like \"404\", a class like \"5xx\", or \"failed\""
            ))
        }
    }

    /// Everything but the text, which takes long to look for.
    pub(crate) fn matches_quickly(&self, flow: &Flow) -> bool {
        let status = match self.status.as_deref() {
            None => true,
            Some("failed") => failed(flow),
            Some(status) => flow.status.is_some_and(|actual| {
                let actual = actual.to_string();
                match status.strip_suffix("xx") {
                    Some(class) => actual.starts_with(class),
                    None => actual == status,
                }
            }),
        };
        let method = self
            .method
            .as_ref()
            .is_none_or(|method| flow.method.eq_ignore_ascii_case(method));
        let app = flow.app.as_ref().map_or("", |app| app.name.as_str());
        status
            && method
            && has(&flow.host, &self.host)
            // Hidden first, or guesses could be checked against it.
            && has(&secret::hide_url(&flow.url), &self.url)
            && has(app, &self.app)
            && has(flow.operation.as_deref().unwrap_or_default(), &self.operation)
    }
}

/// Whether the text appears in a flow.
pub(crate) fn contains_text(hidden: &Seen, text: &str) -> bool {
    let text = Some(text.to_owned());
    let others = [&hidden.error, &hidden.problem, &hidden.operation];
    if has(&hidden.url, &text) || others.into_iter().flatten().any(|e| has(e, &text)) {
        return true;
    }
    for direction in [Direction::ToServer, Direction::ToClient] {
        let headers = hidden.headers(direction).iter();
        for header in headers.chain(hidden.trailers(direction)) {
            let line = format!(
                "{}: {}",
                header.name,
                String::from_utf8_lossy(&header.value)
            );
            if has(&line, &text) {
                return true;
            }
        }
        if let Some(messages) = hidden.messages(direction) {
            if has(&messages.text(), &text) {
                return true;
            }
            continue;
        }
        // What is shown as binary is not searched either.
        if let Shown::Text(content) = shown(hidden, direction, MAX_SEARCHED)
            && has(&content, &text)
        {
            return true;
        }
    }
    hidden
        .messages
        .iter()
        .any(|message| match &message.payload {
            peekwire_engine::Payload::Text(content) => has(content, &text),
            peekwire_engine::Payload::Binary(_) => false,
        })
}
