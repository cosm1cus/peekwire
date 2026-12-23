//! Traffic that goes through a file comes back as it was.

use std::{io::Write, sync::Arc, time::Duration};

use bytes::Bytes;
use peekwire_engine::{
    BodyOutcome, ClientCertificate, ClientId, Direction, Event, FlowId, Header, Opened, Payload,
    Recorder, ServerConnection, ServerUse, Target, TlsSession, TlsSide,
};
use peekwire_store::{
    ClientInfo, FileError, Flow, FlowKind, Store, is_session, read_har, read_session, secret,
    write_har, write_session,
};
use serde_json::Value;

fn header(name: &str, value: &[u8]) -> Header {
    Header {
        name: name.into(),
        value: Bytes::copy_from_slice(value),
    }
}

fn gzip(text: &str) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    encoder.write_all(text.as_bytes()).unwrap();
    encoder.finish().unwrap()
}

/// An exchange with compressed JSON, one with binary bodies, one that failed,
/// a socket, and a refused certificate.
fn traffic() -> Store {
    let store = Store::default();
    let client = Some(ClientId(1));
    store.set_client(
        ClientId(1),
        ClientInfo {
            name: "app".into(),
            pid: 7,
            path: Some("/bin/app".into()),
        },
    );
    let request = |id, method: &str, uri: &str, headers| Event::Request {
        id: FlowId(id),
        client,
        method: method.into(),
        uri: uri.into(),
        version: "HTTP/2.0".into(),
        headers,
    };
    let response = |id, status, headers, opened| Event::Response {
        id: FlowId(id),
        status,
        version: "HTTP/2.0".into(),
        headers,
        server: Some(ServerUse {
            connection: Arc::new(ServerConnection {
                address: Some("10.0.0.1:443".parse().unwrap()),
                dns: Some(Duration::from_millis(3)),
                connect: Duration::from_millis(20),
                tls: Some(TlsSession {
                    version: "TLSv1.3".into(),
                    cipher: "TLS13_AES_128_GCM_SHA256".into(),
                    handshake: Duration::from_millis(11),
                    client_certificate: ClientCertificate::Missing,
                }),
                proxy: Some("proxy:3128".into()),
            }),
            opened,
        }),
    };
    let body = |id, direction, data: Vec<u8>| {
        [
            Event::BodyChunk {
                id: FlowId(id),
                direction,
                data: data.into(),
            },
            Event::BodyEnd {
                id: FlowId(id),
                direction,
                outcome: BodyOutcome::Complete,
            },
        ]
    };
    let (up, down) = (Direction::ToServer, Direction::ToClient);
    let json = vec![
        header("Content-Type", b"application/json"),
        header("content-encoding", b"gzip"),
        header("Set-Cookie", b"sid=1; Path=/"),
        header("set-cookie", b"b=2"),
    ];
    let mut events = vec![request(
        1,
        "POST",
        "https://a.b/x?token=abc&q=%D1%97+z",
        vec![
            header("Authorization", b"Bearer abc"),
            header("Cookie", b"a=1; b=2"),
            header("content-type", b"application/json"),
        ],
    )];
    events.extend(body(1, up, br#"{"password":"p","n":1}"#.to_vec()));
    events.push(response(1, 200, json, Opened::Before));
    events.extend(body(1, down, gzip(r#"{"token":"t","text":"їжак"}"#)));

    events.push(request(2, "PUT", "http://a.b/bin", vec![]));
    events.extend(body(2, up, vec![0, 159, 146, 150]));
    events.push(response(2, 404, vec![], Opened::During));
    events.extend(body(2, down, vec![255, 0, 1]));
    events.push(Event::Trailers {
        id: FlowId(2),
        direction: down,
        headers: vec![header("x-sum", b"7"), header("x-token", b"t")],
    });

    events.push(request(3, "GET", "https://a.b/fails", vec![]));
    events.push(Event::Failed {
        id: FlowId(3),
        error: "connection reset".into(),
        server: None,
    });

    events.push(request(4, "GET", "wss://a.b/socket", vec![]));
    let upgrade = vec![header("Upgrade", b"websocket")];
    events.push(response(4, 101, upgrade, Opened::Earlier));
    for (direction, payload) in [
        (up, Payload::Text("привіт".into())),
        (down, Payload::Binary(Bytes::from_static(b"\xff\x00"))),
    ] {
        events.push(Event::WebSocketMessage {
            id: Some(FlowId(4)),
            direction,
            payload,
        });
    }
    events.push(Event::WebSocketClosed { id: FlowId(4) });

    events.push(Event::TlsFailed {
        id: FlowId(5),
        client,
        target: Target {
            host: "bank".into(),
            port: 443,
        },
        side: TlsSide::Client,
        error: "unknown CA".into(),
        elapsed: Duration::from_millis(5),
    });
    for event in events {
        store.record(event);
    }
    store
}

fn flows(store: &Store) -> Vec<Flow> {
    let ids = store.ids();
    ids.iter()
        .map(|id| store.read(*id, Flow::clone).unwrap())
        .collect()
}

/// Everything about a flow that a user can see, except for its number.
fn visible(flow: &Flow) -> String {
    let mut summary = flow.summary();
    summary.id = 0;
    let duration = summary.duration.take().unwrap();
    let content = |direction| flow.raw_content(direction).decode(usize::MAX - 1);
    format!(
        "{summary:#?} {duration:.2} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        flow.request_version,
        flow.request_headers,
        flow.response_headers,
        flow.response_trailers,
        content(Direction::ToServer),
        content(Direction::ToClient),
        flow.messages
            .iter()
            .map(|m| (m.direction, m.payload.clone(), m.at.as_millis()))
            .collect::<Vec<_>>(),
        flow.server.as_ref().map(|s| {
            let tls = s.connection.tls.as_ref();
            let certificate = tls.map(|tls| tls.client_certificate);
            (
                s.connection.address,
                s.connection.proxy.clone(),
                certificate,
            )
        }),
        flow.phases().connect.map(|c| c.as_millis()),
        flow.phases().wait.map(|c| c.as_millis()),
    )
}

#[test]
fn a_session_comes_back_unchanged() {
    let before = flows(&traffic());
    let mut file = Vec::new();
    write_session(&mut file, before.clone()).unwrap();
    assert!(is_session(&file));

    let store = Store::default();
    assert!(read_session(file.as_slice(), |flow| store.add(flow)).unwrap());
    let after = flows(&store);
    assert_eq!(after.len(), 5);
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(visible(before), visible(after));
        assert_eq!(before.request_body.data(), after.request_body.data());
        assert_eq!(before.response_body.data(), after.response_body.data());
        assert_eq!(before.phases(), after.phases());
    }
    // New numbers, so that nothing in the list is overwritten.
    assert!(after.iter().all(|flow| flow.id.0 > 0));
    assert_eq!(store.changes(0, 10).flows.len(), 5);
}

#[test]
fn damaged_and_foreign_files_are_told_apart() {
    let mut file = Vec::new();
    write_session(&mut file, flows(&traffic())).unwrap();
    let mut count = 0;
    // zstd ends with a block that can only be read whole.
    let cut = &file[..file.len() - 5];
    assert!(!read_session(cut, |_| count += 1).unwrap());

    let line = file.iter().position(|b| *b == b'\n').unwrap();
    let head = String::from_utf8(file[..line].to_vec()).unwrap();
    let newer = head.replace("\"format_version\":1", "\"format_version\":2");
    assert_ne!(head, newer);
    let newer = [newer.as_bytes(), &file[line..]].concat();
    let error = read_session(newer.as_slice(), |_| {}).unwrap_err();
    assert!(matches!(error, FileError::Newer));
    for foreign in [
        "",
        "hello",
        "{}",
        "{\"format\":\"x\",\"format_version\":1}\n",
    ] {
        let error = read_session(foreign.as_bytes(), |_| {}).unwrap_err();
        assert!(matches!(error, FileError::Unknown), "{foreign}");
        assert!(read_har(foreign.as_bytes(), |_| {}).is_err(), "{foreign}");
    }
}

#[test]
fn a_har_file_comes_back_unchanged() {
    let before = flows(&traffic());
    let mut file = Vec::new();
    let count = write_har(&mut file, "0", before.clone()).unwrap();
    // A refused certificate is not an exchange.
    assert_eq!(count, 4);
    let mut after = Vec::new();
    read_har(file.as_slice(), |flow| after.push(flow)).unwrap();
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(visible(before), visible(after));
    }
    let mut again = Vec::new();
    write_har(&mut again, "0", after).unwrap();
    let parse = |file: &[u8]| serde_json::from_slice::<Value>(file).unwrap();
    let (first, second) = (parse(&file), parse(&again));
    for at in 0..4 {
        for part in ["request", "response", "startedDateTime", "_peekwire"] {
            let part = |har: &Value| har["log"]["entries"][at][part].clone();
            assert_eq!(part(&first), part(&second), "{at}");
        }
    }
}

#[test]
fn har_parts_add_up_and_follow_the_standard() {
    let mut file = Vec::new();
    write_har(&mut file, "0", flows(&traffic())).unwrap();
    let har: Value = serde_json::from_slice(&file).unwrap();
    let entry = &har["log"]["entries"][0];
    assert_eq!(entry["request"]["queryString"][1]["value"], "ї z");
    assert_eq!(entry["request"]["cookies"][1]["name"], "b");
    assert_eq!(entry["response"]["cookies"][0]["value"], "1");
    let content = &entry["response"]["content"];
    assert_eq!(content["text"], r#"{"token":"t","text":"їжак"}"#);
    let socket = &har["log"]["entries"][3];
    assert_eq!(socket["_webSocketMessages"][0]["data"], "привіт");
    // The tunnel of the first request was opened before it.
    assert_eq!(entry["timings"]["connect"], -1.0);
    assert_eq!(entry["_peekwire"]["phases"]["connect"]["nanos"], 20_000_000);
}

#[test]
fn files_of_other_programs_are_read() {
    let har = r#"{"log":{"version":"1.2","entries":[
        {"startedDateTime":"2026-12-22T10:00:00.500+02:00","time":120.5,
         "request":{"method":"POST","url":"https://a.b/","httpVersion":"h3","headers":[],
           "bodySize":3,"postData":{"mimeType":"application/x-www-form-urlencoded",
             "params":[{"name":"a","value":"1"},{"name":"b","value":"2"}]}},
         "response":{"status":200,"statusText":"OK","httpVersion":"h3",
           "headers":[{"name":"content-encoding","value":"br"}],"bodySize":-1,"_transferSize":90,
           "content":{"size":2,"mimeType":"text/plain","text":"aGk=","encoding":"base64"}},
         "cache":{},"serverIPAddress":"[2606:4700::1]",
         "timings":{"blocked":1,"dns":-1,"connect":30,"ssl":20,"send":0.5,"wait":60,"receive":9}},
        {"request":{"url":"https://a.b/2"},"response":{"status":0,"_error":"net::ERR_FAILED",
           "content":{"size":500}}}
    ]}}"#;
    let mut flows = Vec::new();
    let file = [b"\xef\xbb\xbf", har.as_bytes()].concat();
    read_har(file.as_slice(), |flow| flows.push(flow)).unwrap();
    let [first, second] = flows.as_slice() else {
        panic!("{flows:?}");
    };
    let summary = first.summary();
    assert_eq!(first.request_version, "HTTP/3.0");
    assert_eq!(
        (summary.started, summary.duration, summary.response_size),
        (1_797_926_400_500, Some(120.5), 90)
    );
    // The text in a HAR file is never compressed, whatever the header says.
    let content = first.raw_content(Direction::ToClient).decode(100);
    assert_eq!(content.data, b"hi");
    assert_eq!(first.request_body.data(), b"a=1&b=2");
    let phases = first.phases();
    assert_eq!(phases.connect, Some(Duration::from_millis(10)));
    assert_eq!(phases.tls, Some(Duration::from_millis(20)));
    let address = first.server.as_ref().unwrap().connection.address;
    assert_eq!(address.unwrap().ip().to_string(), "2606:4700::1");

    assert_eq!((second.status, second.kind), (None, FlowKind::Http));
    assert_eq!(second.error.as_deref(), Some("net::ERR_FAILED"));
    assert!(second.response_body.is_partial());
}

#[test]
fn content_that_a_har_file_leaves_out_is_missing() {
    let har = r#"{"log":{"entries":[
        {"request":{"method":"POST","url":"https://a.b/","bodySize":5000}},
        {"request":{"method":"POST","url":"https://a.b/","bodySize":5000,
           "postData":{"mimeType":"image/png"}}},
        {"request":{"method":"GET","url":"https://a.b/","bodySize":0},
         "response":{"status":304,"bodySize":0,"_transferSize":90,"content":{"size":0}}},
        {"request":{"method":"GET","url":"https://a.b/","bodySize":-1},
         "response":{"status":200,"bodySize":20,"content":{"size":0,"text":""}}}
    ]}}"#;
    let mut flows = Vec::new();
    read_har(har.as_bytes(), |flow| flows.push(flow)).unwrap();
    let partial: Vec<_> = flows
        .iter()
        .map(|flow| flow.request_body.is_partial())
        .collect();
    assert_eq!(partial, [true, true, false, false]);
    assert!(peekwire_store::curl(&flows[0], peekwire_store::Shell::Posix).is_err());
    assert!(
        flows
            .iter()
            .skip(2)
            .all(|flow| !flow.response_body.is_partial())
    );
}

