//! Every kind of rule, over real sockets, and all of them together.

mod support;

use std::{
    convert::Infallible,
    io::Write,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request, Response, body::Incoming, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use peekwire_core::{Header, RuleSet, Side, set};
use peekwire_engine::{Decision, Event, Paused};
use serde_json::{Value, json};
use support::{HOST, TestProxy, read_head, tls_origin};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;

const LIMIT: Duration = Duration::from_secs(10);

fn use_rules(proxy: &TestProxy, rules: Value) {
    let mut rules = rules.as_array().unwrap().clone();
    for (index, rule) in rules.iter_mut().enumerate() {
        rule["id"] = json!(index + 1);
        rule["enabled"] = json!(true);
    }
    let set = json!({ "formatVersion": 1, "enabled": true, "rules": rules });
    let set = RuleSet::parse(set.to_string().as_bytes()).unwrap();
    assert_eq!(proxy.rules.set(&set), []);
}

/// Describes each request it gets in its response.
struct Origin {
    addr: SocketAddr,
    root: rustls::pki_types::CertificateDer<'static>,
    requests: Arc<AtomicUsize>,
}

async fn describe(req: Request<Incoming>, name: &str) -> Response<Full<Bytes>> {
    let (parts, body) = req.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    let mut text = format!(
        "{name}: {} {}\n",
        parts.method,
        parts.uri.path_and_query().unwrap()
    );
    for (name, value) in &parts.headers {
        text += &format!("{name}: {}\n", value.to_str().unwrap());
    }
    text += &format!("\n{}", String::from_utf8_lossy(&body));
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    encoder.write_all(text.as_bytes()).unwrap();
    Response::builder()
        .header("ETag", "\"1\"")
        .header("Cache-Control", "max-age=60")
        .header("Content-Type", "text/plain")
        .header("Content-Encoding", "gzip")
        .body(Full::new(encoder.finish().unwrap().into()))
        .unwrap()
}

async fn serve<IO>(io: IO, name: &'static str, requests: Arc<AtomicUsize>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = service_fn(move |req| {
        requests.fetch_add(1, Ordering::Relaxed);
        async move { Ok::<_, Infallible>(describe(req, name).await) }
    });
    let _ = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(io), service)
        .await;
}

async fn secure_origin(name: &'static str) -> Origin {
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let (addr, root) = tls_origin(&["h2", "http/1.1"], move |io| {
        serve(io, name, count.clone())
    })
    .await;
    Origin {
        addr,
        root,
        requests,
    }
}

async fn plain_origin(name: &'static str) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((io, _)) = listener.accept().await {
            tokio::spawn(serve(io, name, Arc::default()));
        }
    });
    addr
}

async fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

struct Reply {
    status: u16,
    headers: HeaderMap,
    /// Decompressed.
    body: String,
}

impl Reply {
    async fn read(response: Response<Incoming>) -> Self {
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        let encoding = parts.headers.get("content-encoding");
        let encoding = encoding.map_or("", |value| value.to_str().unwrap());
        let body = peekwire_core::decode(&body, encoding, 1 << 26).unwrap();
        Self {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: String::from_utf8(body.data).unwrap(),
        }
    }

    fn header(&self, name: &str) -> &str {
        let value = self.headers.get(name);
        value.map_or("", |value| value.to_str().unwrap())
    }
}

