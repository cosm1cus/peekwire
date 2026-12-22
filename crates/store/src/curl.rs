//! Requests as commands for a terminal.

use std::borrow::Cow;

use crate::flow::{Flow, FlowKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// Bash, zsh and others.
    Posix,
    PowerShell,
}

/// One option of curl, and its value if it has one.
type Part<'a> = (&'static str, Option<Cow<'a, [u8]>>);

/// A command that sends the request of `flow` again.
///
/// Traffic is written by strangers, and this is meant to be pasted into a
/// terminal, so nothing in it may end its quotes or become an option.
pub fn curl(flow: &Flow, shell: Shell) -> Result<String, String> {
    if flow.kind != FlowKind::Http {
        return Err("only HTTP requests can be copied as cURL".to_owned());
    }
    // Opened files can hold anything, such as an option.
    if !flow.url.starts_with("https://") && !flow.url.starts_with("http://") {
        return Err("this request has no web address".to_owned());
    }
    let body = &flow.request_body;
    if body.is_partial() {
        return Err("the body of this request was not kept in full".to_owned());
    }
    let parts = parts(flow);
    match shell {
        Shell::Posix => posix(&parts),
        Shell::PowerShell => power_shell(&parts),
    }
}

fn parts(flow: &Flow) -> Vec<Part<'_>> {
    let body = &flow.request_body;
    let has_body = !body.data().is_empty();
    let mut parts: Vec<Part> = vec![("url", Some(flow.url.as_bytes().into()))];
    let usual = if has_body { "POST" } else { "GET" };
    match flow.method.as_str() {
        "HEAD" => parts.push(("head", None)),
        method if method != usual => parts.push(("request", Some(method.as_bytes().into()))),
        _ => {}
    }
    if flow.request_version.starts_with("HTTP/1") {
        parts.push(("http1.1", None));
    }
    // Brackets and braces in the address are not patterns.
    if flow.url.contains(['[', ']', '{', '}']) {
        parts.push(("globoff", None));
    }
    let mut has_type = false;
    for header in &flow.request_headers {
        let name = header.name.to_ascii_lowercase();
        let value = String::from_utf8_lossy(&header.value);
        match name.as_str() {
            "content-length" | "connection" | "proxy-connection" | "transfer-encoding" => {}
            "host" if value.eq_ignore_ascii_case(authority(&flow.url)) => {}
            "content-encoding" if body.decoded => {}
            // Asks for the same, and undoes it in the output.
            "accept-encoding" => parts.push(("compressed", None)),
            // curl would read headers from a file for `@name`.
            _ if name.is_empty() || !name.chars().all(is_name) => {}
            _ => {
                has_type |= name == "content-type";
                // curl takes `name:` as a wish to leave the header out.
                let line = if value.is_empty() {
                    format!("{};", header.name)
                } else {
                    format!("{}: {value}", header.name)
                };
                parts.push(("header", Some(line.into_bytes().into())));
            }
        }
    }
    if has_body {
        if !has_type {
            parts.push(("header", Some(b"Content-Type:".into())));
        }
        parts.push(("data-raw", Some(body.data().into())));
    }
    parts
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c)
}

const BINARY: &str = "this request has a binary body, which a command cannot hold";

fn posix(parts: &[Part]) -> Result<String, String> {
    let quote = |data: &[u8]| {
        // Control characters could end the paste of a terminal and run the rest.
        let is_plain = |text: &&str| !text.contains(|c: char| c.is_control() && c != '\n');
        if let Some(text) = std::str::from_utf8(data).ok().filter(is_plain) {
            return Ok(format!("'{}'", text.replace('\'', r"'\''")));
        }
        // No argument can hold a zero byte.
        if data.contains(&0) {
            return Err(BINARY.to_owned());
        }
        let bytes = data.iter().map(|byte| match byte {
            b'\'' | b'\\' => format!("\\{}", char::from(*byte)),
            b' '..=b'~' => char::from(*byte).to_string(),
            _ => format!("\\{byte:03o}"),
        });
        Ok(format!("$'{}'", bytes.collect::<String>()))
    };
    let mut out = vec![];
    for (name, value) in parts {
        out.push(match (*name, value) {
            ("url", Some(url)) => format!("curl {}", quote(url)?),
            ("header", Some(line)) => format!("-H {}", quote(line)?),
            ("request", Some(method)) => format!("-X {}", quote(method)?),
            (name, Some(value)) => format!("--{name} {}", quote(value)?),
            (name, None) => format!("--{name}"),
        });
    }
    Ok(out.join(" \\\n  "))
}

