//! Sessions of Charles: the JSON that it exports (`.chlsj`), and since version 5
//! a zip archive (`.chlz`) that holds the same JSON for each request, with the
//! bodies in files of their own.
//!
//! There is no description of either, so whatever is missing or looks different
//! is left out instead of refusing the file.

use std::{
    collections::BTreeMap,
    io::{Read, Seek},
    net::{IpAddr, SocketAddr},
    time::{Duration, SystemTime},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use peekwire_core::decode;
use peekwire_engine::{Direction, FlowId, Header};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zip::ZipArchive;

use crate::{
    body::{Body, BodyState},
    flow::{Flow, FlowKind, Phases, Timing, header},
    har::{self, duration},
    saved::FileError,
};

/// Protect against a small archive that unpacks to more than fits in memory.
const MAX_FILE: u64 = 256 * 1024 * 1024;
/// Enough to see whether a body is still compressed.
const MAX_TRIED: usize = 1024 * 1024;

/// What the first bytes of a file say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharlesFormat {
    Json,
    Zip,
    /// Can only be read by Charles itself.
    Other,
}

impl CharlesFormat {
    pub fn of(start: &[u8]) -> Option<Self> {
        let start = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(start);
        let start = start.trim_ascii_start();
        if start.starts_with(b"[") {
            Some(Self::Json)
        } else if start.starts_with(b"PK\x03\x04") {
            Some(Self::Zip)
        // Objects of Java, and XML.
        } else if start.starts_with(b"\xac\xed\x00\x05") || start.starts_with(b"<?xml") {
            Some(Self::Other)
        } else {
            None
        }
    }
}

/// Read a file that Charles saved. Flows get new ids.
pub fn read_charles(
    mut from: impl Read + Seek,
    format: CharlesFormat,
    mut each: impl FnMut(Flow),
) -> Result<(), FileError> {
    match format {
        CharlesFormat::Json => {
            let mut data = Vec::new();
            from.read_to_end(&mut data)?;
            let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
            let all: Vec<Value> = serde_json::from_slice(data).map_err(|_| FileError::Unknown)?;
            // Any list is valid JSON, but not a session.
            if !all.is_empty() && !all.iter().any(is_exchange) {
                return Err(FileError::Unknown);
            }
            for exchange in all.iter().filter(|value| is_exchange(value)) {
                let content = |side| inline(&exchange[side]["body"]);
                each(flow(exchange, content("request"), content("response")));
            }
            Ok(())
        }
        CharlesFormat::Zip => read_zip(from, each),
        CharlesFormat::Other => Err(FileError::OldCharles),
    }
}

fn is_exchange(value: &Value) -> bool {
    value["host"].is_string() && (value["request"].is_object() || value["method"].is_string())
}

/// The places of what belongs to one request.
#[derive(Default)]
struct Parts {
    meta: Option<usize>,
    request: Option<usize>,
    response: Option<usize>,
}

fn read_zip(from: impl Read + Seek, mut each: impl FnMut(Flow)) -> Result<(), FileError> {
    let mut archive = ZipArchive::new(from).map_err(|_| FileError::Unknown)?;
    // By number, because the names sort 10 before 2.
    let mut parts: BTreeMap<u64, Parts> = BTreeMap::new();
    for index in 0..archive.len() {
        let Some(Ok(name)) = archive.name_for_index(index) else {
            continue;
        };
        let name = name.rsplit('/').next().unwrap_or(&name);
        let Some((number, rest)) = name.split_once('-') else {
            continue;
        };
        let Ok(number) = number.parse() else { continue };
        let entry = parts.entry(number).or_default();
        match rest.split('.').next() {
            Some("meta") => entry.meta = Some(index),
            Some("req") => entry.request = Some(index),
            Some("res") => entry.response = Some(index),
            _ => {}
        }
    }
    if parts.values().all(|part| part.meta.is_none()) {
        return Err(FileError::Unknown);
    }
    let mut unpack = |index: Option<usize>| {
        let file = archive.by_index(index?).ok()?;
        let mut data = Vec::new();
        file.take(MAX_FILE).read_to_end(&mut data).ok()?;
        Some(data)
    };
    for part in parts.values() {
        // One damaged request says nothing about the others.
        let Some(meta) = unpack(part.meta) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<Value>(&meta) else {
            continue;
        };
        if is_exchange(&meta) {
            each(flow(&meta, unpack(part.request), unpack(part.response)));
        }
    }
    Ok(())
}

