//! Hides credentials in traffic that leaves this computer or is shown to an AI.
//!
//! Headers, cookies and addresses follow known rules. In bodies, values are
//! hidden by the name of their field, which cannot find everything.

use peekwire_engine::{Direction, Header, Payload};

use crate::{
    body::Body,
    flow::{ContentNote, Flow, header},
};

pub const HIDDEN: &str = "HIDDEN";

/// Parts of names, compared without case and separators.
const SECRET_PARTS: [&str; 20] = [
    "accesskey",
    "apikey",
    "assertion",
    "authkey",
    "authorization",
    "cookie",
    "credential",
    "csrf",
    "jwt",
    "passcode",
    "passphrase",
    "passwd",
    "password",
    "privatekey",
    "secret",
    "sessionid",
    "sessionkey",
    "signature",
    "token",
    "xsrf",
];
/// Whole names that are too short to look for inside others.
const SECRET_NAMES: [&str; 10] = [
    "auth", "otp", "pass", "pin", "pwd", "session", "sid", "sig", "ssid", "xauth",
];
/// Only in addresses and forms. Elsewhere, these are ordinary words.
const SECRET_PARAMETERS: [&str; 2] = ["code", "key"];

fn is_secret(name: &str) -> bool {
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    SECRET_NAMES.contains(&name.as_str()) || SECRET_PARTS.iter().any(|part| name.contains(part))
}

/// Of one decoded body. Longer ones cannot be checked in full.
const MAX_CONTENT: usize = 64 * 1024 * 1024;

/// Hide everything secret in a flow.
pub fn hide(flow: &mut Flow) {
    flow.url = hide_url(&flow.url);
    for direction in [Direction::ToServer, Direction::ToClient] {
        let kind = header(flow.headers(direction), "content-type")
            .unwrap_or_default()
            .to_owned();
        hide_body(flow, direction, &kind);
    }
    flow.request_headers = hide_headers(&flow.request_headers);
    flow.response_headers = hide_headers(&flow.response_headers);
    for message in &mut flow.messages {
        if let Payload::Text(text) = &mut message.payload {
            *text = hide_text(text, "");
        }
    }
}

fn hide_body(flow: &mut Flow, direction: Direction, kind: &str) {
    let content = flow.raw_content(direction).decode(MAX_CONTENT);
    let missing = flow.body(direction).is_partial() || content.note != ContentNote::Whole;
    let body = flow.body_mut(direction);
    let data = match content.note {
        // Nobody can tell what is in there.
        ContentNote::Encoded => Vec::new(),
        _ => match std::str::from_utf8(&content.data) {
            Ok(text) => {
                let hidden = hide_text(text, kind);
                if !missing && hidden == text {
                    return;
                }
                hidden.into_bytes()
            }
            Err(_) if missing => content.data,
            Err(_) => return,
        },
    };
    *body = Body {
        data,
        decoded: true,
        missing,
        ..std::mem::take(body)
    };
}

pub fn hide_headers(headers: &[Header]) -> Vec<Header> {
    headers
        .iter()
        .map(|header| {
            let value = String::from_utf8_lossy(&header.value);
            let hidden = hide_header(&header.name, &value);
            Header {
                name: header.name.clone(),
                value: if hidden == value {
                    header.value.clone()
                } else {
                    hidden.into()
                },
            }
        })
        .collect()
}

fn hide_header(name: &str, value: &str) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        // Which cookies are sent, and how they are set, is worth knowing.
        "cookie" => value
            .split(';')
            .map(hide_cookie)
            .collect::<Vec<_>>()
            .join(";"),
        "set-cookie" => match value.split_once(';') {
            Some((cookie, attributes)) => format!("{};{attributes}", hide_cookie(cookie)),
            None => hide_cookie(value),
        },
        // As is the kind of the credentials.
        "authorization" | "proxy-authorization" => match value.trim().split_once(' ') {
            Some((scheme, _)) => format!("{scheme} {HIDDEN}"),
            None => HIDDEN.to_owned(),
        },
        // These only name things.
        "access-control-allow-headers"
        | "access-control-expose-headers"
        | "access-control-request-headers"
        | "vary"
        | "www-authenticate" => value.to_owned(),
        _ if is_secret(name) => HIDDEN.to_owned(),
        _ => hide_tokens(&hide_url(value)),
    }
}

fn hide_cookie(cookie: &str) -> String {
    match cookie.split_once('=') {
        Some((name, _)) => format!("{name}={HIDDEN}"),
        None => HIDDEN.to_owned(),
    }
}