/// Windows PowerShell breaks arguments that contain quotes, so curl reads its
/// options from its input instead, where only its own rules apply. No line can
/// end the text, because each begins with the name of an option.
fn power_shell(parts: &[Part]) -> Result<String, String> {
    // In a UTF-8 console, Windows PowerShell begins the text with a byte order
    // mark, which curl takes for a part of the first option. The encoding of the
    // console decides about it, so that is replaced for a moment.
    let mut out = String::from(
        "& { $OutputEncoding = [Text.UTF8Encoding]::new($false); $was = [Console]::InputEncoding; \
         [Console]::InputEncoding = $OutputEncoding; try { @'\n",
    );
    for (name, value) in parts {
        out.push_str(name);
        if let Some(value) = value {
            let value = std::str::from_utf8(value).map_err(|_| BINARY)?;
            out.push_str(" = \"");
            for c in value.chars() {
                match c {
                    '"' | '\\' => out.extend(['\\', c]),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_control() => return Err(BINARY.to_owned()),
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        out.push('\n');
    }
    // Without the extension, old versions run something else.
    out.push_str("'@ | curl.exe -K - } finally { [Console]::InputEncoding = $was } }");
    Ok(out)
}

fn authority(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use peekwire_engine::{FlowId, Header};

    use super::*;

    fn flow(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Flow {
        let mut flow = Flow::new(FlowId(1), FlowKind::Http, method, url.into());
        flow.request_version = "HTTP/2.0".into();
        flow.request_headers = headers
            .iter()
            .map(|(name, value)| Header {
                name: (*name).into(),
                value: value.as_bytes().to_vec().into(),
            })
            .collect();
        flow.request_body.push(body, 1000);
        flow
    }

    #[test]
    fn commands() {
        let get = flow(
            "GET",
            "https://a.b/?q=it's",
            &[
                ("Host", "a.b"),
                ("Accept-Encoding", "gzip"),
                ("X-Empty", ""),
            ],
            b"",
        );
        assert_eq!(
            curl(&get, Shell::Posix).unwrap(),
            "curl 'https://a.b/?q=it'\\''s' \\\n  --compressed \\\n  -H 'X-Empty;'"
        );
        assert_eq!(
            curl(&get, Shell::PowerShell).unwrap(),
            "& { $OutputEncoding = [Text.UTF8Encoding]::new($false); $was = [Console]::InputEncoding; \
             [Console]::InputEncoding = $OutputEncoding; try { @'\nurl = \"https://a.b/?q=it's\"\n\
             compressed\nheader = \"X-Empty;\"\n'@ | curl.exe -K - } finally { [Console]::InputEncoding = $was } }"
        );
        let put = flow("PUT", "https://a.b/", &[("Content-Length", "2")], b"\xff'");
        assert_eq!(
            curl(&put, Shell::Posix).unwrap(),
            "curl 'https://a.b/' \\\n  -X 'PUT' \\\n  -H 'Content-Type:' \\\n  --data-raw $'\\377\\''"
        );
        assert!(curl(&put, Shell::PowerShell).is_err());
        let option = flow("GET", "-Kfile", &[], b"");
        assert!(curl(&option, Shell::Posix).is_err());
        let file = flow("GET", "https://a.b/", &[("@file", "x")], b"");
        assert_eq!(curl(&file, Shell::Posix).unwrap(), "curl 'https://a.b/'");
    }
}
