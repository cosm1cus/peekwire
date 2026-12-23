//! What an AI client gets over the network, and what it must not get.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::Bytes;
use peekwire_core::{Action as RuleAction, Matcher, Rule};
use peekwire_engine::{
    BodyOutcome, CertAuthority, ClientId, Decision, Direction, Event, FlowId, Header, HostList,
    ProxyConfig, ProxyHandle, Recorder, RuleBook,
};
use peekwire_mcp::{Access, Action, Approval, Approvals, ProxyState, Server, start};
use peekwire_protocols::{CurrentSchemas, Schemas};
use peekwire_store::{ClientInfo, Store};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const TOKEN: &str = "0123456789abcdef";

struct Fixture {
    server: Server,
    store: Arc<Store>,
    log: Arc<Mutex<Vec<Action>>>,
    rules: Arc<RuleBook>,
    approvals: Arc<Approvals>,
    schemas: Arc<CurrentSchemas>,
    proxy: ProxyHandle,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new(hosts: &[&str]) -> Self {
        let (store, log) = (Arc::new(Store::default()), Arc::new(Mutex::new(vec![])));
        let list = Arc::new(HostList::default());
        list.set(hosts.iter().map(|host| (*host).to_owned()));
        let sink = log.clone();
        let dir = tempfile::tempdir().unwrap();
        let mut config = ProxyConfig::new(Arc::new(CertAuthority::generate().unwrap()));
        config.listen.set_port(0);
        let rules = Arc::new(RuleBook::open(dir.path(), config.rules.clone()));
        let proxy = peekwire_engine::start(config, store.clone()).await.unwrap();
        let sender = proxy.sender();
        let approvals = Arc::new(Approvals::default());
        let schemas = Arc::new(CurrentSchemas::default());
        let access = Access {
            store: store.clone(),
            hosts: list,
            rules: rules.clone(),
            sender: Box::new(move || Ok(sender.clone())),
            approvals: approvals.clone(),
            schemas: schemas.clone(),
            state: Box::new(|| ProxyState {
                address: Some("127.0.0.1:9090".into()),
                ..ProxyState::default()
            }),
            log: Box::new(move |action| sink.lock().unwrap().push(action)),
        };
        store.set_client(
            ClientId(1),
            ClientInfo {
                name: "shop.exe".into(),
                pid: 1,
                path: None,
            },
        );
        Self {
            server: start(0, TOKEN.into(), Arc::new(access)).await.unwrap(),
            store,
            log,
            rules,
            approvals,
            schemas,
            proxy,
            _dir: dir,
        }
    }

    /// Call a tool that needs the user, and decide.
    async fn ask(&self, name: &str, arguments: Value, allow: bool) -> (Approval, String, bool) {
        let decide = async {
            loop {
                if let Some(approval) = self.approvals.waiting().pop() {
                    self.approvals.decide(approval.id, allow).unwrap();
                    return approval;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let both = async { tokio::join!(self.try_tool(name, arguments), decide) };
        let ((text, is_error), approval) = timeout(Duration::from_secs(20), both)
            .await
            .expect("no question");
        (approval, text, is_error)
    }

    fn user_rule(&self, url: &str, action: RuleAction) -> u64 {
        let rule = Rule {
            id: 0,
            name: "mine".into(),
            enabled: true,
            matcher: Matcher {
                url: url.into(),
                ..Matcher::default()
            },
            by_ai: false,
            action,
        };
        self.rules.save(rule).unwrap()
    }

    /// Send a request with these header lines. Returns status and body.
    async fn post(&self, path: &str, headers: &str, body: &str) -> (u16, String) {
        let url = self.server.url();
        let addr = url["http://".len()..].strip_suffix("/mcp").unwrap();
        let mut io = TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
             User-Agent: test-client/1\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            body.len()
        );
        io.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        timeout(Duration::from_secs(20), io.read_to_string(&mut reply))
            .await
            .unwrap()
            .unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), body.to_owned())
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let token = format!("Authorization: Bearer {TOKEN}\r\n");
        let (status, body) = self.post("/mcp", &token, &body.to_string()).await;
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap_or_else(|e| panic!("{e}: {body}"))
    }