#[test]
fn an_answer_without_a_body_misses_nothing() {
    let store = Store::default();
    let id = FlowId(1);
    store.record(Event::Request {
        id,
        client: None,
        method: "HEAD".into(),
        uri: "https://a.b/".into(),
        version: "HTTP/2.0".into(),
        headers: vec![],
    });
    store.record(Event::Response {
        id,
        status: 200,
        version: "HTTP/2.0".into(),
        headers: vec![header("content-encoding", b"gzip")],
        server: None,
    });
    let mut flow = store.read(1, Flow::clone).unwrap();
    secret::hide(&mut flow);
    assert!(!flow.response_body.is_partial());
}

#[test]
fn nothing_secret_is_left_after_hiding() {
    let mut flows = flows(&traffic());
    for flow in &mut flows {
        secret::hide(flow);
    }
    let first = &flows[0];
    assert_eq!(first.url, "https://a.b/x?token=HIDDEN&q=%D1%97+z");
    assert_eq!(first.request_body.data(), br#"{"password":"HIDDEN","n":1}"#);
    let content = first.raw_content(Direction::ToClient).decode(100);
    assert_eq!(
        String::from_utf8(content.data).unwrap(),
        r#"{"token":"HIDDEN","text":"їжак"}"#
    );
    assert_eq!(flows[1].response_trailers[0].value, "7");
    assert_eq!(flows[1].response_trailers[1].value, "HIDDEN");
    // Binary bodies stay as they are.
    assert_eq!(flows[1].response_body.data(), [255, 0, 1]);
    let mut file = Vec::new();
    write_har(&mut file, "0", flows).unwrap();
    let file = String::from_utf8(file).unwrap();
    for secret in ["Bearer abc", "token=abc", "\"sid=1", "a=1"] {
        assert!(!file.contains(secret), "{secret}");
    }
}

#[test]
fn absurd_times_do_not_stop_a_har_file() {
    let entry = |time: &str, ms: &str| {
        format!(
            r#"{{"startedDateTime":"{time}","time":{ms},"request":{{"method":"GET","url":"https://a.b/","headers":[]}},
            "response":{{"status":200,"headers":[],"content":{{}}}},"timings":{{"blocked":{ms},"send":{ms},"wait":{ms},"receive":{ms}}}}}"#
        )
    };
    let entries = [
        entry("0001-01-01T00:00:00Z", "1"),
        entry("9999-12-31T23:59:59-23:00", "1"),
        entry("2026-01-01T00:00:00Z", "1.8e22"),
    ];
    let har = format!(r#"{{"log":{{"entries":[{}]}}}}"#, entries.join(","));
    let mut flows = vec![];
    read_har(har.as_bytes(), |flow| flows.push(flow)).unwrap();
    assert_eq!(flows.len(), 3);
    assert_eq!(write_har(Vec::new(), "0", flows).unwrap(), 3);
}

#[test]
fn a_small_file_cannot_fill_the_memory() {
    let store = Store::default();
    store.record(Event::Request {
        id: FlowId(1),
        client: None,
        method: "GET".into(),
        uri: "https://a.b/".into(),
        version: "HTTP/1.1".into(),
        headers: vec![],
    });
    let mut file = Vec::new();
    write_session(&mut file, store.read(1, Flow::clone)).unwrap();
    let head = file.iter().position(|b| *b == b'\n').unwrap() + 1;
    let mut records = zstd::stream::decode_all(&file[head..]).unwrap();
    let json = String::from_utf8(records.split_off(8)).unwrap();
    let json = json.replacen(r#""kept":0"#, r#""kept":18446744073709551615"#, 1);
    let mut bomb = file[..head].to_vec();
    let mut to = zstd::stream::write::Encoder::new(&mut bomb, 3).unwrap();
    std::io::Write::write_all(&mut to, &(json.len() as u64).to_le_bytes()).unwrap();
    std::io::Write::write_all(&mut to, json.as_bytes()).unwrap();
    to.finish().unwrap();
    let mut count = 0;
    assert!(!read_session(bomb.as_slice(), |_| count += 1).unwrap());
    assert_eq!(count, 0);
}
