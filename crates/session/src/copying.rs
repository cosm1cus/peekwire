//! Requests as text for the clipboard.

use std::fmt::Write;

use peekwire_engine::{Direction, Header};
use peekwire_store::{ContentNote, Flow, FlowKind, Shell, Store, curl, secret, write_har};
use serde::{Deserialize, Serialize};

/// More would only make the program slow into which it is pasted.
const MAX_TEXT: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CopyFormat {
    Url,
    Curl,
    CurlPowerShell,
    RequestHeaders,
    ResponseHeaders,
    RequestBody,
    ResponseBody,
    Har,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Copied {
    #[serde(skip)]
    pub text: String,
    pub copied: usize,
    /// They have no place in this format.
    pub skipped: usize,
    /// There are tokens, cookies or passwords in these requests, whether or not
    /// they were hidden.
    pub has_secrets: bool,
}

/// Write these requests as text, in the order of `ids`.
pub fn copy(
    store: &Store,
    ids: &[u64],
    format: CopyFormat,
    hide_secrets: bool,
) -> Result<Copied, String> {
    let mut parts = vec![];
    let mut has_secrets = false;
    let mut length = 0;
    let mut problem = None;
    for id in ids {
        let Some(mut flow) = store.read(*id, Flow::clone) else {
            problem = Some("this request is no longer kept".to_owned());
            continue;
        };
        let open = match one(&flow, format, ids.len() > 1) {
            Ok(open) => open,
            Err(reason) => {
                problem = Some(reason);
                continue;
            }
        };
        if length + open.len() > MAX_TEXT {
            return Err("Too much to copy. Save it to a file instead.".to_owned());
        }
        let open_length = open.len();
        secret::hide(&mut flow);
        // Fails if nobody can tell what is in the body, such as after an unknown encoding.
        let hidden = one(&flow, format, ids.len() > 1);
        let differs = hidden.as_ref() != Ok(&open);
        parts.push(match hidden {
            _ if !hide_secrets => open,
            Ok(hidden) => hidden,
            Err(_) => {
                problem = Some("the body of this request cannot be checked for secrets".to_owned());
                continue;
            }
        });
        has_secrets |= differs;
        length += open_length;
    }
    if let (true, Some(problem)) = (parts.is_empty(), problem) {
        return Err(problem);
    }
    let copied = parts.len();
    let text = match format {
        CopyFormat::Url => parts.join("\n"),
        CopyFormat::Har => har(&parts),
        _ => parts.join("\n\n"),
    };
    Ok(Copied {
        text,
        copied,
        skipped: ids.len() - copied,
        has_secrets,
    })
}

fn one(flow: &Flow, format: CopyFormat, titled: bool) -> Result<String, String> {
    let lines = |headers: &[Header]| {
        let mut text = String::new();
        if titled {
            let _ = writeln!(text, "{} {}", flow.method, flow.url);
        }
        for header in headers {
            let value = String::from_utf8_lossy(&header.value);
            let _ = writeln!(text, "{}: {value}", header.name);
        }
        text.trim_end().to_owned()
    };
    match format {
        CopyFormat::Url => Ok(flow.url.clone()),
        CopyFormat::Curl => curl(flow, Shell::Posix),
        CopyFormat::CurlPowerShell => curl(flow, Shell::PowerShell),
        CopyFormat::RequestHeaders if flow.request_headers.is_empty() => {
            Err("this request has no headers".to_owned())
        }
        CopyFormat::RequestHeaders => Ok(lines(&flow.request_headers)),
        CopyFormat::ResponseHeaders if flow.response_headers.is_empty() => {
            Err("there is no response".to_owned())
        }
        CopyFormat::ResponseHeaders => Ok(lines(&flow.response_headers)),
        CopyFormat::RequestBody => body(flow, Direction::ToServer),
        CopyFormat::ResponseBody => body(flow, Direction::ToClient),
        CopyFormat::Har if !matches!(flow.kind, FlowKind::Http | FlowKind::WebSocket) => {
            Err("HAR holds only HTTP and WebSocket requests".to_owned())
        }
        CopyFormat::Har => {
            let mut text = vec![];
            write_har(&mut text, env!("CARGO_PKG_VERSION"), [flow.clone()])
                .map_err(|error| error.to_string())?;
            String::from_utf8(text).map_err(|error| error.to_string())
        }
    }
}

/// Each part is a whole HAR with one entry on a line of its own.
fn har(parts: &[String]) -> String {
    let start = parts.first().and_then(|part| part.lines().next());
    let entries: Vec<_> = parts
        .iter()
        .filter_map(|part| part.lines().nth(1))
        .collect();
    format!(
        "{}\n{}\n]}}}}\n",
        start.unwrap_or_default(),
        entries.join(",\n")
    )
}

fn body(flow: &Flow, direction: Direction) -> Result<String, String> {
    let content = flow.raw_content(direction).decode(MAX_TEXT + 1);
    if content.data.is_empty() {
        return Err("there is no body".to_owned());
    }
    match String::from_utf8(content.data) {
        Ok(text) if content.note != ContentNote::Encoded && !text.contains('\0') => Ok(text),
        _ => Err("this body is not text".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use peekwire_engine::{Event, FlowId, Recorder};

    use super::*;

    fn store() -> Store {
        let store = Store::default();
        for (id, value) in [(1, "Bearer s3cr3t"), (2, "")] {
            let header = |name: &str, value: &str| Header {
                name: name.into(),
                value: value.as_bytes().to_vec().into(),
            };
            let mut headers = vec![header("Accept", "text/html")];
            if !value.is_empty() {
                headers.push(header("Authorization", value));
            }
            store.record(Event::Request {
                id: FlowId(id),
                client: None,
                method: "GET".into(),
                uri: format!("https://a.b/{id}"),
                version: "HTTP/2.0".into(),
                headers,
            });
        }
        store
    }

    #[test]
    fn many_are_copied_in_the_order_they_are_asked_for() {
        let store = store();
        let copied = copy(&store, &[2, 1, 9], CopyFormat::Url, false).unwrap();
        assert_eq!(copied.text, "https://a.b/2\nhttps://a.b/1");
        assert_eq!(
            (copied.copied, copied.skipped, copied.has_secrets),
            (2, 1, false)
        );

        let copied = copy(&store, &[1, 2], CopyFormat::Curl, false).unwrap();
        assert!(copied.text.contains("s3cr3t") && copied.text.contains("\n\ncurl "));
        assert!(copied.has_secrets);
    }

    #[test]
    fn secrets_can_be_left_out() {
        let store = store();
        let copied = copy(&store, &[1], CopyFormat::RequestHeaders, false).unwrap();
        assert_eq!(
            copied.text,
            "Accept: text/html\nAuthorization: Bearer s3cr3t"
        );
        let copied = copy(&store, &[1, 2], CopyFormat::RequestHeaders, true).unwrap();
        assert!(
            copied
                .text
                .starts_with("GET https://a.b/1\nAccept: text/html\n")
        );
        assert!(copied.has_secrets && !copied.text.contains("s3cr3t"));
    }

    #[test]
    fn a_body_in_an_unknown_encoding_does_not_stop_the_others() {
        let store = store();
        let header = |name: &str, value: &str| Header {
            name: name.into(),
            value: value.as_bytes().to_vec().into(),
        };
        store.record(Event::Request {
            id: FlowId(3),
            client: None,
            method: "POST".into(),
            uri: "https://a.b/3".into(),
            version: "HTTP/2.0".into(),
            headers: vec![header("Content-Encoding", "utf-8")],
        });
        store.record(Event::BodyChunk {
            id: FlowId(3),
            direction: Direction::ToServer,
            data: "{\"a\":1}".into(),
        });
        let open = copy(&store, &[1, 3, 2], CopyFormat::Curl, false).unwrap();
        assert_eq!((open.copied, open.skipped), (3, 0));
        assert!(open.text.contains("{\"a\":1}"));
        // Nobody can tell what is in there.
        let hidden = copy(&store, &[1, 3, 2], CopyFormat::Curl, true).unwrap();
        assert_eq!((hidden.copied, hidden.skipped), (2, 1));
        let alone = copy(&store, &[3], CopyFormat::Curl, true).unwrap_err();
        assert!(alone.contains("checked for secrets"), "{alone}");
    }

    #[test]
    fn several_requests_make_one_har() {
        let copied = copy(&store(), &[1, 2], CopyFormat::Har, true).unwrap();
        let har: serde_json::Value = serde_json::from_str(&copied.text).unwrap();
        assert_eq!(har["log"]["entries"].as_array().unwrap().len(), 2);
        assert!(!copied.text.contains("s3cr3t"));
    }

    #[test]
    fn what_is_not_there_is_an_error() {
        let store = store();
        for format in [CopyFormat::ResponseHeaders, CopyFormat::ResponseBody] {
            assert!(copy(&store, &[1], format, false).is_err());
        }
        assert!(copy(&store, &[9], CopyFormat::Url, false).is_err());
    }
}
