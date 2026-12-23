//! The frames of gRPC, gRPC-Web and Connect.

use base64::{Engine, prelude::BASE64_STANDARD};
use peekwire_core::{DecodeError, Decoded, Header, decode, find};
use serde_json::Value;

/// How Protobuf or JSON messages are put into a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Each message follows its length.
    Grpc,
    /// The same as Base64.
    WebText,
    /// The body is one message.
    None,
}

/// What a content type says about the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub framing: Framing,
    /// Otherwise, messages are in Protobuf.
    pub is_json: bool,
}

pub fn format(content_type: &str) -> Option<Format> {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    let kind = kind.to_ascii_lowercase();
    let is_json = kind.ends_with("+json");
    let framing = match kind.trim_end_matches("+json").trim_end_matches("+proto") {
        "application/grpc" | "application/grpc-web" | "application/connect" => Framing::Grpc,
        "application/grpc-web-text" => Framing::WebText,
        "application/proto"
        | "application/protobuf"
        | "application/x-protobuf"
        | "application/x-protobuffer"
        | "application/vnd.google.protobuf" => Framing::None,
        _ => return None,
    };
    // `application/problem+json` and the like never get here.
    Some(Format { framing, is_json })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frame {
    /// Decompressed.
    pub data: Vec<u8>,
    /// Bytes in the body, without the length.
    pub size: usize,
    pub is_compressed: bool,
    /// The compression is unknown or the data damaged, so it is still packed.
    pub is_packed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frames {
    pub messages: Vec<Frame>,
    /// Sent at the end of the body by gRPC-Web and Connect.
    pub trailers: Vec<(String, String)>,
    /// The body ended in the middle of a message, or more follows.
    pub is_cut: bool,
}

const COMPRESSED: u8 = 0b0000_0001;
const CONNECT_END: u8 = 0b0000_0010;
const WEB_TRAILERS: u8 = 0b1000_0000;
/// Nothing follows a frame with one of these.
const END: u8 = CONNECT_END | WEB_TRAILERS;

/// Of all messages of a body that had to be decompressed. A few bytes for each
/// could otherwise fill the memory.
const MAX_UNPACKED: usize = 32 * 1024 * 1024;
/// Of the trailers, which are a few lines.
const MAX_END: usize = 256 * 1024;

/// Take a body apart. `max_messages` and `max_size` keep it short.
pub fn frames(
    body: &[u8],
    framing: Framing,
    headers: &[Header],
    max_messages: usize,
    max_size: usize,
) -> Frames {
    let decoded;
    let mut rest = match framing {
        Framing::Grpc => body,
        Framing::WebText => {
            decoded = base64(body);
            &decoded
        }
        Framing::None => {
            let message = Frame {
                data: body.to_vec(),
                size: body.len(),
                ..Frame::default()
            };
            return Frames {
                messages: vec![message],
                ..Frames::default()
            };
        }
    };
    let encoding = encoding(headers);
    let mut frames = Frames::default();
    let mut left = MAX_UNPACKED;
    while !rest.is_empty() {
        let Some((flags, data)) = next(&mut rest) else {
            frames.is_cut = true;
            break;
        };
        if flags & END != 0 {
            frames.trailers = trailers(flags, data, &encoding);
            frames.is_cut = !rest.is_empty();
            break;
        }
        let is_compressed = flags & COMPRESSED != 0;
        if frames.messages.len() == max_messages || (is_compressed && left == 0) {
            frames.is_cut = true;
            break;
        }
        let mut frame = Frame {
            size: data.len(),
            is_compressed,
            ..Frame::default()
        };
        match is_compressed.then(|| unpack(data, &encoding, max_size.min(left))) {
            Some(Some(unpacked)) => {
                left = left.saturating_sub(unpacked.data.len());
                frames.is_cut |= unpacked.truncated;
                frame.data = unpacked.data;
            }
            Some(None) => {
                frame.is_packed = true;
                frame.data = data.to_vec();
            }
            None => frame.data = data.to_vec(),
        }
        frames.messages.push(frame);
    }
    frames
}

/// What went wrong according to the end of a body. Passes over the messages, so
/// that it is quick whatever they hold.
pub fn problem_at_end(body: &[u8], framing: Framing, headers: &[Header]) -> Option<String> {
    let decoded;
    let mut rest = match framing {
        Framing::Grpc => body,
        Framing::WebText => {
            decoded = base64(body);
            &decoded
        }
        Framing::None => return None,
    };
    while let Some((flags, data)) = next(&mut rest) {
        if flags & END != 0 {
            let trailers = trailers(flags, data, &encoding(headers));
            return Frames {
                trailers,
                ..Frames::default()
            }
            .problem();
        }
    }
    None
}

/// The flags and the data of the next frame. `None` if it is not whole.
fn next<'a>(rest: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let (head, after) = rest.split_at_checked(5)?;
    let length = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let (data, after) = after.split_at_checked(length)?;
    *rest = after;
    Some((head[0], data))
}

fn encoding(headers: &[Header]) -> String {
    ["grpc-encoding", "connect-content-encoding"]
        .iter()
        .find_map(|name| find(headers, name))
        .map(|header| String::from_utf8_lossy(&header.value).into_owned())
        .unwrap_or_default()
}

/// `None` if the compression is unknown or nothing can be read.
fn unpack(data: &[u8], encoding: &str, limit: usize) -> Option<Decoded> {
    if encoding.is_empty() {
        return None;
    }
    match decode(data, encoding, limit) {
        Ok(unpacked) => Some(unpacked),
        Err(DecodeError::Damaged(data)) if !data.is_empty() => Some(Decoded {
            data,
            truncated: false,
        }),
        Err(_) => None,
    }
}

fn trailers(flags: u8, data: &[u8], encoding: &str) -> Vec<(String, String)> {
    let unpacked = (flags & COMPRESSED != 0)
        .then(|| unpack(data, encoding, MAX_END))
        .flatten();
    let data = unpacked.as_ref().map_or(data, |unpacked| &unpacked.data);
    if flags & WEB_TRAILERS != 0 {
        web_trailers(data)
    } else {
        connect_end(data)
    }
}

/// Each piece of a stream may have been encoded, and padded, on its own.
fn base64(body: &[u8]) -> Vec<u8> {
    let text: Vec<u8> = body
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for group in text.as_chunks::<4>().0 {
        match BASE64_STANDARD.decode(group) {
            Ok(data) => out.extend(data),
            Err(_) => break,
        }
    }
    out
}

impl Frames {
    /// What went wrong according to the end of the body.
    pub fn problem(&self) -> Option<String> {
        let find = |name: &str| {
            let mut trailers = self.trailers.iter();
            let found = trailers.find(|(known, _)| known.eq_ignore_ascii_case(name));
            found.map(|(_, value)| value.as_str())
        };
        problem(find).or_else(|| {
            let error: Value = serde_json::from_str(find("error")?).ok()?;
            let text = |name| error.get(name).and_then(Value::as_str);
            let code = text("code").unwrap_or("unknown");
            Some(match text("message").filter(|m| !m.is_empty()) {
                Some(message) => format!("{code}: {message}"),
                None => code.to_owned(),
            })
        })
    }
}

fn web_trailers(data: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(data)
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect()
}

fn connect_end(data: &[u8]) -> Vec<(String, String)> {
    let Ok(Value::Object(end)) = serde_json::from_slice(data) else {
        return Vec::new();
    };
    let text = |value: &Value| match value {
        Value::String(text) => text.clone(),
        Value::Array(values) => {
            let values = values.iter().map(|v| v.as_str().unwrap_or_default());
            values.collect::<Vec<_>>().join(", ")
        }
        other => other.to_string(),
    };
    let mut trailers = Vec::new();
    for (name, value) in end {
        match value {
            Value::Object(metadata) if name == "metadata" => {
                trailers.extend(
                    metadata
                        .iter()
                        .map(|(name, value)| (name.clone(), text(value))),
                );
            }
            value => trailers.push((name, text(&value))),
        }
    }
    trailers
}

/// What went wrong according to `grpc-status`, such as `NOT_FOUND: No such user`.
pub fn problem<'a>(find: impl Fn(&str) -> Option<&'a str>) -> Option<String> {
    let status = find("grpc-status")?.trim();
    if status == "0" {
        return None;
    }
    let name = status
        .parse()
        .ok()
        .and_then(status_name)
        .map_or_else(|| format!("gRPC status {status}"), str::to_owned);
    Some(match find("grpc-message").filter(|m| !m.is_empty()) {
        Some(message) => format!("{name}: {}", unescape(message)),
        None => name,
    })
}