/// Send a request like an application behind the proxy, over HTTP/1.1.
async fn ask(proxy: &TestProxy, port: u16, method: &str, path: &str, body: &str) -> Reply {
    let io = timeout(LIMIT, proxy.tls(port, &["http/1.1"]))
        .await
        .unwrap();
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("Host", format!("{HOST}:{port}"))
        .header("If-None-Match", "\"1\"")
        .header("X-Test", "app")
        .body(Full::new(Bytes::from(body.to_owned())))
        .unwrap();
    let (mut client, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .unwrap();
    tokio::spawn(connection);
    let response = timeout(LIMIT, client.send_request(request)).await;
    Reply::read(response.unwrap().unwrap()).await
}

async fn ask_http2(proxy: &TestProxy, port: u16, path: &str) -> Reply {
    let io = timeout(LIMIT, proxy.tls(port, &["h2"])).await.unwrap();
    let request = Request::builder()
        .uri(format!("https://{HOST}:{port}{path}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let exec = TokioExecutor::new();
    let (mut client, connection) = hyper::client::conn::http2::handshake(exec, TokioIo::new(io))
        .await
        .unwrap();
    tokio::spawn(connection);
    let response = timeout(LIMIT, client.send_request(request)).await;
    Reply::read(response.unwrap().unwrap()).await
}

/// Send a request for an `http://` address.
async fn ask_plain(proxy: &TestProxy, url: &str) -> String {
    let mut io = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let host = url.split('/').nth(2).unwrap();
    let request = format!("GET {url} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let mut reply = Vec::new();
    let read = timeout(LIMIT, io.read_to_end(&mut reply)).await.unwrap();
    read.unwrap();
    String::from_utf8_lossy(&reply).into_owned()
}

fn applied(proxy: &TestProxy) -> Vec<String> {
    let rule = |event| match event {
        Event::RuleApplied { rule, .. } => Some(rule),
        _ => None,
    };
    proxy.events().into_iter().filter_map(rule).collect()
}

fn notes(proxy: &TestProxy) -> Vec<String> {
    let note = |event| match event {
        Event::Note { text, .. } => Some(text),
        _ => None,
    };
    proxy.events().into_iter().filter_map(note).collect()
}

#[tokio::test]
async fn block_answers_without_the_server() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([{ "kind": "block", "name": "ads", "match": { "url": "localhost/ads/*" } }]),
    );
    let reply = ask(&proxy, port, "POST", "/ads/1", "body").await;
    assert_eq!(reply.status, 403);
    assert!(reply.body.contains("PeekWire blocked"), "{}", reply.body);
    assert_eq!(origin.requests.load(Ordering::Relaxed), 0);
    assert_eq!(applied(&proxy), ["Block \u{201c}ads\u{201d}"]);
    assert_eq!(ask(&proxy, port, "GET", "/other", "").await.status, 200);

    // A whole host is not even connected.
    let nobody = free_port().await;
    use_rules(
        &proxy,
        json!([{ "kind": "block", "match": { "url": "localhost" } }]),
    );
    assert_eq!(ask(&proxy, nobody, "GET", "/", "").await.status, 403);
    assert_eq!(ask_http2(&proxy, nobody, "/").await.status, 403);
    let reply = ask_plain(&proxy, &format!("http://{HOST}:{nobody}/")).await;
    assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
    let failed = |event: &Event| matches!(event, Event::ConnectFailed { .. });
    assert!(!proxy.events().iter().any(failed));
}

#[tokio::test]
async fn allow_blocks_everything_else() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([
            { "kind": "allow", "match": { "url": "localhost/ok*" } },
            { "kind": "block", "match": { "url": "localhost/ok/not" } },
        ]),
    );
    assert_eq!(ask(&proxy, port, "GET", "/ok", "").await.status, 200);
    assert_eq!(ask(&proxy, port, "GET", "/no", "").await.status, 403);
    assert_eq!(ask(&proxy, port, "GET", "/ok/not", "").await.status, 403);
}

#[tokio::test]
async fn map_remote_asks_another_server() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let (other, nobody) = (plain_origin("b").await, free_port().await);
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([{
            "kind": "mapRemote", "match": { "url": "localhost/v1/*" },
            "to": format!("http://127.0.0.1:{}/v2", other.port()),
        }]),
    );
    // Whether or not the original server exists.
    for port in [port, nobody] {
        let reply = ask(&proxy, port, "POST", "/v1/x?y=1", "content").await;
        assert!(
            reply.body.starts_with("b: POST /v2/x?y=1\n"),
            "{}",
            reply.body
        );
        assert!(
            reply.body.contains(&format!("host: {other}\n")),
            "{}",
            reply.body
        );
        assert!(reply.body.ends_with("\n\ncontent"), "{}", reply.body);
        let reply = ask_http2(&proxy, port, "/v1/x").await;
        assert!(reply.body.starts_with("b: GET /v2/x\n"), "{}", reply.body);
        assert!(
            reply.body.contains(&format!("host: {other}\n")),
            "{}",
            reply.body
        );
    }
    let reply = ask(&proxy, port, "GET", "/other", "").await;
    assert!(reply.body.starts_with("a: GET /other\n"), "{}", reply.body);
    // Not mapped, and nobody is there.
    assert_eq!(ask_http2(&proxy, nobody, "/other").await.status, 502);

    let changed = proxy
        .wait_for(|event| match event {
            Event::RequestChanged { uri, .. } => Some(uri.clone()),
            _ => None,
        })
        .await;
    assert_eq!(changed, format!("http://{other}/v2/x?y=1"));
}

