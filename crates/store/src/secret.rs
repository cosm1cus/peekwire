//! Hides credentials in traffic that leaves this computer or is shown to an AI.
//!
//! Headers, cookies and addresses follow known rules. In bodies, values are
//! hidden by the name of their field, which cannot find everything.
//!
//! Everything here only looks for places to replace. So the rest of a text stays
//! as it was, even if the secret was inside something encoded.

use std::{collections::VecDeque, ops::Range};

use peekwire_engine::{Direction, Header, Payload};

use crate::{
    body::Body,
    flow::{ContentNote, Flow, header},
};

pub const HIDDEN: &str = "HIDDEN";

/// Parts of names, compared without case and separators.
const SECRET_PARTS: [&str; 24] = [
    "accesskey",
    "apikey",
    "assertion",
    "authkey",
    "authorization",
    "cookie",
    "credential",
    "csrf",
    "functionskey",
    "jwt",
    "passcode",
    "passphrase",
    "passwd",
    "password",
    "privatekey",
    "pwd",
    "secret",
    "sessid",
    "sessionid",
    "sessionkey",
    "signature",
    "subscriptionkey",
    "token",
    "xsrf",
];
/// Whole names that are too short to look for inside others.
const SECRET_NAMES: [&str; 12] = [
    "auth", "cvc", "cvv", "otp", "pass", "pin", "session", "sid", "sig", "ssid", "xauth",
    "xsession",
];
/// Secret even as numbers, which are counts under most other names.
const SECRET_NUMBERS: [&str; 5] = ["cvc", "cvv", "otp", "pass", "pin"];
const SECRET_NUMBER_PARTS: [&str; 4] = ["passcode", "passwd", "password", "pwd"];
/// Only in addresses and forms. Elsewhere, these are ordinary words.
const SECRET_PARAMETERS: [&str; 2] = ["code", "key"];

/// Longer ones are not names but content, which can hold any word by accident.
const MAX_NAME: usize = 256;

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
    if name.len() > MAX_NAME {
        return false;
    }
    let name = normal(name);
    SECRET_NAMES.contains(&name.as_str()) || SECRET_PARTS.iter().any(|part| name.contains(part))
}

/// Of one decoded body. Longer ones cannot be checked in full.
const MAX_CONTENT: usize = 64 * 1024 * 1024;
/// How often something encoded may be inside something encoded.
const MAX_DEPTH: usize = 4;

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
        _ => hide_url(value),
    }
}

fn hide_cookie(cookie: &str) -> String {
    match cookie.split_once('=') {
        Some((name, _)) => format!("{name}={HIDDEN}"),
        None => HIDDEN.to_owned(),
    }
}

/// A part of a text to be replaced, usually by [`HIDDEN`].
struct Place {
    range: Range<usize>,
    /// Something else, if that would not fit.
    with: Option<Box<str>>,
}

#[derive(Default)]
struct Places(Vec<Place>);

impl Places {
    fn hide(&mut self, range: Range<usize>) {
        // Nothing there says that something is missing.
        if !range.is_empty() {
            self.0.push(Place { range, with: None });
        }
    }

    fn replace(&mut self, range: Range<usize>, with: &str) {
        let with = Some(with.into());
        self.0.push(Place { range, with });
    }

    /// Look into the part of a text that begins at `offset`.
    fn within(&mut self, offset: usize, look: impl FnOnce(&mut Self)) {
        let before = self.0.len();
        look(self);
        for place in &mut self.0[before..] {
            place.range.start += offset;
            place.range.end += offset;
        }
    }

    /// Look into the part of `text` in `range` after decoding it.
    fn unpacked(
        &mut self,
        text: &str,
        range: Range<usize>,
        packing: Packing,
        look: impl FnOnce(&str, &mut Self),
    ) {
        let packed = &text[range.clone()];
        let unpacked: String = Pieces::new(packed, packing).map(|(_, c)| c).collect();
        let mut found = Self::default();
        look(&unpacked, &mut found);
        drop(unpacked);
        let mut pieces = Pieces::new(packed, packing);
        let mut at = 0;
        // Where the character at this place of the decoded text came from.
        let mut origin = |wanted: usize| {
            while at < wanted {
                match pieces.next() {
                    Some((_, c)) => at += c.len_utf8(),
                    None => break,
                }
            }
            range.start + pieces.at
        };
        for place in found.in_order() {
            let start = origin(place.range.start);
            let end = origin(place.range.end);
            self.0.push(Place {
                range: start..end,
                with: place.with.map(|with| packing.pack(&with)),
            });
        }
    }

    /// Without overlaps.
    fn in_order(self) -> Vec<Place> {
        let mut places = self.0;
        places.sort_by(|a, b| {
            let (a, b) = (&a.range, &b.range);
            a.start.cmp(&b.start).then(b.end.cmp(&a.end))
        });
        places.dedup_by(|next, last| {
            let overlap = next.range.start < last.range.end;
            if overlap && next.range.end > last.range.end {
                last.range.end = next.range.end;
                last.with = None;
            }
            overlap
        });
        places
    }