/// Hide the password and secret parameters of an address.
pub fn hide_url(url: &str) -> String {
    let (before, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (url, None),
    };
    let (address, query) = match before.split_once('?') {
        Some((address, query)) => (address, Some(query)),
        None => (before, None),
    };
    let mut out = match address.split_once("://") {
        Some((scheme, rest)) => {
            let end = rest.find('/').unwrap_or(rest.len());
            match rest[..end].rfind('@') {
                Some(at) => format!("{scheme}://{HIDDEN}{}", &rest[at..]),
                None => address.to_owned(),
            }
        }
        None => address.to_owned(),
    };
    if let Some(query) = query {
        out.push('?');
        out.push_str(&hide_form(query));
    }
    if let Some(fragment) = fragment {
        out.push('#');
        // Some sign-in pages return tokens here.
        out.push_str(&hide_form(fragment));
    }
    out
}

/// Hide secret values in `a=b&c=d`.
fn hide_form(form: &str) -> String {
    let hide = |pair: &str| match pair.split_once('=') {
        Some((name, value)) if !value.is_empty() => {
            let lower = name.to_ascii_lowercase();
            if is_secret(name) || SECRET_PARAMETERS.contains(&lower.as_str()) {
                format!("{name}={HIDDEN}")
            } else {
                pair.to_owned()
            }
        }
        _ => pair.to_owned(),
    };
    form.split('&').map(hide).collect::<Vec<_>>().join("&")
}

/// Hide secret values in the text of a body or message.
pub fn hide_text(text: &str, content_type: &str) -> String {
    let kind = content_type.to_ascii_lowercase();
    if kind.contains("x-www-form-urlencoded") {
        return hide_tokens(&hide_form(text));
    }
    if kind.contains("multipart/") {
        return hide_tokens(&hide_multipart(text));
    }
    hide_tokens(&hide_json(text))
}

fn hide_multipart(text: &str) -> String {
    let Some(boundary) = text.lines().next().filter(|line| line.starts_with("--")) else {
        return text.to_owned();
    };
    let hide = |part: &str| {
        let head_end = part.find("\r\n\r\n")?;
        let head = &part[..head_end];
        let name = head.split("name=\"").nth(1)?.split('"').next()?;
        is_secret(name).then(|| format!("{head}\r\n\r\n{HIDDEN}\r\n"))
    };
    text.split(boundary)
        .map(|part| hide(part).unwrap_or_else(|| part.to_owned()))
        .collect::<Vec<_>>()
        .join(boundary)
}

/// The end of the JSON string that starts at `start`, after its last quote.
fn string_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// Hide the values of secret fields. Works on the text instead of parsed JSON,
/// so that the rest stays as it was and incomplete JSON is covered as well.
fn hide_json(text: &str) -> String {
    let bytes = text.as_bytes();
    let skip_space = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        at
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    // How deep inside the value of a secret field we are.
    let mut inside = 0_usize;
    while let Some(next) = bytes[at..].iter().position(|b| b"\"[]{}".contains(b)) {
        let start = at + next;
        out.push_str(&text[at..start]);
        if bytes[start] != b'"' {
            match bytes[start] {
                b'[' | b'{' if inside > 0 => inside += 1,
                b']' | b'}' => inside = inside.saturating_sub(1),
                _ => {}
            }
            out.push(bytes[start] as char);
            at = start + 1;
            continue;
        }
        let end = string_end(text, start);
        let literal = &text[start..end];
        at = end;
        let colon = skip_space(end);
        if bytes.get(colon) != Some(&b':') {
            out.push_str(&if inside > 0 {
                format!("\"{HIDDEN}\"")
            } else {
                hide_nested(literal)
            });
            continue;
        }
        out.push_str(literal);
        if inside > 0 || !is_secret(literal) {
            continue;
        }
        let value = skip_space(colon + 1);
        out.push_str(&text[end..value]);
        at = value;
        match bytes.get(value) {
            Some(b'"') => {
                at = string_end(text, value);
                // An empty value says that something is missing.
                let empty = at == value + 2;
                out.push_str(if empty { "\"\"" } else { "\"HIDDEN\"" });
            }
            Some(b'[' | b'{') => {
                out.push(bytes[value] as char);
                inside = 1;
                at += 1;
            }
            // Numbers are counts far more often than secrets.
            _ => {}
        }
    }
    out.push_str(&text[at..]);
    out
}