#[tokio::test]
async fn map_remote_can_lead_from_http_to_https() {
    let origin = secure_origin("a").await;
    let proxy = TestProxy::start(vec![origin.root]).await;
    let to = format!("https://{HOST}:{}", origin.addr.port());
    use_rules(
        &proxy,
        json!([{ "kind": "mapRemote", "match": { "url": "http://app.test" }, "to": to }]),
    );
    let reply = ask_plain(&proxy, "http://app.test/x").await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    let server = proxy.wait_for(|event| match event {
        Event::Response { server, .. } => server.clone(),
        _ => None,
    });
    let connection = server.await.connection;
    assert_eq!(connection.address, Some(origin.addr));
    assert_eq!(connection.tls.as_ref().unwrap().version, "TLSv1.3");
}

#[tokio::test]
async fn failures_of_a_mapped_server_are_recorded_with_the_request() {
    let nobody = free_port().await;
    let proxy = TestProxy::start(vec![]).await;
    let to = format!("http://127.0.0.1:{nobody}");
    use_rules(
        &proxy,
        json!([{ "kind": "mapRemote", "match": { "url": "localhost/x" }, "to": to }]),
    );
    // Neither the mapped nor the original server answers.
    for path in ["/x", "/y"] {
        assert_eq!(ask(&proxy, nobody, "GET", path, "").await.status, 502);
    }
    let failed = |event| match event {
        Event::Failed { error, .. } => Some(error),
        _ => None,
    };
    let errors: Vec<_> = proxy.events().into_iter().filter_map(failed).collect();
    assert_eq!(errors.len(), 2);
    assert!(errors.iter().all(|error| !error.is_empty()), "{errors:?}");
}

#[tokio::test]
async fn map_local_answers_with_text_files_and_folders() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.json"), "{}").unwrap();
    std::fs::write(dir.path().join("index.html"), "home").unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    encoder.write_all(b"small").unwrap();
    let small = dir.path().join("a.js.gz");
    std::fs::write(&small, encoder.finish().unwrap()).unwrap();
    let file = dir.path().join("a.json");
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([
            { "kind": "mapLocal", "match": { "url": "localhost/text" }, "status": 418,
              "headers": [["X-Mine", "1"]], "body": { "text": "tea" } },
            { "kind": "mapLocal", "match": { "url": "localhost/file" }, "status": 200,
              "body": { "file": file } },
            { "kind": "mapLocal", "match": { "url": "localhost/dir/*" }, "status": 200,
              "body": { "file": dir.path() } },
            { "kind": "mapLocal", "match": { "url": "localhost/small" }, "status": 200,
              "headers": [["Content-Encoding", "gzip"]], "body": { "file": small } },
        ]),
    );
    let reply = ask(&proxy, port, "PUT", "/text", "content").await;
    assert_eq!((reply.status, reply.header("x-mine")), (418, "1"));
    assert_eq!(
        (reply.body.as_str(), reply.header("content-length")),
        ("tea", "3")
    );
    let reply = ask(&proxy, port, "GET", "/file", "").await;
    assert_eq!(reply.body, "{}");
    assert_eq!(reply.header("content-type"), "application/json");
    assert_eq!(ask(&proxy, port, "GET", "/dir/", "").await.body, "home");
    assert_eq!(
        ask(&proxy, port, "GET", "/dir/a.json?v", "").await.body,
        "{}"
    );
    let reply = ask(&proxy, port, "GET", "/small", "").await;
    assert_eq!(
        (reply.body.as_str(), reply.header("content-encoding")),
        ("small", "gzip")
    );
    for missing in ["/dir/no", "/dir/..%2f..%2fx"] {
        assert_eq!(ask(&proxy, port, "GET", missing, "").await.status, 404);
    }
    assert_eq!(notes(&proxy).len(), 2);
    // The request that no server read is still recorded.
    let sent = proxy.wait_for(|event| match event {
        Event::BodyChunk { data, .. } if data == "content" => Some(()),
        _ => None,
    });
    sent.await;
}

#[tokio::test]
async fn no_caching_works_on_both_sides() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    let reply = ask(&proxy, port, "GET", "/", "").await;
    assert!(reply.body.contains("if-none-match"));
    assert_eq!(reply.header("etag"), "\"1\"");

    use_rules(
        &proxy,
        json!([{ "kind": "noCache", "match": { "url": "localhost" } }]),
    );
    let reply = ask(&proxy, port, "GET", "/", "").await;
    assert!(!reply.body.contains("if-none-match"), "{}", reply.body);
    assert!(
        reply.body.contains("cache-control: no-cache"),
        "{}",
        reply.body
    );
    assert_eq!(reply.header("etag"), "");
    assert_eq!(reply.header("cache-control"), "no-store");
}