    fn apply(self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for Place { range, with } in self.in_order() {
            out.push_str(&text[at..range.start]);
            out.push_str(with.as_deref().unwrap_or(HIDDEN));
            at = range.end;
        }
        out.push_str(&text[at..]);
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Packing {
    /// The escapes of a JSON string.
    Json,
    /// `%22`, as in addresses and forms.
    Percent,
}

impl Packing {
    fn pack(self, text: &str) -> Box<str> {
        match self {
            Self::Json => text.replace('\\', "\\\\").replace('"', "\\\""),
            Self::Percent => text
                .replace('%', "%25")
                .replace('\\', "%5C")
                .replace('"', "%22"),
        }
        .into()
    }
}

/// The characters of an encoded text, each with where it began.
struct Pieces<'a> {
    text: &'a str,
    at: usize,
    packing: Packing,
}

impl<'a> Pieces<'a> {
    fn new(text: &'a str, packing: Packing) -> Self {
        let at = 0;
        Self { text, at, packing }
    }

    fn hex(&self, range: Range<usize>) -> Option<u32> {
        let digits = self.text.as_bytes().get(range)?;
        digits.iter().try_fold(0, |value, digit| {
            Some(value * 16 + char::from(*digit).to_digit(16)?)
        })
    }

    /// The character and the length of the escape at `at`.
    fn escape(&self) -> Option<(char, usize)> {
        let at = self.at;
        if self.packing == Packing::Percent {
            // All names and marks that matter are ASCII, so bytes will do.
            let byte = self.hex(at + 1..at + 3)?;
            return Some((char::from(byte as u8), 3));
        }
        let c = self.text[at + 1..].chars().next()?;
        Some(match c {
            'n' => ('\n', 2),
            'r' => ('\r', 2),
            't' => ('\t', 2),
            'b' | 'f' => (' ', 2),
            'u' => {
                let first = self.hex(at + 2..at + 6)?;
                let second = self
                    .hex(at + 8..at + 12)
                    .filter(|_| self.text.as_bytes()[at + 6..].starts_with(b"\\u"));
                match (first, second) {
                    (0xd800..0xdc00, Some(second @ 0xdc00..0xe000)) => {
                        let c = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                        (char::from_u32(c)?, 12)
                    }
                    _ => (char::from_u32(first).unwrap_or('\u{fffd}'), 6),
                }
            }
            c => (c, 1 + c.len_utf8()),
        })
    }
}

impl Iterator for Pieces<'_> {
    type Item = (usize, char);

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.at;
        let c = self.text[start..].chars().next()?;
        let mark = match self.packing {
            Packing::Json => '\\',
            Packing::Percent => '%',
        };
        let escape = (c == mark).then(|| self.escape()).flatten();
        let (c, length) = escape.unwrap_or((c, c.len_utf8()));
        self.at += length;
        Some((start, c))
    }
}

/// Hide the password, secret parameters and tokens of an address.
pub fn hide_url(url: &str) -> String {
    let mut places = Places::default();
    find_in_url(url, &mut places);
    // Finds `;jsessionid=` in the path.
    find_parameters(url, &mut places);
    find_tokens(url, &mut places);
    find_escaped(url, 0, &mut places);
    places.apply(url)
}

fn find_in_url(url: &str, places: &mut Places) {
    let before = url.find('#').unwrap_or(url.len());
    let address = url[..before].find('?').unwrap_or(before);
    if let Some(scheme) = url[..address].find("://") {
        let start = scheme + 3;
        let end = url[start..address]
            .find('/')
            .map_or(address, |at| start + at);
        if let Some(at) = url[start..end].rfind('@') {
            places.hide(start..start + at);
        }
    }
    // Some sign-in pages return tokens in the fragment.
    for part in [address..before, before..url.len()] {
        if !part.is_empty() {
            let start = part.start + 1;
            places.within(start, |places| find_in_form(&url[start..part.end], places));
        }
    }
}

/// Secret values in `a=b&c=d`.
fn find_in_form(form: &str, places: &mut Places) {
    let mut start = 0;
    for pair in form.split('&') {
        if let Some((name, value)) = pair.split_once('=') {
            let is_parameter = || {
                SECRET_PARAMETERS
                    .iter()
                    .any(|known| name.eq_ignore_ascii_case(known))
            };
            // Base64 ends with `==`.
            let is_empty = value.bytes().all(|byte| byte == b'=');
            if !is_empty && (is_parameter() || is_secret(name)) {
                let end = start + pair.len();
                places.hide(end - value.len()..end);
            }
        }
        start += pair.len() + 1;
    }
}

/// Hide secret values in the text of a body or message. What the text looks
/// like counts, because its declared type is often wrong.
pub fn hide_text(text: &str, content_type: &str) -> String {
    let mut places = Places::default();
    find(text, content_type, 0, &mut places);
    find_escaped(text, 0, &mut places);
    places.apply(text)
}