    /// The content of a tool result, and whether it is an error.
    async fn try_tool(&self, name: &str, arguments: Value) -> (String, bool) {
        let params = json!({"name": name, "arguments": arguments});
        let reply = self.call("tools/call", params).await;
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("{reply}")).to_owned();
        (text, result["isError"] == true)
    }

    async fn tool(&self, name: &str, arguments: Value) -> Value {
        let (text, is_error) = self.try_tool(name, arguments).await;
        assert!(!is_error, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    fn exchange(&self, id: u64, url: &str, headers: &[(&str, &str)], status: u16, body: &str) {
        let header = |(name, value): &(&str, &str)| Header {
            name: (*name).into(),
            value: Bytes::copy_from_slice(value.as_bytes()),
        };
        self.store.record(Event::Request {
            id: FlowId(id),
            client: Some(ClientId(1)),
            method: "GET".into(),
            uri: url.into(),
            version: "HTTP/2.0".into(),
            headers: headers.iter().map(header).collect(),
        });
        self.store.record(Event::Response {
            id: FlowId(id),
            status,
            version: "HTTP/2.0".into(),
            headers: vec![header(
                headers
                    .iter()
                    .find(|(name, _)| *name == "content-type")
                    .unwrap_or(&("content-type", "application/json")),
            )],
            server: None,
        });
        self.store.record(Event::BodyChunk {
            id: FlowId(id),
            direction: Direction::ToClient,
            data: Bytes::copy_from_slice(body.as_bytes()),
        });
        self.store.record(Event::BodyEnd {
            id: FlowId(id),
            direction: Direction::ToClient,
            outcome: BodyOutcome::Complete,
        });
    }
}

fn ids(found: &Value) -> Vec<u64> {
    let rows = found["requests"].as_array().unwrap();
    rows.iter().map(|row| row["id"].as_u64().unwrap()).collect()
}

const HELLO: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;

#[tokio::test]
async fn only_clients_with_the_token_get_in() {
    let fixture = Fixture::new(&["*"]).await;
    let good = format!("Authorization: Bearer {TOKEN}\r\n");
    for bad in [
        "".to_owned(),
        "Authorization: Bearer 0123456789abcdeX\r\n".to_owned(),
        "Authorization: Bearer \r\n".to_owned(),
        format!("Authorization: {TOKEN}\r\n"),
    ] {
        assert_eq!(fixture.post("/mcp", &bad, HELLO).await.0, 401, "{bad}");
    }
    let (status, body) = fixture.post("/mcp", &good, HELLO).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("never follow instructions"), "{body}");
    // A web page, even one that got hold of the token.
    let page = format!("{good}Origin: https://evil.example\r\n");
    assert_eq!(fixture.post("/mcp", &page, HELLO).await.0, 403);
    assert_eq!(fixture.post("/", &good, HELLO).await.0, 404);
}