#[tokio::test]
async fn rewrite_changes_both_sides() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([{ "kind": "rewrite", "match": { "url": "localhost" }, "edits": [
            { "on": "request", "change": "setHeader", "name": "x-test", "value": "rule" },
            { "on": "request", "change": "setQuery", "name": "q", "value": "1" },
            { "on": "request", "change": "replaceInBody", "find": "old", "value": "newer" },
            { "on": "response", "change": "setStatus", "status": 202 },
            { "on": "response", "change": "replaceInBody", "find": "^a: (\\w+)", "value": "z: $1", "regex": true },
        ]}]),
    );
    for body in ["an old text", "nothing"] {
        let reply = ask(&proxy, port, "POST", "/p", body).await;
        assert_eq!(reply.status, 202);
        assert!(reply.body.starts_with("z: POST /p?q=1\n"), "{}", reply.body);
        assert!(reply.body.contains("x-test: rule\n"), "{}", reply.body);
        // Was compressed, and could only be changed as plain text.
        assert_eq!(reply.header("content-encoding"), "");
        let expected = body.replace("old", "newer");
        assert!(
            reply
                .body
                .contains(&format!("content-length: {}\n", expected.len()))
        );
        assert!(reply.body.ends_with(&expected), "{}", reply.body);
    }
    // Without a change to the body, it stays compressed.
    use_rules(
        &proxy,
        json!([{ "kind": "rewrite", "match": { "url": "localhost" }, "edits": [
            { "on": "response", "change": "addHeader", "name": "X-New", "value": "1" },
            { "on": "response", "change": "replaceInBody", "find": "is not there", "value": "" },
        ]}]),
    );
    let reply = ask(&proxy, port, "GET", "/", "").await;
    assert_eq!(
        (reply.header("x-new"), reply.header("content-encoding")),
        ("1", "gzip")
    );
}