/// A body inside the JSON.
fn inline(body: &Value) -> Option<Vec<u8>> {
    if let Some(encoded) = body["encoded"].as_str() {
        // Some versions break long lines.
        let encoded: String = encoded.split_ascii_whitespace().collect();
        return BASE64_STANDARD.decode(encoded).ok();
    }
    Some(body["text"].as_str()?.as_bytes().to_vec())
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn flow(exchange: &Value, request: Option<Vec<u8>>, response: Option<Vec<u8>>) -> Flow {
    let host = exchange["host"].as_str().unwrap_or_default();
    let scheme = text(&exchange["scheme"]).unwrap_or("http").to_lowercase();
    let port = [&exchange["port"], &exchange["actualPort"]];
    let port = port.iter().find_map(|port| port.as_u64());
    let usual = if scheme == "https" { 443 } else { 80 };
    let is_tunnel = exchange["tunnel"] == true;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let url = if is_tunnel {
        format!("{host}:{}", port.unwrap_or(443))
    } else {
        let port = port.filter(|port| *port != usual);
        let port = port.map(|port| format!(":{port}")).unwrap_or_default();
        let path = text(&exchange["path"]).unwrap_or("/");
        let query = text(&exchange["query"]).map(|query| format!("?{query}"));
        let query = query.unwrap_or_default();
        format!("{scheme}://{host}{port}{path}{query}")
    };
    let (kind, method) = if is_tunnel {
        (FlowKind::Tunnel, "CONNECT")
    } else {
        (FlowKind::Http, text(&exchange["method"]).unwrap_or("GET"))
    };
    let mut flow = Flow::new(FlowId::next(), kind, method, url);
    let version = har::known_version(text(&exchange["protocolVersion"]).unwrap_or_default());
    flow.request_version.clone_from(&version);
    flow.response_version = version;
    let status = &exchange["response"]["status"];
    let status = status
        .as_u64()
        .or_else(|| status.as_str()?.parse().ok())
        // As in `HTTP/1.1 200 OK`.
        .or_else(|| {
            let line = exchange["response"]["header"]["firstLine"].as_str()?;
            line.split(' ').nth(1)?.parse().ok()
        });
    flow.status = status
        .and_then(|status| u16::try_from(status).ok())
        .filter(|status| (100..1000).contains(status));
    flow.error = match text(&exchange["status"]) {
        None | Some("COMPLETE" | "SUCCESS") => None,
        Some(status) if flow.status.is_none() => Some(format!("not finished in Charles: {status}")),
        Some(_) => None,
    };

    for (direction, name, content) in [
        (Direction::ToServer, "request", request),
        (Direction::ToClient, "response", response),
    ] {
        let side = &exchange[name];
        let headers = headers(&side["header"]["headers"]);
        let size = side["sizes"]["body"].as_u64().unwrap_or(0);
        *flow.body_mut(direction) = body(content, size, &headers);
        match direction {
            Direction::ToServer => flow.request_headers = headers,
            Direction::ToClient => flow.response_headers = headers,
        }
    }

    let durations = &exchange["durations"];
    let phase = |name: &str| duration(durations[name].as_f64());
    let phases = Phases {
        dns: phase("dns"),
        connect: phase("connect"),
        tls: phase("ssl"),
        send: phase("request"),
        wait: phase("latency"),
        receive: phase("response"),
    };
    let time = |name: &str| time_of(&exchange["times"][name]);
    let start = time("start");
    let since = |name: &str| time(name)?.duration_since(start?).ok();
    flow.known_phases = Some(phases);
    flow.timing = Timing {
        started: start.unwrap_or(SystemTime::UNIX_EPOCH),
        request_sent: since("requestComplete"),
        response_started: since("responseBegin").filter(|_| flow.status.is_some()),
        finished: Some(
            phase("total")
                .or_else(|| since("end"))
                .unwrap_or(Duration::ZERO),
        ),
        ..Timing::start()
    };
    let tls = [&exchange["ssl"], &exchange["tls"]];
    let tls = tls
        .iter()
        .find_map(|tls| Some((text(&tls["protocol"])?, text(&tls["cipherSuite"]))));
    let address = text(&exchange["remoteAddress"]).and_then(address);
    if let Some(address) = address {
        let tls = tls.map(|(version, cipher)| (version.to_owned(), cipher.map(str::to_owned)));
        flow.server = Some(har::server_at(address, tls, &phases));
    }
    flow
}

/// As in `example.com/192.0.2.1`, sometimes with a port.
fn address(text: &str) -> Option<SocketAddr> {
    let last = text.rsplit('/').next()?;
    let ip = |text: &str| text.trim_matches(['[', ']']).parse::<IpAddr>().ok();
    last.parse()
        .ok()
        .or_else(|| Some(SocketAddr::new(ip(last)?, 0)))
}

fn time_of(value: &Value) -> Option<SystemTime> {
    let time = OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()?;
    (1970..2200).contains(&time.year()).then(|| time.into())
}

fn headers(list: &Value) -> Vec<Header> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter_map(|pair| {
            Some(Header {
                name: pair["name"].as_str()?.to_owned(),
                value: pair["value"].as_str().unwrap_or_default().to_owned().into(),
            })
        })
        .collect()
}

/// `size` is how much Charles saw.
fn body(content: Option<Vec<u8>>, size: u64, headers: &[Header]) -> Body {
    let missing = content.is_none() && size > 0;
    let data = content.unwrap_or_default();
    Body {
        size: size.max(u64::from(!data.is_empty())),
        state: BodyState::Complete,
        evicted: false,
        decoded: !is_compressed(&data, headers),
        missing,
        data,
    }
}