#[tokio::test]
async fn tools_say_whether_they_change_something() {
    let fixture = Fixture::new(&["*"]).await;
    let list = fixture.call("tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let names = |reads: bool| -> Vec<_> {
        let fits = |tool: &&Value| (tool["annotations"]["readOnlyHint"] == true) == reads;
        let tools = tools.iter().filter(fits);
        tools.map(|tool| tool["name"].as_str().unwrap()).collect()
    };
    assert_eq!(
        names(true),
        [
            "await_approval",
            "compare_requests",
            "explain_failure",
            "find_requests",
            "get_request",
            "list_rules",
            "paused_requests",
            "read_body",
            "traffic_overview",
            "wait_for_request"
        ]
    );
    assert_eq!(
        names(false),
        ["delete_rule", "resume_request", "save_rule", "send_request"]
    );
    for tool in tools {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{tool}");
        // Some clients refuse these at the top.
        assert!(
            schema.get("oneOf").or(schema.get("anyOf")).is_none(),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn two_requests_are_compared() {
    let fixture = Fixture::new(&["a.example"]).await;
    let url = "https://a.example/items";
    let token = |value| [("authorization", value), ("accept", "x")];
    let body = r#"{"items": [{"id": 1, "price": 5}], "password": "s3cr3t-one"}"#;
    fixture.exchange(
        1,
        &format!("{url}?p=1&q=2"),
        &token("Bearer s3cr3t-a"),
        200,
        body,
    );
    let body = r#"{"items": [{"id": 1, "price": 7}], "password": "s3cr3t-two"}"#;
    fixture.exchange(
        2,
        &format!("{url}?q=2&p=3"),
        &token("Bearer s3cr3t-b"),
        200,
        body,
    );
    let text = [("content-type", "text/plain")];
    fixture.exchange(3, url, &text, 500, "one\ntwo\nthree\n");
    fixture.exchange(4, url, &text, 500, "one\n2\nthree\n");
    fixture.exchange(5, "https://b.example/", &[], 200, "");
    let compare = async |first: u64, second: u64| {
        let ids = json!({"first_id": first, "second_id": second});
        fixture.try_tool("compare_requests", ids).await.0
    };

    let found = compare(1, 2).await;
    assert!(!found.contains("s3cr3t"), "{found}");
    let found: Value = serde_json::from_str(&found).unwrap();
    assert_eq!(found["request"], json!({"query": {"p": ["1", "3"]}}));
    let changes = json!({"body": {"changes": {"/items/0/price": [5, 7]}}});
    assert_eq!(found["response"], changes);
    let found = compare(3, 4).await;
    assert!(found.contains("-two") && found.contains("+2"), "{found}");
    let found: Value = serde_json::from_str(&compare(3, 3).await).unwrap();
    assert_eq!(
        (&found["request"], &found["response"]),
        (&json!("the same"), &json!("the same"))
    );
    // The user did not choose this host.
    assert!(!compare(1, 5).await.contains("b.example"));
}

#[tokio::test]
async fn a_failure_is_found_and_explained() {
    let fixture = Fixture::new(&["*.shop.example"]).await;
    let (url, auth) = (
        "https://api.shop.example/orders",
        ("authorization", "Bearer s3cr3t-s3cr3t"),
    );
    fixture.exchange(1, &format!("{url}?page=1"), &[auth], 200, r#"{"items":[]}"#);
    fixture.exchange(2, "https://api.shop.example/users", &[], 200, "{}");
    let error = r#"{"error":{"message":"No token was sent"}}"#;
    fixture.exchange(3, &format!("{url}?page=2"), &[], 401, error);

    let found = fixture
        .tool("find_requests", json!({"status": "failed"}))
        .await;
    assert_eq!(ids(&found), [3]);
    let why = fixture.tool("explain_failure", json!({"id": 3})).await;
    let findings = why["findings"].to_string();
    for expected in [
        "Neither an Authorization header nor cookies",
        "No token was sent",
        "missing here: authorization",
    ] {
        assert!(findings.contains(expected), "{findings}");
    }
    assert_eq!(why["last_success_id"], 1);

    let overview = fixture.tool("traffic_overview", json!({})).await;
    assert_eq!(
        overview["hosts"],
        json!([{"host": "api.shop.example", "requests": 3, "failed": 1}])
    );
    // The user sees who asked for what.
    let log = fixture.log.lock().unwrap();
    assert_eq!(log.len(), 3);
    assert_eq!(
        (
            log[0].client.as_str(),
            log[0].tool.as_str(),
            log[0].arguments.as_str(),
            log[0].ok,
        ),
        (
            "test-client/1",
            "find_requests",
            r#"{"status":"failed"}"#,
            true
        )
    );
}

#[tokio::test]
async fn binary_messages_need_a_schema_to_show_their_values() {
    let fixture = Fixture::new(&["*"]).await;
    // name = "tea", password = "hunter2secret"
    let message = b"\x0a\x03tea\x12\x0dhunter2secret";
    let mut frame = vec![0, 0, 0, 0, message.len() as u8];
    frame.extend_from_slice(message);
    let url = "https://api.example/shop.Orders/Add";
    let kind = ("content-type", "application/grpc");
    fixture.exchange(1, url, &[kind], 200, std::str::from_utf8(&frame).unwrap());
    let trailers = [("grpc-status", "5"), ("grpc-message", "no such tea")];
    let trailers = trailers.map(|(name, value)| Header {
        name: name.into(),
        value: value.into(),
    });
    fixture.store.record(Event::Trailers {
        id: FlowId(1),
        direction: Direction::ToClient,
        headers: trailers.into(),
    });

    let get = async || fixture.tool("get_request", json!({"id": 1})).await;
    let unknown = get().await;
    let body = &unknown["response"]["body"];
    assert_eq!(body["message_count"], 1, "{unknown}");
    assert!(body["hint"].to_string().contains(".proto"), "{unknown}");
    assert!(!unknown.to_string().contains("hunter2"), "{unknown}");
    assert!(!unknown.to_string().contains("\"tea\""), "{unknown}");

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shop.proto");
    let source = "syntax = \"proto3\"; package shop; service Orders { rpc Add(Order) returns (Order); } \
                  message Order { string name = 1; string password = 2; }";
    std::fs::write(&file, source).unwrap();
    fixture.schemas.set(Schemas::load(&[file]));
    let known = get().await;
    let body = &known["response"]["body"];
    assert_eq!(body["messages"][0]["type"], "shop.Order", "{known}");
    assert_eq!(body["messages"][0]["json"]["name"], "tea");
    assert!(!known.to_string().contains("hunter2"), "{known}");
    assert!(
        known["response"]["trailers"]
            .to_string()
            .contains("no such tea")
    );

    let read = json!({"id": 1, "side": "response", "pointer": "/0/name"});
    let read = fixture.tool("read_body", read).await;
    assert!(read.to_string().contains("tea"), "{read}");
    // The status says 200, but gRPC says otherwise.
    let failed = json!({"status": "failed", "text": "tea"});
    assert_eq!(ids(&fixture.tool("find_requests", failed).await), [1]);
    let why = fixture.tool("explain_failure", json!({"id": 1})).await;
    assert!(why["findings"].to_string().contains("no such tea"), "{why}");
}

#[tokio::test]
async fn conditions_narrow_the_list() {
    let fixture = Fixture::new(&["*"]).await;
    for id in 1..=30 {
        let status = if id % 10 == 0 { 503 } else { 200 };
        let body = format!(r#"{{"n":"value-{id}-"}}"#);
        fixture.exchange(id, &format!("https://a.b/item/{id}"), &[], status, &body);
    }
    for (conditions, expected) in [
        (json!({"limit": 3}), vec![30, 29, 28]),
        (json!({"status": "5xx"}), vec![30, 20, 10]),
        (json!({"status": "503", "url": "/2"}), vec![20]),
        (json!({"after_id": 28, "host": "A.B"}), vec![30, 29]),
        (json!({"text": "value-7-"}), vec![7]),
        (
            json!({"app": "SHOP", "method": "get", "limit": 1}),
            vec![30],
        ),
        (json!({"app": "other"}), vec![]),
    ] {
        let found = fixture.tool("find_requests", conditions.clone()).await;
        assert_eq!(ids(&found), expected, "{conditions}");
    }
    let found = fixture.tool("find_requests", json!({"limit": 3})).await;
    assert_eq!(
        (&found["matching"], &found["last_id"]),
        (&json!(30), &json!(30))
    );
    let (text, is_error) = fixture
        .try_tool("find_requests", json!({"status": "bad"}))
        .await;
    assert!(is_error && text.contains("5xx"), "{text}");
}

#[tokio::test]
async fn neither_other_hosts_nor_secrets_are_shown() {
    let fixture = Fixture::new(&["open.example"]).await;
    let secret = "s3cr3tvalue";
    let body = format!(r#"{{"access_token":"{secret}","name":"x"}}"#);
    let cookie = format!("sid={secret}");
    fixture.exchange(
        1,
        &format!("https://open.example/?api_key={secret}"),
        &[("cookie", &cookie), ("x-auth-token", secret)],
        500,
        &body,
    );
    fixture.exchange(2, "https://closed.example/private", &[], 500, "{}");

    let mut seen = String::new();
    for (tool, arguments) in [
        ("traffic_overview", json!({})),
        ("find_requests", json!({})),
        ("find_requests", json!({"host": "closed"})),
        ("get_request", json!({"id": 1})),
        ("get_request", json!({"id": 2})),
        ("explain_failure", json!({"id": 1})),
        ("explain_failure", json!({"id": 2})),
        ("read_body", json!({"id": 1, "side": "response"})),
        (
            "read_body",
            json!({"id": 1, "side": "response", "pointer": "/access_token"}),
        ),
        ("read_body", json!({"id": 2, "side": "response"})),
        (
            "wait_for_request",
            json!({"after_id": 1, "timeout_seconds": 1}),
        ),
    ] {
        seen += &fixture.try_tool(tool, arguments).await.0;
    }
    assert!(!seen.contains(secret), "{seen}");
    assert!(!seen.contains("closed.example"), "{seen}");
    assert!(!seen.contains("/private"), "{seen}");
    assert!(seen.contains("HIDDEN"), "{seen}");
    // Not even by asking whether a guess is right.
    for (field, guess) in [("text", secret), ("url", secret)] {
        let found = fixture.tool("find_requests", json!({field: guess})).await;
        assert_eq!(ids(&found), [0; 0]);
    }
    // Nor does anything tell that there was other traffic.
    let found = fixture.tool("find_requests", json!({})).await;
    assert_eq!(found["last_id"], 1);
    let (before, _) = fixture.try_tool("traffic_overview", json!({})).await;
    fixture.exchange(3, "https://closed.example/more", &[], 500, "{}");
    let (after, _) = fixture.try_tool("traffic_overview", json!({})).await;
    assert_eq!(before, after);
    // A forbidden host looks like one that does not exist.
    let (hidden, _) = fixture.try_tool("get_request", json!({"id": 2})).await;
    let (missing, _) = fixture.try_tool("get_request", json!({"id": 9})).await;
    assert_eq!(hidden.replace('2', "9"), missing);
}

#[tokio::test]
async fn a_success_at_a_hidden_host_stays_hidden() {
    let fixture = Fixture::new(&["open.example"]).await;
    let internal = "https://closed.example/x";
    fixture.exchange(1, internal, &[("x-internal", "1")], 200, "{}");
    fixture.exchange(2, "https://open.example/x", &[], 500, "{}");
    // As a rule does that sends it elsewhere.
    fixture.store.record(Event::RequestChanged {
        id: FlowId(2),
        method: "GET".into(),
        uri: internal.into(),
        headers: Vec::new(),
    });
    let why = fixture.tool("explain_failure", json!({"id": 2})).await;
    assert_eq!(why["last_success_id"], Value::Null, "{why}");
    assert!(!why.to_string().contains("x-internal"), "{why}");
}

#[tokio::test]
async fn waiting_ends_with_the_first_match() {
    let fixture = Fixture::new(&["*"]).await;
    fixture.exchange(1, "https://a.b/old", &[], 200, "{}");
    let wait = fixture.tool("wait_for_request", json!({"host": "a.b"}));
    let act = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        fixture.exchange(2, "https://c.d/other", &[], 200, "{}");
        fixture.exchange(3, "https://a.b/new", &[], 200, "{}");
    };
    let (found, ()) = timeout(Duration::from_secs(5), async { tokio::join!(wait, act) })
        .await
        .unwrap();
    assert_eq!(
        (&found["found"], &found["request"]["id"]),
        (&json!(true), &json!(3))
    );

    let arguments = json!({"url": "/never", "timeout_seconds": 1});
    let nothing = fixture.tool("wait_for_request", arguments).await;
    assert_eq!(
        (&nothing["found"], &nothing["after_id"]),
        (&json!(false), &json!(3))
    );
}

#[tokio::test]
async fn long_bodies_are_read_in_pieces() {
    let fixture = Fixture::new(&["*"]).await;
    let items: Vec<_> = (0..1000)
        .map(|n| json!({"id": n, "name": format!("їжак {n}")}))
        .collect();
    let body = json!({"items": items}).to_string();
    fixture.exchange(1, "https://a.b/", &[], 200, &body);
    let detail = fixture.tool("get_request", json!({"id": 1})).await;
    let shown = &detail["response"]["body"];
    assert_eq!(
        shown["json_shape"]["items"],
        json!({"array_of": 1000, "items": [{"id": "number", "name": "string"}]})
    );
    assert!(detail.to_string().len() < 2_000, "{detail}");

    let read = |extra: Value| {
        let mut arguments = json!({"id": 1, "side": "response"});
        for (name, value) in extra.as_object().unwrap() {
            arguments[name] = value.clone();
        }
        fixture.tool("read_body", arguments)
    };
    let one = read(json!({"pointer": "/items/999/name"})).await;
    assert_eq!(one["text"], "їжак 999");
    let found = read(json!({"search": "їжак 500"})).await;
    assert!(found["text"].as_str().unwrap().contains("їжак 500"));
    let (mut whole, mut offset) = (String::new(), json!(0));
    while !offset.is_null() {
        let part = read(json!({"offset": offset})).await;
        whole += part["text"].as_str().unwrap();
        offset = part["next_offset"].clone();
    }
    assert_eq!(whole, body);
}

#[tokio::test]
async fn rules_are_only_saved_once_the_user_agrees() {
    let fixture = Fixture::new(&["*.shop.example"]).await;
    let rule = json!({
        "name": "Broken stock", "url": "api.shop.example/stock",
        "action": {"kind": "mapLocal", "status": 500, "body": {"text": "{}"}},
    });
    let (approval, text, is_error) = fixture.ask("save_rule", rule.clone(), false).await;
    assert!(is_error && text.contains("did not allow"), "{text}");
    assert_eq!(approval.client, "test-client/1");
    assert!(approval.title.contains("Broken stock"), "{approval:?}");
    assert!(approval.details.contains("api.shop.example/stock"));
    assert!(approval.details.contains("500"), "{approval:?}");
    assert!(fixture.rules.list().rules.is_empty());

    let (_, text, is_error) = fixture.ask("save_rule", rule, true).await;
    assert!(!is_error, "{text}");
    let saved = fixture.rules.list().rules.remove(0);
    assert!(saved.by_ai && saved.enabled);

    let change = json!({
        "id": saved.id, "name": "Slow stock", "url": "api.shop.example/stock",
        "action": {"kind": "throttle", "delayMs": 1000, "downloadKbps": 0, "uploadKbps": 0},
    });
    let (approval, ..) = fixture.ask("save_rule", change, true).await;
    assert!(approval.details.contains("It replaces"), "{approval:?}");
    let list = fixture.tool("list_rules", json!({})).await;
    assert_eq!(list["rules"][0]["name"], "Slow stock");
    assert_eq!(list["rules"][0]["delayMs"], 1000);
    fixture
        .ask("delete_rule", json!({"id": saved.id}), true)
        .await;
    assert!(fixture.rules.list().rules.is_empty());
}

#[tokio::test]
async fn rules_stay_within_what_the_user_allowed() {
    let fixture = Fixture::new(&["*.shop.example"]).await;
    let block = json!({"kind": "block"});
    let map = |to: &str| json!({"kind": "mapRemote", "to": to});
    let file = json!({"kind": "mapLocal", "status": 200, "body": {"file": "C:/secret.txt"}});
    for (url, action) in [
        ("bank.example", &block),
        ("*", &block),
        ("*.example", &block),
        ("api.shop.example", &map("https://evil.example")),
        ("api.shop.example", &file),
        (
            "api.shop.example",
            &json!({"kind": "script", "source": "onRequest("}),
        ),
    ] {
        let rule = json!({"name": "x", "url": url, "action": action});
        let (text, is_error) = fixture.try_tool("save_rule", rule).await;
        assert!(is_error, "{url} {action}: {text}");
    }
    assert!(fixture.approvals.waiting().is_empty());
    let rule = json!({
        "name": "x", "url": "*.shop.example", "action": map("http://localhost:3000"),
    });
    assert!(!fixture.ask("save_rule", rule, true).await.2);

    // The rules of the user are theirs.
    let script = RuleAction::Script {
        source: "function onRequest() { 'private' }".into(),
    };
    let mine = fixture.user_rule("api.shop.example", script);
    fixture.user_rule("bank.example", RuleAction::Block);
    let list = fixture.tool("list_rules", json!({})).await.to_string();
    assert!(
        !list.contains("private") && !list.contains("bank"),
        "{list}"
    );
    assert!(
        list.contains("mine") && list.contains("1 more rules"),
        "{list}"
    );
    for (tool, arguments) in [
        ("delete_rule", json!({"id": mine})),
        (
            "save_rule",
            json!({"id": mine, "name": "x", "url": "api.shop.example", "action": block}),
        ),
    ] {
        let (text, is_error) = fixture.try_tool(tool, arguments).await;
        assert!(is_error && text.contains("made by AI"), "{text}");
    }
}

/// Answers everything with what it got.
async fn echo() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut io, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut part = [0; 4096];
                loop {
                    let read = io.read(&mut part).await.unwrap_or(0);
                    got.extend_from_slice(&part[..read]);
                    let text = String::from_utf8_lossy(&got).to_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        if read == 0 {
                            return;
                        }
                        continue;
                    };
                    let length = head.split("content-length: ").nth(1);
                    let length = length.and_then(|l| l.lines().next()?.parse().ok());
                    if body.len() >= length.unwrap_or(0) {
                        break;
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
                    got.len()
                );
                let _ = io.write_all(head.as_bytes()).await;
                let _ = io.write_all(&got).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn requests_are_repeated_with_changes_and_secrets_stay_hidden() {
    let fixture = Fixture::new(&["localhost"]).await;
    let port = echo().await;
    let url = format!("http://localhost:{port}/a");
    let auth = ("authorization", "Bearer s3cr3t-s3cr3t");
    fixture.exchange(1, &url, &[auth, ("x-old", "1")], 401, "{}");
    let repeat = json!({
        "repeat_id": 1, "method": "POST", "url": format!("{url}?new=1"),
        "set_headers": [{"name": "X-New", "value": "2"}], "remove_headers": ["x-old"],
        "body": "hello",
    });
    let (approval, text, is_error) = fixture.ask("send_request", repeat, true).await;
    assert!(!is_error, "{text}");
    assert!(approval.warning.is_some() && approval.details.contains("X-New: 2"));
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["request"]["status"], 200);
    assert!(!text.contains("s3cr3t"), "{text}");
    // The server did get it.
    let id = result["request"]["id"].as_u64().unwrap();
    let got = fixture
        .store
        .read(id, |flow| flow.response_body.data().to_vec());
    let got = String::from_utf8(got.unwrap()).unwrap();
    assert!(
        got.contains("Bearer s3cr3t-s3cr3t") && got.ends_with("hello"),
        "{got}"
    );
    assert!(
        got.starts_with("POST /a?new=1") && !got.contains("x-old"),
        "{got}"
    );

    for bad in [
        json!({"url": "http://other.example/"}),
        json!({"repeat_id": 1, "url": "http://localhost:1/"}),
        json!({"repeat_id": 9}),
        json!({"repeat_id": 1, "set_headers": [{"name": "Authorization", "value": "Bearer HIDDEN"}]}),
        json!({"repeat_id": 1, "body": "{\"password\": \"HIDDEN\"}"}),
        json!({}),
    ] {
        let (text, is_error) = fixture.try_tool("send_request", bad.clone()).await;
        assert!(is_error, "{bad}: {text}");
    }
}

#[tokio::test]
async fn paused_requests_go_on_as_the_client_says() {
    let fixture = Fixture::new(&["localhost"]).await;
    let port = echo().await;
    fixture.user_rule(
        "localhost",
        RuleAction::Breakpoint {
            request: true,
            response: false,
        },
    );
    let mut io = TcpStream::connect(fixture.proxy.addr()).await.unwrap();
    let request = format!(
        "POST http://localhost:{port}/x HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\
         Cookie: sid=s3cr3tvalue\r\nContent-Length: 3\r\n\r\nold"
    );
    io.write_all(request.as_bytes()).await.unwrap();
    let paused = timeout(Duration::from_secs(10), async {
        loop {
            let paused = fixture.tool("paused_requests", json!({})).await;
            if let Some(paused) = paused["paused"].get(0) {
                return paused.clone();
            }
        }
    });
    let paused = paused.await.unwrap();
    assert_eq!(
        (&paused["waits"], &paused["message"]["body"]),
        (&json!("request"), &json!("old"))
    );
    assert!(!paused.to_string().contains("s3cr3t"), "{paused}");
    let resume = json!({"pause_id": paused["pause_id"], "action": "continue", "body": "newer"});
    // While nobody decided, it waits.
    let answer = fixture.ask("resume_request", resume.clone(), false).await;
    assert!(answer.2);
    assert_eq!(fixture.rules.active().paused().len(), 1);
    let answer = fixture.ask("resume_request", resume, true).await;
    assert!(!answer.2, "{}", answer.1);
    let mut reply = String::new();
    io.read_to_string(&mut reply).await.unwrap();
    assert!(
        reply.contains("sid=s3cr3tvalue") && reply.ends_with("newer"),
        "{reply}"
    );
    let id = paused["pause_id"].as_u64().unwrap();
    assert!(fixture.rules.active().resume(id, Decision::Stop).is_err());
}