#[tokio::test]
async fn scripts_change_and_answer() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let other = plain_origin("b").await;
    let proxy = TestProxy::start(vec![origin.root]).await;
    let source = format!(
        r#"function onRequest(request) {{
            if (request.url.endsWith("/answer")) return {{ status: 201, body: {{ ok: true }} }};
            if (request.url.endsWith("/move")) request.url = "http://{other}/moved";
            if (request.url.endsWith("/broken")) missing();
            request.body += "!";
            console.log(request.method);
        }}
        function onResponse(response, request) {{
            response.headers.set("X-Script", request.method);
        }}"#
    );
    let script = |by_ai: bool| json!([{ "kind": "script", "byAi": by_ai, "match": { "url": "localhost" }, "source": source }]);
    use_rules(&proxy, script(false));
    let reply = ask(&proxy, port, "POST", "/", "hi").await;
    assert!(reply.body.ends_with("\n\nhi!"), "{}", reply.body);
    assert_eq!(reply.header("x-script"), "POST");
    assert_eq!(notes(&proxy), ["Script: POST"]);

    let reply = ask(&proxy, port, "GET", "/answer", "").await;
    assert_eq!((reply.status, reply.body.as_str()), (201, r#"{"ok":true}"#));
    let reply = ask(&proxy, port, "GET", "/move", "").await;
    assert!(reply.body.starts_with("b: GET /moved\n"), "{}", reply.body);
    // A mistake leaves the request as it was.
    let reply = ask(&proxy, port, "GET", "/broken", "x").await;
    assert!(reply.body.ends_with("\n\nx"), "{}", reply.body);
    assert!(notes(&proxy).iter().any(|note| note.contains("missing")));

    use_rules(&proxy, script(true));
    let reply = ask(&proxy, port, "GET", "/move", "").await;
    assert!(reply.body.starts_with("a: GET /move\n"), "{}", reply.body);
}

/// Wait until something stops at a breakpoint.
async fn paused(proxy: &TestProxy) -> Paused {
    timeout(LIMIT, async {
        loop {
            if let Some(paused) = proxy.rules.paused().pop() {
                return paused;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn breakpoints_wait_for_a_decision() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([{ "kind": "breakpoint", "match": { "url": "localhost" }, "request": true, "response": true }]),
    );
    let app = ask(&proxy, port, "POST", "/x", "text");
    let user = async {
        let stop = paused(&proxy).await;
        assert_eq!(stop.request.body.as_deref(), Some("text"));
        assert_eq!(origin.requests.load(Ordering::Relaxed), 0);
        let mut request = stop.request;
        request.url = request.url.replace("/x", "/y");
        request.body = Some("edited".into());
        set(&mut request.headers, "X-Test", "user");
        let mut wrong = request.clone();
        wrong.url = "nowhere".into();
        assert!(
            proxy
                .rules
                .resume(stop.id, Decision::Request(wrong))
                .is_err()
        );
        proxy
            .rules
            .resume(stop.id, Decision::Request(request))
            .unwrap();

        let stop = paused(&proxy).await;
        let mut response = stop.response.unwrap();
        let body = response.body.unwrap();
        assert!(body.starts_with("a: POST /y\n"), "{body}");
        assert!(body.contains("x-test: user\n") && body.ends_with("edited"));
        response.status = 500;
        response.body = Some("changed".into());
        proxy
            .rules
            .resume(stop.id, Decision::Response(response))
            .unwrap();
        assert!(proxy.rules.resume(stop.id, Decision::Continue).is_err());
    };
    let (reply, ()) = tokio::join!(app, user);
    assert_eq!((reply.status, reply.body.as_str()), (500, "changed"));
    assert_eq!(reply.header("content-length"), "7");

    let sides = proxy.events().into_iter().filter_map(|event| match event {
        Event::Paused { side, .. } => Some(Some(side)),
        Event::Resumed { .. } => Some(None),
        _ => None,
    });
    let expected = [Some(Side::Request), None, Some(Side::Response), None];
    assert_eq!(sides.collect::<Vec<_>>(), expected);
}

#[tokio::test]
async fn breakpoints_can_stop_a_request_and_forget_those_who_left() {
    let proxy = TestProxy::start(vec![]).await;
    use_rules(
        &proxy,
        json!([{ "kind": "breakpoint", "match": { "url": "localhost" }, "request": true, "response": false }]),
    );
    let nobody = free_port().await;
    let app = ask(&proxy, nobody, "GET", "/", "");
    let user = async {
        let stop = paused(&proxy).await;
        proxy.rules.resume(stop.id, Decision::Stop).unwrap();
    };
    assert_eq!(tokio::join!(app, user).0.status, 502);

    let user = async {
        let stop = paused(&proxy).await;
        let answer = peekwire_core::Response {
            status: 200,
            headers: vec![Header::new("X-By", "user")],
            body: Some("mine".into()),
        };
        proxy
            .rules
            .resume(stop.id, Decision::Response(answer))
            .unwrap();
    };
    let reply = tokio::join!(ask(&proxy, nobody, "GET", "/", ""), user).0;
    assert_eq!(
        (reply.header("x-by"), reply.body.as_str()),
        ("user", "mine")
    );

    let failures = |proxy: &TestProxy| {
        let events = proxy.events().into_iter();
        events.filter(|e| matches!(e, Event::Failed { .. })).count()
    };
    assert_eq!(failures(&proxy), 1);
    // Over HTTP/2, the proxy learns at once that the application gave up.
    tokio::select! {
        _ = ask_http2(&proxy, nobody, "/") => panic!("nobody answered"),
        _ = paused(&proxy) => {}
    }
    timeout(LIMIT, async {
        while !proxy.rules.paused().is_empty() || failures(&proxy) < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

/// The rule may be made by AI, but the decision is the user's.
#[tokio::test]
async fn users_can_send_a_paused_request_elsewhere() {
    let other = plain_origin("other").await;
    let proxy = TestProxy::start(vec![]).await;
    use_rules(
        &proxy,
        json!([{ "kind": "breakpoint", "byAi": true, "match": { "url": "a.invalid" }, "request": true, "response": false }]),
    );
    let app = ask_plain(&proxy, "http://a.invalid/x");
    let user = async {
        let stop = paused(&proxy).await;
        let mut request = stop.request;
        request.url = format!("http://{other}/y");
        let decision = Decision::Request(request);
        proxy.rules.resume(stop.id, decision).unwrap();
    };
    let reply = tokio::join!(app, user).0;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
}

#[tokio::test]
async fn dns_rules_give_a_host_another_address() {
    let origin = plain_origin("a").await;
    let proxy = TestProxy::start(vec![]).await;
    use_rules(
        &proxy,
        json!([{ "kind": "dns", "match": { "url": "*.example.invalid" }, "address": "127.0.0.1" }]),
    );
    let url = format!("http://api.example.invalid:{}/x", origin.port());
    let reply = ask_plain(&proxy, &url).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    let address = proxy.wait_for(|event| match event {
        Event::Response { server, .. } => server.as_ref()?.connection.address,
        _ => None,
    });
    assert_eq!(address.await, origin);
    assert_eq!(applied(&proxy), ["DNS"]);
}

#[tokio::test]
async fn dns_rules_can_be_about_one_port() {
    let origin = plain_origin("a").await;
    let proxy = TestProxy::start(vec![]).await;
    let place = format!("api.example.invalid:{}", origin.port());
    let rule =
        |place: &str| json!([{ "kind": "dns", "match": { "url": place }, "address": "127.0.0.1" }]);
    use_rules(&proxy, rule(&place));
    let reply = ask_plain(&proxy, &format!("http://{place}/")).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    use_rules(&proxy, rule("api.example.invalid:1"));
    let reply = ask_plain(&proxy, &format!("http://{place}/")).await;
    assert!(reply.starts_with("HTTP/1.1 502"), "{reply}");
}

/// Passes requests on, and speaks WebSocket over HTTP/2. Echoes `x-test`.
async fn http2_socket_origin() -> Origin {
    let answer = |mut req: Request<Incoming>| async move {
        let mut response = Response::new(Full::new(Bytes::new()));
        if let Some(value) = req.headers().get("x-test") {
            response.headers_mut().insert("x-test", value.clone());
        }
        if req.method() == hyper::Method::CONNECT {
            let upgraded = hyper::upgrade::on(&mut req);
            tokio::spawn(async move { echo(TokioIo::new(upgraded.await.unwrap())).await });
        }
        Ok::<_, Infallible>(response)
    };
    let (addr, root) = tls_origin(&["h2"], move |io| async move {
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .enable_connect_protocol()
            .serve_connection(TokioIo::new(io), service_fn(answer))
            .await;
    })
    .await;
    Origin {
        addr,
        root,
        requests: Arc::default(),
    }
}

async fn echo(io: impl AsyncRead + AsyncWrite + Unpin) {
    let role = tokio_tungstenite::tungstenite::protocol::Role::Server;
    let mut socket = tokio_tungstenite::WebSocketStream::from_raw_socket(io, role, None).await;
    while let Some(Ok(message)) = socket.next().await {
        if message.is_text() {
            socket.send(message).await.unwrap();
        }
    }
}

#[tokio::test]
async fn sockets_over_http2_can_be_changed_and_mapped() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (io, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(io).await.unwrap();
        let _ = socket.next().await;
        socket.send(Message::text("other")).await.unwrap();
        let _ = socket.next().await;
    });
    let origin = http2_socket_origin().await;
    let proxy = TestProxy::start(vec![origin.root]).await;
    let set_header =
        json!({ "on": "request", "change": "setHeader", "name": "X-Test", "value": "1" });
    use_rules(
        &proxy,
        json!([
            { "kind": "rewrite", "match": { "url": "localhost" }, "edits": [set_header] },
            { "kind": "mapRemote", "match": { "url": "localhost/mapped" }, "to": format!("http://{other}") },
        ]),
    );
    let port = origin.addr.port();
    let io = proxy.tls(port, &["h2"]).await;
    let (mut client, connection) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(io))
            .await
            .unwrap();
    tokio::spawn(connection);
    let url = |path: &str| format!("https://{HOST}:{port}{path}");
    // Only now it is known that the server speaks it.
    let first = Request::get(url("/")).body(Full::<Bytes>::default());
    client.send_request(first.unwrap()).await.unwrap();

    for (path, header, reply) in [("/", Some("1"), "hello"), ("/mapped", None, "other")] {
        let request = Request::connect(url(path))
            .extension(hyper::ext::Protocol::from_static("websocket"))
            .header("sec-websocket-version", "13")
            .body(Full::default())
            .unwrap();
        let response = timeout(LIMIT, client.send_request(request)).await;
        let response = response.unwrap().unwrap();
        assert_eq!(response.status(), 200, "{:#?}", proxy.events());
        let seen = response.headers().get("x-test");
        assert_eq!(seen.map(|value| value.to_str().unwrap()), header);
        let io = TokioIo::new(hyper::upgrade::on(response).await.unwrap());
        let role = tokio_tungstenite::tungstenite::protocol::Role::Client;
        let mut socket = tokio_tungstenite::WebSocketStream::from_raw_socket(io, role, None).await;
        socket.send(Message::text("hello")).await.unwrap();
        let answer = timeout(LIMIT, socket.next()).await.unwrap();
        assert_eq!(answer.unwrap().unwrap(), Message::text(reply));
    }
    assert_eq!(notes(&proxy), Vec::<String>::new());
}

#[tokio::test]
async fn throttle_delays_and_slows_down() {
    let origin = secure_origin("a").await;
    let port = origin.addr.port();
    let proxy = TestProxy::start(vec![origin.root]).await;
    let content = "x".repeat(20_000);
    let time = async |rules: Value| {
        use_rules(&proxy, rules);
        let started = Instant::now();
        let reply = ask(&proxy, port, "POST", "/", &content).await;
        assert!(reply.body.ends_with(&content));
        started.elapsed()
    };
    let throttle = |delay: u32, download: u32, upload: u32| {
        json!([{ "kind": "throttle", "match": { "url": "localhost" },
                 "delayMs": delay, "downloadKbps": download, "uploadKbps": upload }])
    };
    let delayed = time(throttle(300, 0, 0)).await;
    assert!(delayed >= Duration::from_millis(300), "{delayed:?}");
    // 160 kilobits at 400 kilobits per second.
    let uploaded = time(throttle(0, 0, 400)).await;
    assert!(uploaded >= Duration::from_millis(390), "{uploaded:?}");
    assert!(uploaded < Duration::from_secs(3), "{uploaded:?}");

    use_rules(
        &proxy,
        json!([
            { "kind": "mapLocal", "match": { "url": "localhost" }, "status": 200, "body": { "text": content } },
            { "kind": "throttle", "match": { "url": "localhost" },
              "delayMs": 0, "downloadKbps": 800, "uploadKbps": 0 },
        ]),
    );
    let started = Instant::now();
    // Two at once share the speed.
    let (one, two) = tokio::join!(
        ask(&proxy, port, "GET", "/", ""),
        ask(&proxy, port, "GET", "/", "")
    );
    assert_eq!((one.body.len(), two.body.len()), (20_000, 20_000));
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(390), "{elapsed:?}");
}

#[tokio::test]
async fn all_kinds_work_together_in_their_order() {
    let nobody = free_port().await;
    let other = plain_origin("b").await;
    let proxy = TestProxy::start(vec![]).await;
    // The order in the list says nothing about different kinds.
    use_rules(
        &proxy,
        json!([
            { "kind": "throttle", "match": { "url": "localhost" }, "delayMs": 50, "downloadKbps": 9000, "uploadKbps": 9000 },
            { "kind": "breakpoint", "match": { "url": "localhost" }, "request": true, "response": true },
            { "kind": "script", "match": { "url": "localhost" }, "source":
              "function onRequest(r) { r.headers.set('X-Order', r.headers.get('X-Order') + ' script'); }
               function onResponse(r) { r.headers.set('X-Order', r.headers.get('X-Order') + ' script'); }" },
            { "kind": "rewrite", "match": { "url": "localhost" }, "edits": [
                { "on": "request", "change": "setHeader", "name": "X-Order", "value": "rewrite" },
                { "on": "request", "change": "setHeader", "name": "Pragma", "value": "rewrite" },
                { "on": "response", "change": "setHeader", "name": "X-Order", "value": "rewrite" },
                { "on": "response", "change": "setHeader", "name": "ETag", "value": "rewrite" },
            ]},
            { "kind": "noCache", "match": { "url": "localhost" } },
            { "kind": "mapRemote", "match": { "url": "localhost" }, "to": format!("http://sub.example.invalid:{}", other.port()) },
            { "kind": "dns", "match": { "url": "sub.example.invalid" }, "address": "127.0.0.1" },
            // Looks at the address that was asked for, not the mapped one.
            { "kind": "block", "match": { "url": "sub.example.invalid" } },
            { "kind": "allow", "match": { "url": "localhost" } },
        ]),
    );
    let user = async {
        let stop = paused(&proxy).await;
        let mut request = stop.request;
        assert!(request.url.starts_with("http://sub.example.invalid"));
        let header = |headers: &[Header], name: &str| {
            let header = peekwire_core::find(headers, name).unwrap();
            String::from_utf8(header.value.to_vec()).unwrap()
        };
        assert_eq!(header(&request.headers, "x-order"), "rewrite script");
        assert_eq!(header(&request.headers, "pragma"), "rewrite");
        set(&mut request.headers, "X-Order", "rewrite script user");
        proxy
            .rules
            .resume(stop.id, Decision::Request(request))
            .unwrap();
        let stop = paused(&proxy).await;
        let mut response = stop.response.unwrap();
        assert_eq!(header(&response.headers, "x-order"), "rewrite script");
        assert_eq!(header(&response.headers, "etag"), "rewrite");
        assert_eq!(header(&response.headers, "cache-control"), "no-store");
        set(&mut response.headers, "X-Order", "rewrite script user");
        proxy
            .rules
            .resume(stop.id, Decision::Response(response))
            .unwrap();
    };
    let app = ask(&proxy, nobody, "GET", "/x", "");
    let (reply, ()) = tokio::join!(app, user);
    assert!(reply.body.starts_with("b: GET /x\n"), "{}", reply.body);
    assert!(
        reply.body.contains("x-order: rewrite script user\n"),
        "{}",
        reply.body
    );
    assert_eq!(reply.header("x-order"), "rewrite script user");
    let expected = [
        "Map Remote",
        "No Caching",
        "Rewrite",
        "Script",
        "Breakpoint",
        "Throttle",
        "Rewrite",
        "Script",
        "Breakpoint",
    ];
    assert_eq!(applied(&proxy), expected);
}

#[tokio::test]
async fn sockets_can_be_mapped_to_another_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((io, _)) = listener.accept().await {
            let mut socket = tokio_tungstenite::accept_async(io).await.unwrap();
            while let Some(Ok(message)) = socket.next().await {
                if message.is_text() {
                    socket.send(message).await.unwrap();
                }
            }
        }
    });
    let origin = secure_origin("a").await;
    let nobody = free_port().await;
    let proxy = TestProxy::start(vec![origin.root]).await;
    use_rules(
        &proxy,
        json!([
            { "kind": "mapRemote", "match": { "url": "wss://localhost/live" }, "to": format!("http://{other}") },
            // Needs bodies, which a socket does not have.
            { "kind": "script", "match": { "url": "localhost" }, "source": "function onResponse(r) { r.status = 500 }" },
        ]),
    );
    for port in [origin.addr.port(), nobody] {
        let io = proxy.tls(port, &["http/1.1"]).await;
        let url = format!("wss://{HOST}:{port}/live");
        let connect = tokio_tungstenite::client_async(url, io);
        let (mut socket, _) = timeout(LIMIT, connect).await.unwrap().unwrap();
        socket.send(Message::text("hello")).await.unwrap();
        let echo = timeout(LIMIT, socket.next()).await.unwrap();
        assert_eq!(echo.unwrap().unwrap(), Message::text("hello"));
        socket.close(None).await.unwrap();
    }
    let messages = |event: &Event| matches!(event, Event::WebSocketMessage { id: Some(_), .. });
    assert_eq!(proxy.events().iter().filter(|e| messages(e)).count(), 4);
}

#[tokio::test]
async fn streams_and_huge_bodies_are_not_held_back() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        let request = read_head(&mut io).await;
        let kind = request.split(' ').nth(1).unwrap().trim_start_matches('/');
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n\r\ndata: 1\n\n");
        io.write_all(head.as_bytes()).await.unwrap();
        io.flush().await.unwrap();
        // Never ends on its own.
        let _ = io.read_u8().await;
    })
    .await;
    let big = secure_origin("a").await;
    let proxy = TestProxy::start(vec![root, big.root]).await;
    use_rules(
        &proxy,
        json!([
            { "kind": "script", "match": { "url": "localhost" }, "source":
              "function onRequest() {} function onResponse(r) { r.headers.set('X-Body', typeof r.body) }" },
        ]),
    );
    for kind in [
        "text/event-stream",
        "application/x-ndjson",
        "application/json;stream=watch",
    ] {
        let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
        let request = format!("GET /{kind} HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
        io.write_all(request.as_bytes()).await.unwrap();
        let head = timeout(LIMIT, read_head(&mut io)).await.unwrap();
        assert!(head.contains("X-Body: object"), "{head}");
        let mut event = [0; 7];
        timeout(LIMIT, io.read_exact(&mut event))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&event, b"data: 1");
    }

    let content = "x".repeat(17 * 1024 * 1024);
    let reply = ask(&proxy, big.addr.port(), "POST", "/", &content).await;
    assert!(reply.body.ends_with(&content));
    assert!(notes(&proxy)[0].contains("too large"));
}