/// Everything but what is escaped as in addresses. `depth` counts what had to
/// be decoded to get here.
fn find(text: &str, content_type: &str, depth: usize, places: &mut Places) {
    let kind = content_type.to_ascii_lowercase();
    let is_multipart =
        kind.contains("multipart/") && find_in_multipart(text, content_type, depth, places);
    if !is_multipart {
        // Tags in JSON are looked for in each string, so that none of them
        // reaches from one string to another.
        if !text.trim_start().starts_with(['{', '[', '"']) {
            find_in_elements(text, true, places);
        }
        // Programs are full of variables with such names.
        let is_program = kind.contains("script");
        find_in_json(text, !is_program, depth, places);
        let is_declared = kind.contains("x-www-form-urlencoded")
            && !text.trim_start().starts_with(['{', '[', '<']);
        if is_declared || is_form(text) {
            find_in_form(text, places);
        }
    }
    find_parameters(text, places);
    find_tokens(text, places);
}

/// Whether text looks like `a=b&c=d`. Some programs leave spaces in values.
fn is_form(text: &str) -> bool {
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-.+%[]$*".contains(c);
    let is_pair = |pair: &str| {
        pair.split_once('=')
            .is_some_and(|(name, _)| !name.is_empty() && name.chars().all(is_name))
    };
    let text = text.trim_end();
    let mut pairs = text.split('&');
    pairs.next().is_some_and(is_pair)
        && (!text.contains(char::is_whitespace)
            || (!text.contains(['\r', '\n']) && pairs.all(is_pair)))
}

/// `false` if the text has no parts.
fn find_in_multipart(text: &str, content_type: &str, depth: usize, places: &mut Places) -> bool {
    let declared = content_type
        .split(';')
        .filter_map(|parameter| parameter.trim().split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, boundary)| format!("--{}", boundary.trim().trim_matches('"')))
        .filter(|boundary| boundary.len() > 2 && text.contains(boundary.as_str()));
    // Some programs begin with an empty line.
    let first = || text.lines().find(|line| line.starts_with("--"));
    let Some(boundary) = declared.as_deref().or_else(first) else {
        return false;
    };
    let mut start = 0;
    for part in text.split(boundary) {
        let head = ["\r\n\r\n", "\n\n"]
            .iter()
            .filter_map(|end| Some(part.find(end)? + end.len()))
            .min()
            .unwrap_or(0);
        let (head, content) = part.split_at(head);
        let name = head
            .split([';', '\r', '\n'])
            .find_map(|field| field.trim().strip_prefix("name="))
            .unwrap_or_default();
        places.within(start + head.len(), |places| {
            if is_secret(name) {
                let end = content.strip_suffix('\n').unwrap_or(content);
                places.hide(0..end.strip_suffix('\r').unwrap_or(end).len());
            } else {
                find(content, "", depth, places);
            }
        });
        start += part.len() + boundary.len();
    }
    true
}

/// Secret parameters of addresses that appear anywhere in a text.
fn find_parameters(text: &str, places: &mut Places) {
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-.%[]".contains(c);
    let mut at = 0;
    // A backslash begins the escaped `&` of JSON.
    while let Some(found) = text[at..].find(['?', '&', '#', ';', '\\']) {
        let mark = text.as_bytes()[at + found];
        at += found + 1;
        let rest = &text[at..];
        let name_end = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
        let (name, value) = rest.split_at(name_end);
        let Some(value) = value.strip_prefix('=') else {
            continue;
        };
        let is_parameter = matches!(mark, b'?' | b'&' | b'#')
            && SECRET_PARAMETERS
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known));
        if !is_parameter && !is_secret(name) {
            continue;
        }
        let ends = |c: char| {
            c.is_whitespace()
                || "\"'<>&#\\;,)`".contains(c)
                || (mark == b';' && matches!(c, '/' | '?'))
        };
        let length = value.find(ends).unwrap_or(value.len());
        at += name_end + 1;
        places.hide(at..at + length);
        at += length;
    }
}

/// The end of the JSON string that starts at `start`, after its last quote, and
/// whether there is one. A string that is not `long` ends with its line.
fn string_end(text: &str, start: usize, long: bool) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return (at + 1, true),
            b'\r' | b'\n' if !long => return (at, false),
            _ => at += 1,
        }
    }
    (bytes.len(), false)
}

fn skip_space(text: &str, mut at: usize) -> usize {
    // In forms, `+` is a space.
    let is_space = |byte: &u8| byte.is_ascii_whitespace() || *byte == b'+';
    while text.as_bytes().get(at).is_some_and(is_space) {
        at += 1;
    }
    at
}