/// JSON is often packed into a JSON string.
fn hide_nested(literal: &str) -> String {
    if !literal.starts_with("\"{") && !literal.starts_with("\"[") {
        return literal.to_owned();
    }
    let Ok(inner) = serde_json::from_str::<String>(literal) else {
        return literal.to_owned();
    };
    let hidden = hide_json(&inner);
    if hidden == inner {
        return literal.to_owned();
    }
    serde_json::to_string(&hidden).unwrap_or_else(|_| format!("\"{HIDDEN}\""))
}

/// Hide what looks like a JSON Web Token or follows `Bearer`, wherever it is.
fn hide_tokens(text: &str) -> String {
    let is_token = |c: char| c.is_ascii_alphanumeric() || "-_.~+/=".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut after_bearer = false;
    while let Some(start) = rest.find(is_token) {
        let word = &rest[start..];
        let end = word.find(|c| !is_token(c)).unwrap_or(word.len());
        let (word, after) = word.split_at(end);
        out.push_str(&rest[..start]);
        let web_token = word.len() > 30 && word.starts_with("eyJ") && word.contains('.');
        let bearer = after_bearer && &rest[..start] == " " && word.len() >= 8;
        out.push_str(if web_token || bearer { HIDDEN } else { word });
        after_bearer = word.eq_ignore_ascii_case("bearer");
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const JWT: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJl";

    #[test]
    fn headers() {
        for (name, value, expected) in [
            ("Authorization", "Bearer abc", "Bearer HIDDEN"),
            ("authorization", "abc", "HIDDEN"),
            ("Cookie", "a=1; sid=2", "a=HIDDEN; sid=HIDDEN"),
            (
                "Set-Cookie",
                "sid=1; Path=/; Secure",
                "sid=HIDDEN; Path=/; Secure",
            ),
            ("X-Api-Key", "abc", "HIDDEN"),
            ("X-CSRF-Token", "abc", "HIDDEN"),
            (
                "Location",
                "https://a.b/cb?code=1&x=2#access_token=3",
                "https://a.b/cb?code=HIDDEN&x=2#access_token=HIDDEN",
            ),
            ("Content-Type", "application/json", "application/json"),
            ("X-Custom", JWT, "HIDDEN"),
            (
                "Access-Control-Allow-Headers",
                "authorization, x-token",
                "authorization, x-token",
            ),
        ] {
            assert_eq!(hide_header(name, value), expected, "{name}");
        }
    }

    #[test]
    fn urls() {
        for (url, expected) in [
            ("https://a.b/c?d=e", "https://a.b/c?d=e"),
            ("https://u:p@a.b/c", "https://HIDDEN@a.b/c"),
            (
                "https://a.b/?access_token=x&q=token&key=1",
                "https://a.b/?access_token=HIDDEN&q=token&key=HIDDEN",
            ),
            ("https://a.b/?token=", "https://a.b/?token="),
            ("a.b:443", "a.b:443"),
        ] {
            assert_eq!(hide_url(url), expected);
        }
    }

    #[test]
    fn bodies() {
        let json = "application/json";
        for (kind, text, expected) in [
            (
                json,
                r#"{ "password" : "a\"b", "user": "me" }"#,
                r#"{ "password" : "HIDDEN", "user": "me" }"#,
            ),
            (
                json,
                r#"{"max_tokens": 5, "token": ""}"#,
                r#"{"max_tokens": 5, "token": ""}"#,
            ),
            (
                json,
                r#"{"tokens":["a",{"x":"b"}],"z":["c"]}"#,
                r#"{"tokens":["HIDDEN",{"x":"HIDDEN"}],"z":["c"]}"#,
            ),
            // Cut off in the middle.
            (json, r#"{"apiKey":"abc"#, r#"{"apiKey":"HIDDEN""#),
            (json, r#"{"secret""#, r#"{"secret""#),
            (
                json,
                r#"{"body":"{\"token\":\"x\",\"a\":\"é\"}"}"#,
                r#"{"body":"{\"token\":\"HIDDEN\",\"a\":\"é\"}"}"#,
            ),
            (json, "\"\\", "\"\\"),
            (
                "application/x-www-form-urlencoded",
                "user=me&password=x",
                "user=me&password=HIDDEN",
            ),
            (
                "multipart/form-data; boundary=B",
                "--B\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nabc\r\n\
                 --B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nb\r\n--B--",
                "--B\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nHIDDEN\r\n\
                 --B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nb\r\n--B--",
            ),
            (
                "text/plain",
                "send Bearer abcdefgh123, please",
                "send Bearer HIDDEN, please",
            ),
        ] {
            assert_eq!(hide_text(text, kind), expected);
        }
        let text = format!("x {JWT} é");
        assert_eq!(hide_text(&text, "text/html"), "x HIDDEN é");
    }
}