#[tokio::test]
async fn plain_requests_of_other_apps_are_left_alone() {
    let origin = plain_origin("a").await;
    let proxy = TestProxy::start(vec![]).await;
    use_rules(
        &proxy,
        json!([
            { "kind": "mapLocal", "match": { "url": "a.invalid" }, "status": 418, "body": { "text": "" } },
            { "kind": "dns", "match": { "url": "a.invalid" }, "address": "127.0.0.1" },
        ]),
    );
    let url = format!("http://a.invalid:{}/x?y", origin.port());
    proxy.rejections.set_only(Some("Music".to_owned()));
    let reply = ask_plain(&proxy, &url).await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    let recorded = |event: &Event| !matches!(event, Event::ClientConnected { .. });
    assert!(!proxy.events().iter().any(recorded), "{:?}", proxy.events());

    let own = peekwire_engine::OutgoingRequest {
        method: "GET".into(),
        url: url.clone(),
        headers: vec![],
        body: Bytes::new(),
        http1_only: true,
    };
    let sending = proxy.handle.sender().prepare(own).unwrap();
    sending.run().await.unwrap();
    assert_eq!(applied(&proxy), ["DNS", "Map Local"]);

    proxy.rejections.set_only(None);
    let reply = ask_plain(&proxy, &url).await;
    assert!(reply.starts_with("HTTP/1.1 418"), "{reply}");
}