/// The values of secret fields. Works on the text instead of parsed JSON, so
/// that incomplete JSON is covered as well, and JSON in the middle of a page.
/// `bare` names have no quotes.
fn find_in_json(text: &str, bare: bool, depth: usize, places: &mut Places) {
    let bytes = text.as_bytes();
    let mut at = 0;
    // The end of the last string.
    let mut last = 0;
    // How deep inside the value of a secret field we are.
    let mut inside = 0_usize;
    while let Some(next) = bytes[at..].iter().position(|b| b"\"[]{}".contains(b)) {
        let start = at + next;
        if bytes[start] != b'"' {
            match bytes[start] {
                b'[' | b'{' if inside > 0 => inside += 1,
                b']' | b'}' => inside = inside.saturating_sub(1),
                _ => {}
            }
            at = start + 1;
            continue;
        }
        if bare
            && inside == 0
            && is_secret(bare_name(&text[last..start]))
            && !begins_name(text, start)
        {
            at = hide_string(text, start, places);
            last = at;
            continue;
        }
        if inside == 0 && start > last && is_escaped(text, start) {
            // Escaped, but not in a string that began with a quote.
            let (end, closed) = string_end(text, start, false);
            at = end - usize::from(closed);
            find_in_string(text, last..at, true, depth, places);
            last = at;
            continue;
        }
        let (end, closed) = string_end(text, start, inside > 0);
        let content = start + 1..end - usize::from(closed);
        at = end;
        last = end;
        let colon = skip_space(text, end);
        if bytes.get(colon) != Some(&b':') {
            if inside > 0 {
                places.hide(content);
            } else if closed && begins_name(text, end - 1) {
                // Something before it had an odd quote, so this one opens a string.
                at = end - 1;
                last = at;
            } else {
                find_in_string(text, content, !closed, depth, places);
            }
            continue;
        }
        let name = &text[content];
        if inside > 0 || !is_secret(name) {
            continue;
        }
        let value = skip_space(text, colon + 1);
        at = value;
        match bytes.get(value) {
            Some(b'"') => {
                at = hide_string(text, value, places);
                last = at;
            }
            Some(b'[' | b'{') => {
                inside = 1;
                at += 1;
            }
            Some(b'-' | b'0'..=b'9') if is_secret_number(name) => {
                let number = &text[value..];
                let digits = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
                at = value + number.find(|c| !digits(c)).unwrap_or(number.len());
                places.replace(value..at, "\"HIDDEN\"");
            }
            // Numbers are counts far more often than secrets.
            _ => {}
        }
    }
}

/// Whether the quotes at `start` and after it have a backslash.
fn is_escaped(text: &str, start: usize) -> bool {
    let bytes = text.as_bytes();
    let has_backslash = |quote: usize| quote > 0 && bytes[quote - 1] == b'\\';
    has_backslash(start)
        && text[start + 1..]
            .find('"')
            .is_none_or(|next| has_backslash(start + 1 + next))
}

/// Hide the string at `start`. Returns where to go on.
fn hide_string(text: &str, start: usize, places: &mut Places) -> usize {
    // A block string of GraphQL.
    if text[start..].starts_with("\"\"\"") {
        let content = start + 3;
        let length = text[content..].find("\"\"\"");
        let end = length.map_or(text.len(), |length| content + length);
        places.hide(content..end);
        return (end + 3).min(text.len());
    }
    let (end, closed) = string_end(text, start, true);
    if closed {
        places.hide(start + 1..end - 1);
        // After an odd quote, the last one may open the next string.
        return end - usize::from(begins_name(text, end - 1));
    } else if end > start + 1 {
        places.replace(start + 1..end, "HIDDEN\"");
    }
    end
}

/// The name without quotes at the end of `before`, as in the arguments of
/// GraphQL, in scripts and in tags: `name: ` or `name=`.
fn bare_name(before: &str) -> &str {
    let is_space = |c: char| c.is_ascii_whitespace() || c == '+';
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-.$".contains(c);
    let before = before.trim_end_matches(is_space);
    // A space before the colon is rather a part of `a ? b : c`.
    let before = match before.strip_suffix('=') {
        Some(before) => before.trim_end(),
        None => before.strip_suffix(':').unwrap_or_default(),
    };
    &before[before.trim_end_matches(is_name).len()..]
}

/// Whether the quote at `start` begins a name in JSON. Between two strings of
/// valid JSON, there is nothing that looks like one.
fn begins_name(text: &str, start: usize) -> bool {
    let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || b"_-.$@".contains(byte);
    let rest = &text.as_bytes()[start + 1..];
    let length = rest.iter().take(MAX_NAME).position(|byte| !is_name(byte));
    length.is_some_and(|length| {
        length > 0
            && rest[length] == b'"'
            && text.as_bytes().get(skip_space(text, start + length + 2)) == Some(&b':')
    })
}

/// What a string holds is often JSON, a form or a query itself. `is_cut` if the
/// end is missing.
fn find_in_string(
    text: &str,
    range: Range<usize>,
    is_cut: bool,
    depth: usize,
    places: &mut Places,
) {
    let content = &text[range.clone()];
    if !content.contains('\\') {
        places.within(range.start, |places| {
            find_in_elements(content, is_cut, places);
            if is_form(content) {
                find_in_form(content, places);
            }
        });
    } else if depth < MAX_DEPTH {
        places.unpacked(text, range, Packing::Json, |content, places| {
            find(content, "", depth + 1, places);
        });
    } else if names_secret(content) {
        places.hide(range);
    }
}