fn status_name(code: usize) -> Option<&'static str> {
    const NAMES: [&str; 17] = [
        "OK",
        "CANCELLED",
        "UNKNOWN",
        "INVALID_ARGUMENT",
        "DEADLINE_EXCEEDED",
        "NOT_FOUND",
        "ALREADY_EXISTS",
        "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED",
        "FAILED_PRECONDITION",
        "ABORTED",
        "OUT_OF_RANGE",
        "UNIMPLEMENTED",
        "INTERNAL",
        "UNAVAILABLE",
        "DATA_LOSS",
        "UNAUTHENTICATED",
    ];
    NAMES.get(code).copied()
}

/// gRPC escapes messages as addresses do, but leaves `+` alone.
fn unescape(text: &str) -> String {
    crate::graphql::unescape(&text.replace('+', "%2B"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(flags: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![flags];
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
        out
    }

    fn all(body: &[u8], framing: Framing, headers: &[Header]) -> Frames {
        frames(body, framing, headers, 100, 1000)
    }

    #[test]
    fn content_types() {
        let of = |kind| format(kind).map(|f| (f.framing, f.is_json));
        assert_eq!(of("application/grpc"), Some((Framing::Grpc, false)));
        assert_eq!(of("application/grpc+json"), Some((Framing::Grpc, true)));
        assert_eq!(
            of("application/grpc-web-text+proto; x=1"),
            Some((Framing::WebText, false))
        );
        assert_eq!(of("application/connect+json"), Some((Framing::Grpc, true)));
        assert_eq!(of("Application/X-Protobuf"), Some((Framing::None, false)));
        assert_eq!(of("application/json"), None);
        assert_eq!(of("application/problem+json"), None);
    }

    #[test]
    fn bodies_are_taken_apart() {
        // "hello" through gzip.
        let packed = [
            31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 203, 72, 205, 201, 201, 7, 0, 134, 166, 16, 54, 5,
            0, 0, 0,
        ];
        let mut body = frame(0, b"one");
        body.extend(frame(1, &packed));
        let headers = [Header::new("Grpc-Encoding", "gzip")];
        let found = all(&body, Framing::Grpc, &headers);
        let data: Vec<_> = found.messages.iter().map(|m| m.data.as_slice()).collect();
        assert_eq!(data, [&b"one"[..], b"hello"]);
        assert!(!found.is_cut);
        // Without knowing how it was compressed.
        assert!(all(&body, Framing::Grpc, &[]).messages[1].is_packed);

        assert!(all(&body[..20], Framing::Grpc, &headers).is_cut);
        assert!(all(&body[..2], Framing::Grpc, &headers).is_cut);
        let first = frames(&body, Framing::Grpc, &headers, 1, 1000);
        assert_eq!((first.messages.len(), first.is_cut), (1, true));
    }

    #[test]
    fn small_messages_cannot_fill_the_memory() {
        const MIB: usize = 1024 * 1024;
        // 16 MiB of zeros through Brotli.
        let packed = [
            159, 255, 255, 255, 248, 39, 0, 226, 177, 64, 32, 247, 254, 31,
        ];
        let packed = frame(1, &packed);
        let mut body = packed.repeat(8);
        let headers = [Header::new("grpc-encoding", "br")];
        let found = frames(&body, Framing::Grpc, &headers, 100, 16 * MIB);
        let total: usize = found.messages.iter().map(|m| m.data.len()).sum();
        assert_eq!((total, found.is_cut), (MAX_UNPACKED, true));
        let whole = frames(&body[..packed.len()], Framing::Grpc, &headers, 1, 16 * MIB);
        assert_eq!(
            (whole.messages[0].data.len(), whole.is_cut),
            (16 * MIB, false)
        );

        // The end is found without unpacking what comes before it.
        body.extend(frame(128, b"grpc-status: 5\r\n"));
        let problem = problem_at_end(&body, Framing::Grpc, &headers);
        assert_eq!(problem.as_deref(), Some("NOT_FOUND"));
        assert_eq!(problem_at_end(&packed, Framing::Grpc, &headers), None);
    }

    #[test]
    fn trailers_inside_bodies() {
        // Two pieces with padding of their own.
        let text = BASE64_STANDARD.encode(frame(0, b"a"))
            + &BASE64_STANDARD.encode(frame(128, b"grpc-status:5\r\ngrpc-message: No+%C3%BC\r\n"));
        let web = all(text.as_bytes(), Framing::WebText, &[]);
        assert_eq!(web.messages[0].data, b"a");
        assert_eq!(web.problem().as_deref(), Some("NOT_FOUND: No+ü"));
        assert_eq!(problem(|_| Some("0")), None);
        assert_eq!(problem(|_| None), None);

        let end = br#"{"error":{"code":"internal"},"metadata":{"a":["1","2"]}}"#;
        let connect = all(&frame(2, end), Framing::Grpc, &[]);
        assert_eq!(connect.problem().as_deref(), Some("internal"));
        assert!(connect.trailers.contains(&("a".into(), "1, 2".into())));
        assert!(
            connect
                .trailers
                .contains(&("error".into(), r#"{"code":"internal"}"#.into()))
        );
    }
}
