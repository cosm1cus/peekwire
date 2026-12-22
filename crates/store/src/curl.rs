//! Requests as commands for a terminal.

use peekwire_engine::Direction;

use crate::flow::{Flow, FlowKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// Bash, zsh and others.
    Posix,
    PowerShell,
}

impl Shell {
    fn quote(self, text: &str) -> String {
        match self {
            Self::Posix => format!("'{}'", text.replace('\'', r"'\''")),
            Self::PowerShell => {
                // PowerShell also accepts typographic quotes as delimiters.
                let mut out = String::from("'");
                for c in text.chars() {
                    if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') {
                        out.push(c);
                    }
                    out.push(c);
                }
                out.push('\'');
                out
            }
        }
    }

    fn quote_bytes(self, data: &[u8]) -> Option<String> {
        let text = std::str::from_utf8(data).ok().filter(|t| !t.contains('\0'));
        match (text, self) {
            (Some(text), _) => Some(self.quote(text)),
            (None, Self::Posix) if !data.contains(&0) => {
                let bytes: String = data
                    .iter()
                    .map(|byte| match byte {
                        b'\'' | b'\\' => format!("\\{}", *byte as char),
                        b' '..=b'~' => (*byte as char).to_string(),
                        _ => format!("\\{byte:03o}"),
                    })
                    .collect();
                Some(format!("$'{bytes}'"))
            }
            // No argument can hold a zero byte.
            _ => None,
        }
    }
}

/// A command that sends the request of `flow` again.
pub fn curl(flow: &Flow, shell: Shell) -> Result<String, String> {
    if flow.kind != FlowKind::Http {
        return Err("only HTTP requests can be copied as cURL".to_owned());
    }
    let body = &flow.request_body;
    if body.is_partial() {
        return Err("the body of this request was not kept in full".to_owned());
    }
    let has_body = !body.data().is_empty();
    let mut parts = vec![match shell {
        Shell::Posix => format!("curl {}", shell.quote(&flow.url)),
        // Without the extension, old versions run something else.
        Shell::PowerShell => format!("curl.exe {}", shell.quote(&flow.url)),
    }];
    let usual = if has_body { "POST" } else { "GET" };
    match flow.method.as_str() {
        "HEAD" => parts.push("--head".to_owned()),
        method if method != usual => parts.push(format!("-X {}", shell.quote(method))),
        _ => {}
    }
    if flow.request_version.starts_with("HTTP/1") {
        parts.push("--http1.1".to_owned());
    }
    // Brackets and braces in the address are not patterns.
    if flow.url.contains(['[', ']', '{', '}']) {
        parts.push("--globoff".to_owned());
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
            "accept-encoding" => parts.push("--compressed".to_owned()),
            _ => {
                has_type |= name == "content-type";
                // curl takes `name:` as a wish to leave the header out.
                let line = if value.is_empty() {
                    format!("{};", header.name)
                } else {
                    format!("{}: {value}", header.name)
                };
                parts.push(format!("-H {}", shell.quote(&line)));
            }
        }
    }
    if has_body {
        if !has_type {
            parts.push(format!("-H {}", shell.quote("Content-Type:")));
        }
        let data = shell.quote_bytes(flow.body(Direction::ToServer).data());
        let data = data.ok_or("this request has a binary body, which a command cannot hold")?;
        parts.push(format!("--data-raw {data}"));
    }
    let next_line = match shell {
        Shell::Posix => " \\\n  ",
        Shell::PowerShell => " `\n  ",
    };
    Ok(parts.join(next_line))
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
        assert!(
            curl(&get, Shell::PowerShell)
                .unwrap()
                .starts_with("curl.exe 'https://a.b/?q=it''s' `\n")
        );
        let put = flow("PUT", "https://a.b/", &[("Content-Length", "2")], b"\xff'");
        assert_eq!(
            curl(&put, Shell::Posix).unwrap(),
            "curl 'https://a.b/' \\\n  -X 'PUT' \\\n  -H 'Content-Type:' \\\n  --data-raw $'\\377\\''"
        );
        assert!(curl(&put, Shell::PowerShell).is_err());
    }
}