/// Whether a secret is named anywhere in something too deep to look into.
fn names_secret(text: &str) -> bool {
    let text = normal(text);
    SECRET_PARTS.iter().any(|part| text.contains(part))
}

/// What is escaped as in addresses: an address in a parameter of another one,
/// or JSON in a form.
fn find_escaped(text: &str, depth: usize, places: &mut Places) {
    let ends = |c: char| c.is_whitespace() || "\"<>&#?;\\`".contains(c);
    let mut at = 0;
    while let Some(found) = text[at..].find('%') {
        let found = at + found;
        let before = &text[at..found];
        let start = at + before.trim_end_matches(|c| !ends(c)).len();
        let end = text[found..].find(ends).map_or(text.len(), |to| found + to);
        at = end;
        let part = &text[start..end];
        // The name says nothing about what is in the value.
        let start = match part.split_once('=') {
            Some((name, _)) if !name.contains('%') => start + name.len() + 1,
            _ => start,
        };
        if !has_escape(&text[start..end]) {
            continue;
        }
        if depth == MAX_DEPTH {
            if names_secret(&text[start..end]) {
                places.hide(start..end);
            }
            continue;
        }
        places.unpacked(text, start..end, Packing::Percent, |value, places| {
            // Its spaces were escaped, so they do not speak against a form.
            let is_form = !value.trim_start().starts_with(['{', '[', '<', '"']);
            let kind = if is_form { FORM } else { "" };
            if is_url(value) {
                find_in_url(value, places);
            }
            find(value, kind, depth + 1, places);
            find_escaped(value, depth + 1, places);
        });
    }
}

fn is_url(text: &str) -> bool {
    let is_scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    text.split_once("://")
        .is_some_and(|(scheme, _)| scheme.chars().all(is_scheme))
}

const FORM: &str = "application/x-www-form-urlencoded";

fn has_escape(text: &str) -> bool {
    let mut parts = text.split('%');
    parts.next();
    parts.any(|part| {
        let digits = part.as_bytes().get(..2);
        digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    })
}

/// How many secret elements may be open at once. Older ones are given up.
const MAX_OPEN: usize = 32;

/// The text in elements of XML with secret names. `is_cut` if the end may be
/// missing.
fn find_in_elements(text: &str, is_cut: bool, places: &mut Places) {
    // With the beginning of their content.
    let mut open: VecDeque<(&str, usize)> = VecDeque::new();
    // Inner elements end before the outer ones, which then cover them.
    let mut secret: Vec<Range<usize>> = Vec::new();
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-.:".contains(c);
    let mut at = 0;
    while let Some(found) = text[at..].find('<') {
        let tag = at + found;
        at = tag + 1;
        let closes = text[at..].starts_with('/');
        let rest = &text[at + usize::from(closes)..];
        let name = &rest[..rest.find(|c| !is_name(c)).unwrap_or(rest.len())];
        let local = name.rsplit(':').next().unwrap_or(name);
        if local.is_empty() || !is_secret(local) {
            continue;
        }
        if closes {
            if let Some(index) = open.iter().rposition(|(known, _)| *known == name) {
                let start = open[index].1;
                open.truncate(index);
                while secret.last().is_some_and(|inner| inner.start >= start) {
                    secret.pop();
                }
                secret.push(start..tag);
            }
            continue;
        }
        let end = rest[name.len()..].find(['<', '>']);
        let Some(end) = end.map(|end| at + name.len() + end) else {
            break;
        };
        if text.as_bytes()[end] == b'>' && !text[..end].ends_with('/') {
            if open.len() == MAX_OPEN {
                open.pop_front();
            }
            open.push_back((name, end + 1));
        }
    }
    if let Some((_, start)) = open.back().filter(|_| is_cut)
        && text.trim_start().starts_with('<')
    {
        // Only if the text ends in this element, not after a word in brackets.
        let content = &text[*start..];
        let marks = content.strip_prefix(CDATA).unwrap_or(content);
        let end = marks.find('<').unwrap_or(marks.len());
        if !marks[end..].contains('>') && !marks[end..].trim_start_matches('<').contains('<') {
            secret.push(*start..text.len() - (marks.len() - end));
        }
    }
    for range in secret {
        hide_text_of_elements(text, range, places);
    }
}

const CDATA: &str = "<![CDATA[";

/// Keep the tags, so that one sees what was there.
fn hide_text_of_elements(text: &str, range: Range<usize>, places: &mut Places) {
    let mut at = range.start;
    while at < range.end {
        let rest = &text[at..range.end];
        let (start, end, next) = if rest.starts_with(CDATA) {
            let end = rest.find("]]>").unwrap_or(rest.len());
            (CDATA.len(), end, (end + 3).min(rest.len()))
        } else if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |end| end + 1);
            (end, end, end)
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            (0, end, end)
        };
        let content = &rest[start..end];
        let blank = content.len() - content.trim_start().len();
        places.hide(at + start + blank..at + start + content.trim_end().len().max(blank));
        at += next;
    }
}