/// The header alone does not tell: Charles may have undone it already.
fn is_compressed(data: &[u8], headers: &[Header]) -> bool {
    let Some(encoding) = header(headers, "content-encoding") else {
        return false;
    };
    !data.is_empty()
        && std::str::from_utf8(data).is_err()
        && decode(data, encoding, MAX_TRIED).is_ok()
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use serde_json::json;
    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn read(data: &[u8]) -> Result<Vec<Flow>, FileError> {
        let mut flows = Vec::new();
        let format = CharlesFormat::of(data).expect("a file of Charles");
        read_charles(Cursor::new(data), format, |flow| flows.push(flow))?;
        Ok(flows)
    }

    fn content(flow: &Flow, direction: Direction) -> Vec<u8> {
        flow.raw_content(direction).decode(1000).data
    }

    fn exchange() -> Value {
        json!({
            "status": "COMPLETE", "method": "POST", "protocolVersion": "HTTP/1.1",
            "scheme": "https", "host": "api.example.com", "actualPort": 443,
            "path": "/orders", "query": "page=2", "tunnel": false,
            "remoteAddress": "api.example.com/192.0.2.7",
            "ssl": {"protocol": "TLSv1.3", "cipherSuite": "TLS_AES_128_GCM_SHA256"},
            "times": {
                "start": "2026-05-01T10:00:00.000+02:00",
                "responseBegin": "2026-05-01T10:00:00.100+02:00"
            },
            "durations": {"total": 123, "dns": 3, "connect": 10, "ssl": null, "latency": 80},
            "request": {
                "header": {"headers": [{"name": "Content-Type", "value": "application/json"}]},
                "sizes": {"headers": 50, "body": 9},
                "body": {"text": "{\"id\": 1}"}
            },
            "response": {
                "status": 201,
                "header": {"headers": [{"name": "Content-Encoding", "value": "gzip"}]},
                "sizes": {"headers": 50, "body": 25},
                "body": {"encoding": "base64", "encoded": BASE64_STANDARD.encode(gzip(b"done"))}
            }
        })
    }

    fn check(flow: &Flow) {
        assert_eq!(flow.url, "https://api.example.com/orders?page=2");
        assert_eq!((flow.method.as_str(), flow.status), ("POST", Some(201)));
        assert_eq!(content(flow, Direction::ToServer), b"{\"id\": 1}");
        assert_eq!(content(flow, Direction::ToClient), b"done");
        assert_eq!(flow.timing.started_ms(), 1_777_622_400_000);
        assert_eq!(flow.timing.finished, Some(Duration::from_millis(123)));
        assert_eq!(flow.phases().wait, Some(Duration::from_millis(80)));
        let server = &flow.server.as_ref().unwrap().connection;
        assert_eq!(server.address.unwrap().ip().to_string(), "192.0.2.7");
        assert_eq!(server.tls.as_ref().unwrap().version, "TLSv1.3");
    }

    #[test]
    fn json_is_read() {
        let mut undone = exchange();
        undone["response"]["body"] = json!({"text": "done"});
        undone["actualPort"] = json!(8443);
        let tunnel =
            json!({"host": "a.example", "actualPort": 443, "tunnel": true, "method": "CONNECT"});
        let mut gone = exchange();
        gone["response"] = json!({"sizes": {"body": 10}});
        gone["status"] = json!("EXCEPTION");
        let all = json!([exchange(), undone, tunnel, gone, {"other": 1}]);
        let flows = read(format!("\n{all}").as_bytes()).unwrap();
        assert_eq!(flows.len(), 4);
        check(&flows[0]);
        assert_eq!(flows[1].url, "https://api.example.com:8443/orders?page=2");
        assert_eq!(content(&flows[1], Direction::ToClient), b"done");
        assert_eq!(
            (flows[2].kind, flows[2].url.as_str()),
            (FlowKind::Tunnel, "a.example:443")
        );
        assert!(flows[3].error.is_some() && flows[3].response_body.missing);
    }

    #[test]
    fn an_archive_is_read_in_order() {
        let mut meta = exchange();
        let request = meta["request"]["body"]["text"].take();
        let mut second = meta.clone();
        second["path"] = json!("/last");
        let mut zip = ZipWriter::new(Cursor::new(vec![]));
        for (name, data) in [
            ("10-meta.json", second.to_string().into_bytes()),
            ("2-res.json", gzip(b"done")),
            ("2-req.json", request.as_str().unwrap().into()),
            ("2-meta.json", meta.to_string().into_bytes()),
            ("3-meta.json", b"{".to_vec()),
            ("notes.txt", vec![]),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(&data).unwrap();
        }
        let flows = read(&zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!(flows.len(), 2);
        check(&flows[0]);
        assert!(flows[1].url.contains("/last") && flows[1].response_body.missing);
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(CharlesFormat::of(b"{\"log\": 1}"), None);
        assert!(matches!(read(b"[1, 2]"), Err(FileError::Unknown)));
        assert!(matches!(read(b"PK\x03\x04junk"), Err(FileError::Unknown)));
        assert!(matches!(
            read(b"\xac\xed\x00\x05sr"),
            Err(FileError::OldCharles)
        ));
    }
}
