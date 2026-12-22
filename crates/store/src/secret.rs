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
const SECRET_NAMES: [&str; 12] = [
    "auth", "cvc", "cvv", "otp", "pass", "pin", "pwd", "session", "sid", "sig", "ssid", "xauth",
];
/// Secret even as numbers, which are counts under most other names.
const SECRET_NUMBERS: [&str; 6] = ["cvc", "cvv", "otp", "pass", "pin", "pwd"];
const SECRET_NUMBER_PARTS: [&str; 3] = ["passcode", "passwd", "password"];
/// Only in addresses and forms. Elsewhere, these are ordinary words.
const SECRET_PARAMETERS: [&str; 2] = ["code", "key"];

fn normal(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_secret_number(name: &str) -> bool {
    let name = normal(name);
    SECRET_NUMBERS.contains(&name.as_str())
        || SECRET_NUMBER_PARTS.iter().any(|part| name.contains(part))
}

fn is_secret(name: &str) -> bool {
    let name = normal(name);
    SECRET_NAMES.contains(&name.as_str()) || SECRET_PARTS.iter().any(|part| name.contains(part))
}

/// Of one decoded body. Longer ones cannot be checked in full.
const MAX_CONTENT: usize = 64 * 1024 * 1024;

/// Hide everything secret in a flow.
pub fn hide(flow: &mut Flow) {
    flow.url = hide_url(&flow.url);
    if let Some(asked) = &mut flow.asked {
        asked.url = hide_url(&asked.url);
    }
    for note in &mut flow.notes {
        *note = hide_text(note, "");
    }
    for direction in [Direction::ToServer, Direction::ToClient] {
        let kind = header(flow.headers(direction), "content-type")
            .unwrap_or_default()
            .to_owned();
        hide_body(flow, direction, &kind);
    }
    flow.request_headers = hide_headers(&flow.request_headers);
    flow.response_headers = hide_headers(&flow.response_headers);
    flow.request_trailers = hide_headers(&flow.request_trailers);
    flow.response_trailers = hide_headers(&flow.response_trailers);
    if let Some(problem) = &mut flow.problem {
        *problem = hide_text(problem, "");
    }
    for message in &mut flow.messages {
        match &mut message.payload {
            Payload::Text(text) => *text = hide_text(text, ""),
            Payload::Binary(data) => {
                if let Some(hidden) = hide_data(data, "") {
                    *data = hidden.into();
                }
            }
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
        _ => match hide_data(&content.data, kind) {
            Some(hidden) => hidden,
            None if missing => content.data,
            None => return,
        },
    };
    *body = Body {
        data,
        decoded: true,
        missing,
        ..std::mem::take(body)
    };
}

/// Hide secrets in text or in data that has some text in it, such as an upload
/// with a password next to a picture. `None` if there is nothing to hide.
fn hide_data(data: &[u8], kind: &str) -> Option<Vec<u8>> {
    let text = match std::str::from_utf8(data) {
        Ok(text) => Some(text),
        // Still on its way, or cut off, in the middle of a character.
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    };
    if let Some(text) = text {
        let hidden = hide_text(text, kind);
        return (hidden != text).then(|| hidden.into_bytes());
    }
    // One character for each byte. All names and marks that matter are ASCII.
    let text: String = data.iter().map(|byte| char::from(*byte)).collect();
    let hidden = hide_text(&text, kind);
    if hidden == text {
        return None;
    }
    // Where that is not reversible, nothing is better than a secret.
    let bytes: Result<Vec<u8>, _> = hidden.chars().map(u8::try_from).collect();
    Some(bytes.unwrap_or_default())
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
        _ => hide_url(&hide_parameters(value)),
    }
}

fn hide_cookie(cookie: &str) -> String {
    match cookie.split_once('=') {
        Some((name, _)) => format!("{name}={HIDDEN}"),
        None => HIDDEN.to_owned(),
    }
}

/// Hide the password, secret parameters and tokens of an address.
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
    // Finds `;jsessionid=` in the path.
    hide_tokens(&hide_parameters(&out))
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

/// Hide secret values in the text of a body or message. What the text looks
/// like counts, because its declared type is often wrong.
pub fn hide_text(text: &str, content_type: &str) -> String {
    let kind = content_type.to_ascii_lowercase();
    let mut hidden = kind
        .contains("multipart/")
        .then(|| hide_multipart(text))
        .flatten()
        .unwrap_or_else(|| hide_json(text));
    if is_form(text) {
        hidden = hide_form(&hidden);
    }
    hide_tokens(&hide_parameters(&hidden))
}

/// Whether text looks like `a=b&c=d`.
fn is_form(text: &str) -> bool {
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-.+%[]$*".contains(c);
    text.split_once('=')
        .is_some_and(|(name, _)| !name.is_empty() && name.chars().all(is_name))
        && !text.trim_end().contains(char::is_whitespace)
}

/// `None` if the text has no parts.
fn hide_multipart(text: &str) -> Option<String> {
    let boundary = text.lines().next().filter(|line| line.starts_with("--"))?;
    let hide = |part: &str| {
        let head_end = part.find("\r\n\r\n")?;
        let (head, content) = part.split_at(head_end + 4);
        let name = head
            .split([';', '\r', '\n'])
            .find_map(|field| field.trim().strip_prefix("name="))
            .unwrap_or_default();
        Some(if is_secret(name) {
            format!("{head}{HIDDEN}\r\n")
        } else {
            format!("{head}{}", hide_text(content, ""))
        })
    };
    let parts = text
        .split(boundary)
        .map(|part| hide(part).unwrap_or_else(|| part.to_owned()));
    Some(parts.collect::<Vec<_>>().join(boundary))
}

/// Hide secret parameters of addresses that appear anywhere in a text.
fn hide_parameters(text: &str) -> String {
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-.%[]".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // A backslash begins the escaped `&` of JSON.
    while let Some(start) = rest.find(['?', '&', '#', ';', '\\']) {
        let (before, after) = rest.split_at(start + 1);
        out.push_str(before);
        rest = after;
        let mark = before.as_bytes()[start];
        let name_end = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
        let (name, value) = rest.split_at(name_end);
        let Some(value) = value.strip_prefix('=') else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let is_parameter = matches!(mark, b'?' | b'&' | b'#');
        if !is_secret(name) && !(is_parameter && SECRET_PARAMETERS.contains(&lower.as_str())) {
            continue;
        }
        let ends = |c: char| {
            c.is_whitespace()
                || "\"'<>&#\\;,)`".contains(c)
                || (mark == b';' && matches!(c, '/' | '?'))
        };
        let value_end = value.find(ends).unwrap_or(value.len());
        out.push_str(name);
        out.push('=');
        if value_end > 0 {
            out.push_str(HIDDEN);
        }
        rest = &value[value_end..];
    }
    out.push_str(rest);
    out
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
            Some(b'-' | b'0'..=b'9') if is_secret_number(literal) => {
                let number = &text[value..];
                let digits = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
                at = value + number.find(|c| !digits(c)).unwrap_or(number.len());
                out.push_str("\"HIDDEN\"");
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
    let text = hide_web_tokens(text);
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut after_bearer = false;
    while let Some(start) = rest.find(is_token) {
        let word = &rest[start..];
        let end = word.find(|c| !is_token(c)).unwrap_or(word.len());
        let (word, after) = word.split_at(end);
        out.push_str(&rest[..start]);
        let bearer = after_bearer && &rest[..start] == " " && word.len() >= 8;
        out.push_str(if bearer { HIDDEN } else { word });
        after_bearer = word.eq_ignore_ascii_case("bearer");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn hide_web_tokens(text: &str) -> String {
    let is_token = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("eyJ") {
        let (before, token) = rest.split_at(start);
        out.push_str(before);
        let end = token.find(|c| !is_token(c)).unwrap_or(token.len());
        let (token, after) = token.split_at(end);
        let begins = !out.ends_with(|c: char| c.is_ascii_alphanumeric());
        let is_secret = begins && token.len() > 30 && token.contains('.');
        out.push_str(if is_secret { HIDDEN } else { token });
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
            (
                "https://a.b/x;jsessionid=AB/y?z=1",
                "https://a.b/x;jsessionid=HIDDEN/y?z=1",
            ),
            (
                &format!("https://a.b/verify/{JWT}/now"),
                "https://a.b/verify/HIDDEN/now",
            ),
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
            // The declared type is wrong.
            (
                "application/x-www-form-urlencoded",
                r#"{"user":"me","password":"hunter2"}"#,
                r#"{"user":"me","password":"HIDDEN"}"#,
            ),
            (
                "text/plain",
                "grant_type=password&password=hunter2",
                "grant_type=password&password=HIDDEN",
            ),
            (
                json,
                r#"{"password":12345678,"otp": 123456,"n":1}"#,
                r#"{"password":"HIDDEN","otp": "HIDDEN","n":1}"#,
            ),
            (
                json,
                r#"{"url":"https:\/\/a.b\/cb?x=1\u0026access_token=abc123","n":1}"#,
                r#"{"url":"https:\/\/a.b\/cb?x=1\u0026access_token=HIDDEN","n":1}"#,
            ),
            (
                "text/html",
                r#"<a href="/cb?a=1&amp;token=abc">go</a> <p>a = b; c</p>"#,
                r#"<a href="/cb?a=1&amp;token=HIDDEN">go</a> <p>a = b; c</p>"#,
            ),
            (
                "multipart/form-data; boundary=B",
                "--B\r\nContent-Disposition: form-data; name=\"operations\"\r\n\r\n{\"token\":\"x\"}\r\n--B--",
                "--B\r\nContent-Disposition: form-data; name=\"operations\"\r\n\r\n{\"token\":\"HIDDEN\"}\r\n--B--",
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

    #[test]
    fn data_that_is_not_quite_text() {
        let hide = |data: &[u8], kind| hide_data(data, kind).unwrap_or_else(|| data.to_vec());
        // Cut off in the middle of a character.
        let cut = &r#"{"token":"abc","name":"Ї"#.as_bytes()[..24];
        assert!(std::str::from_utf8(cut).is_err());
        assert_eq!(hide(cut, ""), br#"{"token":"HIDDEN","name":""#);
        // One byte of another encoding.
        assert_eq!(
            hide(b"{\"password\":\"abc\",\"name\":\"\xe9\"}", ""),
            b"{\"password\":\"HIDDEN\",\"name\":\"\xe9\"}"
        );
        let upload = b"--B\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nabc\r\n\
            --B\r\nContent-Disposition: form-data; name=\"f\"\r\n\r\n\xff\xd8\xff\r\n--B--";
        let hidden = hide(upload, "multipart/form-data; boundary=B");
        assert!(!hidden.windows(3).any(|part| part == b"abc"));
        assert!(hidden.windows(3).any(|part| part == b"\xff\xd8\xff"));
        assert_eq!(hide_data(b"\x89PNG\xff\0\"", "image/png"), None);
    }
}