/// What looks like a JSON Web Token or follows `Bearer`, wherever it is.
fn find_tokens(text: &str, places: &mut Places) {
    find_web_tokens(text, places);
    let is_token = |c: char| c.is_ascii_alphanumeric() || "-_.~+/=".contains(c);
    let mut at = 0;
    let mut after_bearer = false;
    while let Some(found) = text[at..].find(is_token) {
        let start = at + found;
        let word = &text[start..];
        let word = &word[..word.find(|c| !is_token(c)).unwrap_or(word.len())];
        if after_bearer && &text[at..start] == " " && word.len() >= 8 {
            places.hide(start..start + word.len());
        }
        after_bearer = word.eq_ignore_ascii_case("bearer");
        at = start + word.len();
    }
}

fn find_web_tokens(text: &str, places: &mut Places) {
    let is_token = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let mut at = 0;
    while let Some(found) = text[at..].find("eyJ") {
        let start = at + found;
        let token = &text[start..];
        let token = &token[..token.find(|c| !is_token(c)).unwrap_or(token.len())];
        let begins = !text[at..start].ends_with(|c: char| c.is_ascii_alphanumeric());
        if begins && token.len() > 30 && token.contains('.') {
            places.hide(start..start + token.len());
        }
        at = start + token.len();
    }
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
    fn names() {
        for name in [
            "Ocp-Apim-Subscription-Key",
            "subscription-key",
            "x-functions-key",
            "PHPSESSID",
            "X-Session",
            "user[pwd]",
            "user%5Bpwd%5D",
        ] {
            assert!(is_secret(name), "{name}");
        }
        assert_eq!(
            hide_url("https://a.b/?PHPSESSID=1"),
            "https://a.b/?PHPSESSID=HIDDEN"
        );
        assert_eq!(hide_text(r#"{"db_pwd":1}"#, ""), r#"{"db_pwd":"HIDDEN"}"#);
        for name in ["max", "key", "sessions", "keyboard", "options"] {
            assert!(!is_secret(name), "{name}");
        }
    }

    #[test]
    fn secrets_in_escaped_values() {
        for (url, expected) in [
            (
                "https://a.b/login?next=https%3A%2F%2Fa.b%2Fcb%3Faccess_token%3Ds3cret%26x%3d1",
                "https://a.b/login?next=https%3A%2F%2Fa.b%2Fcb%3Faccess_token%3DHIDDEN%26x%3d1",
            ),
            (
                "https://a.b/?query=x&variables=%7B%22password%22%3A%22hunter2%22%7D",
                "https://a.b/?query=x&variables=%7B%22password%22%3A%22HIDDEN%22%7D",
            ),
            (
                "https://a.b/?next=https%3A%2F%2Fu%3Ap%40a.b%2F%3Fcode%3D1",
                "https://a.b/?next=https%3A%2F%2FHIDDEN%40a.b%2F%3Fcode%3DHIDDEN",
            ),
            // Twice.
            (
                "https://a.b/?a=%2Fb%3Fc%3D%252Fd%253Ftoken%253Dx%2526e%253Df",
                "https://a.b/?a=%2Fb%3Fc%3D%252Fd%253Ftoken%253DHIDDEN%2526e%253Df",
            ),
            (
                "https://a.b/?query=mutation+%7Blogin%28password%3A+%22x%22%29%7D",
                "https://a.b/?query=mutation+%7Blogin%28password%3A+%22HIDDEN%22%29%7D",
            ),
            // Not escapes, or nothing in them.
            ("https://a.b/?q=100%&r=%zz%2", "https://a.b/?q=100%&r=%zz%2"),
            ("https://a.b/?q=%D1%97+z%2C", "https://a.b/?q=%D1%97+z%2C"),
        ] {
            assert_eq!(hide_url(url), expected);
        }
        for (text, expected) in [
            (
                "payload=%7B%22type%22%3A%22x%22%2C%22token%22%3A%22s3cret%22%7D",
                "payload=%7B%22type%22%3A%22x%22%2C%22token%22%3A%22HIDDEN%22%7D",
            ),
            // As Python writes it.
            (
                "payload=%7B%22token%22%3A+%22s3cret%22%2C+%22pin%22%3A+1234%7D&a=b",
                "payload=%7B%22token%22%3A+%22HIDDEN%22%2C+%22pin%22%3A+%22HIDDEN%22%7D&a=b",
            ),
            (
                "state=password%3Dmy%20long%20phrase%26a%3Db",
                "state=password%3DHIDDEN%26a%3Db",
            ),
            (
                r#"{"url":"https:\/\/a.b\/?next=%2Fcb%3Ftoken%3Dabc"}"#,
                r#"{"url":"https:\/\/a.b\/?next=%2Fcb%3Ftoken%3DHIDDEN"}"#,
            ),
        ] {
            assert_eq!(hide_text(text, ""), expected);
        }
        let text = format!("data=%7B%22a%22%3A%22{JWT}%22%7D");
        assert_eq!(hide_text(&text, ""), "data=%7B%22a%22%3A%22HIDDEN%22%7D");
    }

    #[test]
    fn unusual_forms() {
        let form = "application/x-www-form-urlencoded";
        for (kind, text, expected) in [
            (
                form,
                "password=hunter2&name=John Smith",
                "password=HIDDEN&name=John Smith",
            ),
            (
                form,
                "user=me&password=my long phrase",
                "user=me&password=HIDDEN",
            ),
            (
                form,
                "password=a\nb&name=John\nSmith",
                "password=HIDDEN&name=John\nSmith",
            ),
            (
                "",
                "password=hunter2&name=John Smith",
                "password=HIDDEN&name=John Smith",
            ),
            (
                "multipart/form-data; boundary=\"B\"",
                "\r\n--B\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nhunter2\r\n--B--",
                "\r\n--B\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nHIDDEN\r\n--B--",
            ),
            // The declared boundary is wrong, and so are the line ends.
            (
                "multipart/form-data; boundary=C",
                "\n--B\nContent-Disposition: form-data; name=\"password\"\n\nhunter2\n--B--",
                "\n--B\nContent-Disposition: form-data; name=\"password\"\n\nHIDDEN\n--B--",
            ),
        ] {
            assert_eq!(hide_text(text, kind), expected);
        }
    }

    #[test]
    fn names_without_quotes_and_in_tags() {
        for (text, expected) in [
            (
                r#"{"query":"mutation { login(email: \"a\", password: \"hunter2\") { id } }"}"#,
                r#"{"query":"mutation { login(email: \"a\", password: \"HIDDEN\") { id } }"}"#,
            ),
            (
                r#"mutation { login(password: """a "b" c""", email: "d") }"#,
                r#"mutation { login(password: """HIDDEN""", email: "d") }"#,
            ),
            (
                "<Login><User>me</User><Password>hunter2</Password></Login>",
                "<Login><User>me</User><Password>HIDDEN</Password></Login>",
            ),
            (
                "<s:Body><w:Password Type=\"a>\">x</w:Password><Token/><b>c</b></s:Body>",
                "<s:Body><w:Password Type=\"a>HIDDEN</w:Password><Token/><b>c</b></s:Body>",
            ),
            (
                "<a><Password><![CDATA[x<y]]></Password><Secrets> <B>c</B>\n</Secrets></a>",
                "<a><Password><![CDATA[HIDDEN]]></Password><Secrets> <B>HIDDEN</B>\n</Secrets></a>",
            ),
            // Cut off.
            ("<a><Password>hunt", "<a><Password>HIDDEN"),
            ("<a><Password>hunt</Pass", "<a><Password>HIDDEN</Pass"),
            (
                r#"{"xml":"\u003cPassword\u003ex\u003c/Password\u003e","n":"é"}"#,
                r#"{"xml":"\u003cPassword\u003eHIDDEN\u003c/Password\u003e","n":"é"}"#,
            ),
            // These are not elements.
            ("send <token> to me", "send <token> to me"),
            (
                r#"{"a":"Use <token>","b":"and </token>"}"#,
                r#"{"a":"Use <token>","b":"and </token>"}"#,
            ),
        ] {
            assert_eq!(hide_text(text, ""), expected);
        }
    }

    #[test]
    fn json_after_an_odd_quote() {
        for (text, expected) in [
            (
                r#"<p>24" screen</p><script>x={"accessToken":"s3cret"}</script>"#,
                r#"<p>24" screen</p><script>x={"accessToken":"HIDDEN"}</script>"#,
            ),
            (
                r#"<script>q='"';x={"a":"b","c":["d"],"accessToken":"s3cret"}</script>"#,
                r#"<script>q='"';x={"a":"b","c":["d"],"accessToken":"HIDDEN"}</script>"#,
            ),
            (
                "\"a\":\"b\" password=\"\n\"token\":\"s3cret\"",
                "\"a\":\"b\" password=\"HIDDEN\"token\":\"HIDDEN\"",
            ),
            (r#"in C:\"token":"s3cret""#, r#"in C:\"token":"HIDDEN""#),
            (
                "data: 24\" screen\n\ndata: {\"token\":\"s3cret\"}\n",
                "data: 24\" screen\n\ndata: {\"token\":\"HIDDEN\"}\n",
            ),
            (
                r#"x='{\"a\":\"b\",\"token\":\"s3cret\"}'; y={"token":"c"}"#,
                r#"x='{\"a\":\"b\",\"token\":\"HIDDEN\"}'; y={"token":"HIDDEN"}"#,
            ),
        ] {
            assert_eq!(hide_text(text, "text/html"), expected);
        }
    }

    #[test]
    fn json_in_strings() {
        for (text, expected) in [
            // Cut off within it.
            (
                r#"{"body":"{\"token\":\"s3cret\",\"b\":1"#,
                r#"{"body":"{\"token\":\"HIDDEN\",\"b\":1"#,
            ),
            (
                r#"{"body":"{\"a\":\"\u0456\",\"token\":\"s3c\u00"#,
                r#"{"body":"{\"a\":\"\u0456\",\"token\":\"HIDDEN\""#,
            ),
            // The rest keeps its escapes.
            (
                r#"["{\"pin\":1234,\"a\":\"\\u0456\\/\ud83d\ude00\"}\/"]"#,
                r#"["{\"pin\":\"HIDDEN\",\"a\":\"\\u0456\\/\ud83d\ude00\"}\/"]"#,
            ),
            (
                r#"{"body":"password=x&a=b"}"#,
                r#"{"body":"password=HIDDEN&a=b"}"#,
            ),
        ] {
            assert_eq!(hide_text(text, "application/json"), expected);
        }
        let mut text = r#"{"token":"s3cret"}"#.to_owned();
        for _ in 0..8 {
            text = serde_json::to_string(&[text]).unwrap();
            assert!(!hide_text(&text, "").contains("s3cret"));
        }
        let mut text = r#"{"token":"s3cret"}"#.to_owned();
        for _ in 0..8 {
            text = format!("a={}", text.replace('%', "%25").replace('"', "%22"));
            assert!(!hide_text(&text, "").contains("s3cret"), "{text}");
        }
    }

    #[test]
    fn the_rest_stays_as_it_was() {
        for text in [
            r#"{"label":"Password: ","a":"Token=","b":[true,null,-1.5e3],"":"x","c":"\/\u0026\n\\"}"#,
            r#"{ "a" : "b" , "c" : "<b>\"d\"</b> %20 %7B%22e%22%3A1%7D" }"#,
            "a=1&b=%20c+d&e",
            "<!doctype html><p class=\"a\">24\" <b>x</b> 100% &amp; <br/>\r\n'\"' </p>",
            "event: a\ndata: {\"b\":\"c\"}\n\n",
            "const a = b ? \"c\" : `d`; if (token == \"e\" && x !== \"f\") g(\"h\" + i);",
            "\"\\",
            "%",
            "\"\"\"",
            "<",
            "</",
            "=\"",
            "\\\"",
            "a=\"\\",
        ] {
            assert_eq!(hide_text(text, "text/html"), text);
            assert_eq!(hide_text(text, FORM), text);
        }
        // Long Base64 holds any short word, but not as a name.
        let page = "a.token\n  ? b.token : \"string\"; a.token += \"b\"";
        assert_eq!(hide_text(page, "text/html"), page);
        let program = r#"{accessKey:"accessKey"}; a.token="b""#;
        assert_eq!(hide_text(program, "text/javascript"), program);
        let hash = r#"{"integrity":"sha512-aCsRfB+/x=="}"#;
        assert_eq!(hide_text(hash, ""), hash);
        let picture = format!("{}==", "aJwTcSrF".repeat(100));
        assert_eq!(hide_text(&picture, ""), picture);
    }

    /// Any text can end anywhere and hold anything.
    #[test]
    fn nothing_makes_it_panic() {
        let pieces = [
            "\"",
            "\\",
            "%",
            "%22",
            "%25",
            "{",
            "}",
            "[",
            "]",
            ":",
            "=",
            "&",
            "?",
            "#",
            "<",
            ">",
            "</",
            "token",
            "password",
            "é",
            "😀",
            "\\u00",
            "\\ud83d",
            "\n",
            " ",
            "+",
            "://",
            "@",
            "<![CDATA[",
            "]]>",
            "--B",
            "\r\n\r\n",
            "eyJ",
            "Bearer ",
            "1",
            ";",
        ];
        let mut state = 1_u64;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..state >> 7 & 31 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                text.push_str(pieces[(state >> 33) as usize % pieces.len()]);
            }
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            for kind in ["", FORM, "multipart/form-data; boundary=B"] {
                hide_text(&text, kind);
            }
            hide_url(&text);
        }
    }

    /// Ten times the text may take about ten times as long, but not a hundred.
    #[test]
    fn long_texts_do_not_take_forever() {
        for piece in [
            "\"",
            "\\\"",
            "\\",
            "%22",
            "%25",
            "{\"a\":",
            "<token>",
            "<token",
            "</token>",
            "password=",
            "&a",
            "\"a\" ",
            "eyJ",
            "--B",
            " ",
            "a",
            "=\"",
            "\"\"\"token:",
            "token:\"",
            "[\"\\\"",
            "<token><![CDATA[",
        ] {
            let text = piece.repeat(400_000 / piece.len());
            let started = std::time::Instant::now();
            hide_text(&text, "multipart/form-data; boundary=B");
            hide_text(&text, "");
            hide_url(&text);
            let elapsed = started.elapsed();
            assert!(elapsed.as_secs() < 20, "{piece}: {elapsed:?}");
        }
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
