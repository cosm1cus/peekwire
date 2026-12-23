//! The M0 acceptance criteria, checked over real sockets.

mod support;

use std::{convert::Infallible, time::Duration};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt, stream};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{Request, Response, body::Frame, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use peekwire_engine::{
    BodyOutcome, ClientId, Direction, Event, Header, Opened, OutgoingRequest, Payload, ServerUse,
    TlsSide, TunnelReason,
};
use rustls::RootCertStore;
use support::{HOST, TestProxy, read_head, tls_origin};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;

const LIMIT: Duration = Duration::from_secs(10);

/// Mixed case, unusual order, a repeated name split by another header.
const REQUEST_HEADERS: &str =
    "X-Zebra: 1\r\naccept: */*\r\nX-aLPHA: 2\r\nUser-Agent: Test\r\nx-zebra: 3\r\n";
const RESPONSE_HEADERS: &str =
    "X-Second: b\r\nServer: Origin\r\nx-first: a\r\nCONTENT-length: 2\r\nX-Second: c\r\n";

fn lines(headers: &[Header]) -> String {
    headers
        .iter()
        .map(|h| format!("{}: {}\r\n", h.name, String::from_utf8_lossy(&h.value)))
        .collect()
}

fn recorded_request(event: &Event) -> Option<(String, String, Vec<Header>)> {
    match event {
        Event::Request {
            uri,
            version,
            headers,
            ..
        } => Some((uri.clone(), version.clone(), headers.clone())),
        _ => None,
    }
}

/// Waits until both bodies of the first exchange ended: request, response.
async fn body_ends(proxy: &TestProxy) -> (BodyOutcome, BodyOutcome) {
    let end = |wanted| {
        proxy.wait_for(move |event| match event {
            Event::BodyEnd {
                direction, outcome, ..
            } if *direction == wanted => Some(*outcome),
            _ => None,
        })
    };
    (
        end(Direction::ToServer).await,
        end(Direction::ToClient).await,
    )
}

const COMPLETE: (BodyOutcome, BodyOutcome) = (BodyOutcome::Complete, BodyOutcome::Complete);

#[tokio::test]
async fn https_http1_headers_keep_their_order_and_case() {
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let (origin, root) = tls_origin(&["http/1.1"], move |mut io| {
        let seen = seen_tx.clone();
        async move {
            seen.send(read_head(&mut io).await).unwrap();
            let response = format!("HTTP/1.1 200 OK\r\n{RESPONSE_HEADERS}\r\nhi");
            io.write_all(response.as_bytes()).await.unwrap();
            io.flush().await.unwrap();
            let _ = io.read_u8().await;
        }
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let port = origin.port();

    let mut io = proxy.tls(port, &["http/1.1"]).await;
    let request = format!("GET /a?b=C HTTP/1.1\r\nHost: {HOST}:{port}\r\n{REQUEST_HEADERS}\r\n");
    io.write_all(request.as_bytes()).await.unwrap();

    let response = timeout(LIMIT, read_head(&mut io)).await.unwrap();
    assert_eq!(
        response,
        format!("HTTP/1.1 200 OK\r\n{RESPONSE_HEADERS}\r\n")
    );
    assert_eq!(seen_rx.recv().await.unwrap(), request);

    let (uri, version, headers) = proxy.wait_for(recorded_request).await;
    assert_eq!(uri, format!("https://{HOST}:{port}/a?b=C"));
    assert_eq!(version, "HTTP/1.1");
    assert_eq!(
        lines(&headers),
        format!("Host: {HOST}:{port}\r\n{REQUEST_HEADERS}")
    );
    // The connection stays open, so only the content length tells the end.
    assert_eq!(body_ends(&proxy).await, COMPLETE);
}

#[tokio::test]
async fn plain_http_headers_keep_their_order_and_case() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = tokio::spawn(async move {
        let (mut io, _) = listener.accept().await.unwrap();
        let head = read_head(&mut io).await;
        let response = format!("HTTP/1.1 200 OK\r\n{RESPONSE_HEADERS}\r\nhi");
        io.write_all(response.as_bytes()).await.unwrap();
        head
    });
    let proxy = TestProxy::start(vec![]).await;

    let mut io = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let headers = format!("Host: 127.0.0.1:{port}\r\n{REQUEST_HEADERS}");
    let request = format!("GET http://127.0.0.1:{port}/a?b=C HTTP/1.1\r\n{headers}\r\n");
    io.write_all(request.as_bytes()).await.unwrap();

    let response = timeout(LIMIT, read_head(&mut io)).await.unwrap();
    assert!(response.contains(RESPONSE_HEADERS), "{response}");
    assert_eq!(
        origin.await.unwrap(),
        format!("GET /a?b=C HTTP/1.1\r\n{headers}\r\n")
    );
    let (uri, ..) = proxy.wait_for(recorded_request).await;
    assert_eq!(uri, format!("http://127.0.0.1:{port}/a?b=C"));
    assert_eq!(body_ends(&proxy).await, COMPLETE);
}

#[tokio::test]
async fn http2_is_used_on_both_sides() {
    let (origin, root) = tls_origin(&["h2", "http/1.1"], |io| async move {
        let service = service_fn(|req: Request<hyper::body::Incoming>| async move {
            let version = format!("{:?}", req.version());
            let body = req.into_body().collect().await.unwrap().to_bytes();
            let reply = [version.as_bytes(), b" ", &body].concat();
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(reply))))
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(io), service)
            .await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;

    let io = proxy.tls(origin.port(), &["h2", "http/1.1"]).await;
    assert_eq!(io.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    let (mut sender, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(io))
            .await
            .unwrap();
    tokio::spawn(conn);

    // Several streams at once on one connection.
    let replies = (0..20).map(|i| {
        let request = Request::post(format!("https://{HOST}:{}/{i}", origin.port()))
            .body(Full::new(Bytes::from(format!("body {i}"))))
            .unwrap();
        let reply = sender.send_request(request);
        async move {
            let body = reply.await.unwrap().into_body().collect().await.unwrap();
            assert_eq!(body.to_bytes(), format!("HTTP/2.0 body {i}"));
        }
    });
    timeout(LIMIT, futures_util::future::join_all(replies))
        .await
        .unwrap();

    let requests: Vec<_> = proxy.events().iter().filter_map(recorded_request).collect();
    assert_eq!(requests.len(), 20);
    let base = format!("https://{HOST}:{}/", origin.port());
    for (uri, version, _) in &requests {
        assert!(uri.starts_with(&base), "{uri}");
        assert_eq!(version, "HTTP/2.0");
    }
}

#[tokio::test]
async fn client_is_not_offered_http2_if_the_server_lacks_it() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        let _ = io.read_u8().await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let io = proxy.tls(origin.port(), &["h2", "http/1.1"]).await;
    assert_eq!(io.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
}

#[tokio::test]
async fn secure_websocket_messages_pass_and_are_recorded() {
    let (origin, root) = tls_origin(&["http/1.1"], |io| async move {
        let mut socket = tokio_tungstenite::accept_async(io).await.unwrap();
        while let Some(Ok(message)) = socket.next().await {
            if message.is_text() || message.is_binary() {
                socket.send(message).await.unwrap();
            }
        }
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;

    let io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let url = format!("wss://{HOST}:{}/chat", origin.port());
    let (mut socket, _) = tokio_tungstenite::client_async(url, io).await.unwrap();
    let sent = [
        Message::text("привіт"),
        Message::binary(vec![0u8, 159, 146]),
    ];
    for message in &sent {
        socket.send(message.clone()).await.unwrap();
        let echo = timeout(LIMIT, socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(&echo, message);
    }

    let recorded: Vec<_> = proxy
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Event::WebSocketMessage {
                id,
                direction,
                payload,
            } => Some((id, direction, payload)),
            _ => None,
        })
        .collect();
    let id = proxy
        .wait_for(|event| match event {
            Event::Request { id, .. } => Some(*id),
            _ => None,
        })
        .await;
    let text = Payload::Text("привіт".into());
    let binary = Payload::Binary(Bytes::from_static(&[0, 159, 146]));
    assert_eq!(
        recorded,
        [
            (Some(id), Direction::ToServer, text.clone()),
            (Some(id), Direction::ToClient, text),
            (Some(id), Direction::ToServer, binary.clone()),
            (Some(id), Direction::ToClient, binary),
        ]
    );

    let is_closed = |event: &Event| matches!(event, Event::WebSocketClosed { .. });
    assert!(!proxy.events().iter().any(is_closed));
    socket.close(None).await.unwrap();
    drop(socket);
    let closed = proxy
        .wait_for(|event| match event {
            Event::WebSocketClosed { id } => Some(*id),
            _ => None,
        })
        .await;
    assert_eq!(closed, id);
}

/// Browsers open a tunnel for `ws://` as well.
#[tokio::test]
async fn plain_websocket_messages_are_recorded() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (io, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(io).await.unwrap();
        while socket.next().await.is_some() {}
    });
    let proxy = TestProxy::start(vec![]).await;
    let mut io = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let request = format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let head = timeout(LIMIT, read_head(&mut io)).await.unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let url = format!("ws://127.0.0.1:{port}/chat");
    let (mut socket, _) = tokio_tungstenite::client_async(&url, io).await.unwrap();
    socket.send(Message::text("hello")).await.unwrap();
    let payload = proxy
        .wait_for(|event| match event {
            Event::WebSocketMessage { payload, .. } => Some(payload.clone()),
            _ => None,
        })
        .await;
    assert_eq!(payload, Payload::Text("hello".into()));
    let (uri, ..) = proxy.wait_for(recorded_request).await;
    assert_eq!(uri, format!("http://127.0.0.1:{port}/chat"));
}

/// The origin sends the second half only after the client confirms the first,
/// so a proxy that collects the whole body would never finish.
#[tokio::test]
async fn response_bodies_are_streamed() {
    let (ack_tx, ack_rx) = mpsc::channel::<()>(1);
    let ack_rx = std::sync::Arc::new(tokio::sync::Mutex::new(ack_rx));
    let (origin, root) = tls_origin(&["http/1.1"], move |mut io| {
        let ack = ack_rx.clone();
        async move {
            read_head(&mut io).await;
            io.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nfirst")
                .await
                .unwrap();
            io.flush().await.unwrap();
            ack.lock().await.recv().await;
            io.write_all(b"later").await.unwrap();
            io.flush().await.unwrap();
        }
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;

    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    read_head(&mut io).await;
    let mut half = [0; 5];
    timeout(LIMIT, io.read_exact(&mut half))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&half, b"first");
    ack_tx.send(()).await.unwrap();
    timeout(LIMIT, io.read_exact(&mut half))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&half, b"later");
}

#[tokio::test]
async fn large_uploads_arrive_whole() {
    const CHUNK: usize = 64 * 1024;
    const CHUNKS: usize = 1024; // 64 MiB
    let (origin, root) = tls_origin(&["http/1.1"], |io| async move {
        let service = service_fn(|req: Request<hyper::body::Incoming>| async move {
            let mut body = req.into_body();
            let mut total = 0;
            while let Some(frame) = body.frame().await {
                total += frame.unwrap().into_data().unwrap().len();
            }
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(total.to_string()))))
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(io), service)
            .await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;

    let io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .unwrap();
    tokio::spawn(conn);
    let chunks = stream::iter(
        (0..CHUNKS).map(|_| Ok::<_, Infallible>(Frame::data(Bytes::from_static(&[7; CHUNK])))),
    );
    let request = Request::post("/")
        .header("host", HOST)
        .body(StreamBody::new(chunks))
        .unwrap();
    let response = timeout(Duration::from_secs(60), sender.send_request(request))
        .await
        .unwrap()
        .unwrap();
    let total = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(total, (CHUNK * CHUNKS).to_string());

    let outcome = proxy
        .wait_for(|event| match event {
            Event::BodyEnd {
                direction: Direction::ToServer,
                outcome,
                ..
            } => Some(*outcome),
            _ => None,
        })
        .await;
    assert_eq!(outcome, BodyOutcome::Complete);
    let recorded: usize = proxy
        .events()
        .iter()
        .map(|event| match event {
            Event::BodyChunk {
                direction: Direction::ToServer,
                data,
                ..
            } => data.len(),
            _ => 0,
        })
        .sum();
    assert_eq!(recorded, CHUNK * CHUNKS);
}

#[tokio::test]
async fn untrusted_server_certificates_are_refused_and_reported() {
    let (origin, _untrusted) = tls_origin(&["http/1.1"], |_| async {}).await;
    let proxy = TestProxy::start(vec![]).await;
    assert!(
        proxy
            .try_tls(origin.port(), &["http/1.1"], RootCertStore::empty())
            .await
            .is_err()
    );
    let (host, side) = proxy.wait_for(tls_failure).await;
    assert_eq!((host.as_str(), side), (HOST, TlsSide::Server));
}

#[tokio::test]
async fn clients_that_reject_our_certificate_are_reported() {
    let (origin, root) = tls_origin(&["http/1.1"], |_| async {}).await;
    let proxy = TestProxy::start(vec![root]).await;
    assert!(
        proxy
            .try_tls(origin.port(), &["http/1.1"], RootCertStore::empty())
            .await
            .is_err()
    );
    let (host, side) = proxy.wait_for(tls_failure).await;
    assert_eq!((host.as_str(), side), (HOST, TlsSide::Client));
}

fn tls_failure(event: &Event) -> Option<(String, TlsSide)> {
    match event {
        Event::TlsFailed { target, side, .. } => Some((target.host.clone(), *side)),
        _ => None,
    }
}

#[tokio::test]
async fn tunnels_that_are_not_http_pass_through() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut io, _) = listener.accept().await.unwrap();
        let mut data = [0; 8];
        io.read_exact(&mut data).await.unwrap();
        data.reverse();
        io.write_all(&data).await.unwrap();
    });
    let proxy = TestProxy::start(vec![]).await;
    let mut io = proxy.tunnel(port).await;
    io.write_all(&[1, 2, 3, 4, 5, 6, 7, 8]).await.unwrap();
    let mut reply = [0; 8];
    timeout(LIMIT, io.read_exact(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, [8, 7, 6, 5, 4, 3, 2, 1]);
}

#[tokio::test]
async fn shutdown_frees_the_port() {
    let proxy = TestProxy::start(vec![]).await;
    let addr = proxy.handle.addr();
    timeout(LIMIT, proxy.handle.shutdown()).await.unwrap();
    TcpListener::bind(addr).await.unwrap();
}

fn server_use(event: &Event) -> Option<ServerUse> {
    match event {
        Event::Response { server, .. } => server.clone(),
        _ => None,
    }
}

#[tokio::test]
async fn exchanges_carry_their_client_and_server_connection() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        for _ in 0..2 {
            read_head(&mut io).await;
            io.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
            io.flush().await.unwrap();
        }
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let client_addr = io.get_ref().0.local_addr().unwrap();
    for _ in 0..2 {
        let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
        io.write_all(request.as_bytes()).await.unwrap();
        timeout(LIMIT, read_head(&mut io)).await.unwrap();
    }

    let connected = proxy
        .wait_for(|event| match event {
            Event::ClientConnected { client, addr, .. } if *addr == client_addr => Some(*client),
            _ => None,
        })
        .await;
    let clients: Vec<_> = proxy
        .events()
        .iter()
        .filter_map(|event| match event {
            Event::Request { client, .. } => Some(*client),
            _ => None,
        })
        .collect();
    assert_eq!(clients, [Some(connected); 2]);

    let uses: Vec<_> = proxy.events().iter().filter_map(server_use).collect();
    let [first, second] = uses.as_slice() else {
        panic!("{uses:?}");
    };
    assert_eq!(
        (first.opened, second.opened),
        (Opened::Before, Opened::Earlier)
    );
    assert_eq!(first.connection, second.connection);
    assert_eq!(first.connection.address.unwrap().port(), origin.port());
    let tls = first.connection.tls.as_ref().unwrap();
    assert_eq!(tls.version, "TLSv1.3");
    assert!(tls.cipher.starts_with("TLS13_"), "{}", tls.cipher);
}

#[tokio::test]
async fn plain_requests_carry_their_server_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut io, _) = listener.accept().await.unwrap();
        read_head(&mut io).await;
        io.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
    });
    let proxy = TestProxy::start(vec![]).await;
    let mut io = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let request = format!("GET http://{origin}/ HTTP/1.1\r\nHost: {origin}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    timeout(LIMIT, read_head(&mut io)).await.unwrap();

    let used = proxy.wait_for(server_use).await;
    assert_eq!(used.opened, Opened::During);
    assert_eq!(used.connection.address, Some(origin));
    assert_eq!(used.connection.dns, None);
    assert_eq!(used.connection.tls, None);
}

#[tokio::test]
async fn other_apps_are_left_alone_if_one_was_chosen() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        io.write_all(b"secret").await.unwrap();
        io.shutdown().await.unwrap();
    })
    .await;
    // The proxy trusts nothing, so intercepting would fail.
    let proxy = TestProxy::start(vec![]).await;
    proxy.rejections.set_only(Some("Music".to_owned()));
    let mut only_origin = RootCertStore::empty();
    only_origin.add(root).unwrap();
    let mut io = proxy
        .try_tls(origin.port(), &["http/1.1"], only_origin)
        .await
        .unwrap();
    let mut content = String::new();
    timeout(LIMIT, io.read_to_string(&mut content))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(content, "secret");
    let reason = proxy
        .wait_for(|event| match event {
            Event::TunnelOpened { reason, .. } => Some(*reason),
            _ => None,
        })
        .await;
    assert_eq!(reason, TunnelReason::OtherApp);
}

#[tokio::test]
async fn bypassed_hosts_keep_their_own_certificate() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        io.write_all(b"secret").await.unwrap();
        io.shutdown().await.unwrap();
    })
    .await;
    // The proxy trusts nothing, so intercepting would fail.
    let proxy = TestProxy::start(vec![]).await;
    proxy.bypass.set([HOST.to_owned()]);
    let mut only_origin = RootCertStore::empty();
    only_origin.add(root).unwrap();
    let mut io = proxy
        .try_tls(origin.port(), &["http/1.1"], only_origin)
        .await
        .unwrap();
    let mut content = String::new();
    timeout(LIMIT, io.read_to_string(&mut content))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(content, "secret");
    drop(io);

    let (id, host, reason) = proxy
        .wait_for(|event| match event {
            Event::TunnelOpened {
                id, target, reason, ..
            } => Some((*id, target.host.clone(), *reason)),
            _ => None,
        })
        .await;
    assert_eq!((host.as_str(), reason), (HOST, TunnelReason::Bypassed));
    let received = proxy
        .wait_for(|event| match event {
            Event::TunnelClosed {
                id: closed,
                to_client,
                ..
            } if *closed == id => Some(*to_client),
            _ => None,
        })
        .await;
    assert!(received > 6);
}

#[tokio::test]
async fn a_response_that_breaks_off_is_not_complete() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        read_head(&mut io).await;
        io.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npart")
            .await
            .unwrap();
        io.shutdown().await.unwrap();
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let (request, response) = body_ends(&proxy).await;
    assert_eq!(request, BodyOutcome::Complete);
    assert_ne!(response, BodyOutcome::Complete);
}

/// Some applications check the certificate only after the handshake and leave
/// without a word. That must be tellable from a tunnel with content.
#[tokio::test]
async fn connections_closed_without_a_request_are_reported_as_empty() {
    let (origin, root) = tls_origin(&["http/1.1"], |_| async {}).await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    io.shutdown().await.unwrap();
    drop(io);
    let bytes = proxy
        .wait_for(|event| match event {
            Event::TunnelClosed {
                to_server,
                to_client,
                ..
            } => Some((*to_server, *to_client)),
            _ => None,
        })
        .await;
    assert_eq!(bytes, (0, 0));
}

#[tokio::test]
async fn unreachable_servers_are_reported() {
    // Bound and dropped, so nothing listens on it.
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let proxy = TestProxy::start(vec![]).await;

    let mut io = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let request = format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let head = timeout(LIMIT, read_head(&mut io)).await.unwrap();
    assert!(head.starts_with("HTTP/1.1 502"), "{head}");
    let (target, error) = proxy
        .wait_for(|event| match event {
            Event::ConnectFailed { target, error, .. } => Some((target.clone(), error.clone())),
            _ => None,
        })
        .await;
    assert_eq!((target.host.as_str(), target.port), ("127.0.0.1", port));
    assert!(!error.is_empty());

    let mut io = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let request = format!("GET http://127.0.0.1:{port}/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let head = timeout(LIMIT, read_head(&mut io)).await.unwrap();
    assert!(head.starts_with("HTTP/1.1 502"), "{head}");
    proxy
        .wait_for(|event| matches!(event, Event::Failed { .. }).then_some(()))
        .await;
    let connect_failures = proxy
        .events()
        .iter()
        .filter(|event| matches!(event, Event::ConnectFailed { .. }))
        .count();
    assert_eq!(connect_failures, 1, "a plain request is reported once");
}

/// Without this, the proxy would connect to itself again and again.
#[tokio::test]
async fn requests_to_the_proxy_itself_get_its_own_page() {
    let proxy = TestProxy::start(vec![]).await;
    let addr = proxy.handle.addr();
    for target in [
        "/peekwire-ca.pem",
        &format!("http://{addr}/peekwire-ca.pem"),
    ] {
        let mut io = TcpStream::connect(addr).await.unwrap();
        let request = format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        io.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        timeout(LIMIT, io.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains(proxy.ca.cert_pem()), "{response}");
    }
}

fn outgoing(method: &str, url: String, body: &'static str) -> OutgoingRequest {
    let header = |name: &str, value: &'static str| Header {
        name: name.to_owned(),
        value: Bytes::from_static(value.as_bytes()),
    };
    OutgoingRequest {
        method: method.to_owned(),
        url,
        headers: vec![
            header("X-Zebra", "1"),
            header("accept", "*/*"),
            header("Connection", "close"),
            header("Content-Length", "999"),
        ],
        body: Bytes::from_static(body.as_bytes()),
        http1_only: false,
    }
}

/// The client of the first request, and whether it is known as our own.
async fn first_client(proxy: &TestProxy) -> (Option<ClientId>, bool) {
    let client = proxy
        .wait_for(|event| match event {
            Event::Request { client, .. } => Some(*client),
            _ => None,
        })
        .await;
    let own = proxy.events().iter().any(|event| {
        matches!(event, Event::ClientConnected { client: c, own: true, .. } if Some(*c) == client)
    });
    (client, own)
}

#[tokio::test]
async fn own_requests_go_through_the_proxy() {
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let (origin, root) = tls_origin(&["http/1.1"], move |mut io| {
        let seen = seen_tx.clone();
        async move {
            let head = read_head(&mut io).await;
            let mut body = [0; 4];
            io.read_exact(&mut body).await.unwrap();
            seen.send((head, body)).unwrap();
            io.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
                .await
                .unwrap();
            io.flush().await.unwrap();
            let _ = io.read_u8().await;
        }
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    // Our own requests are always looked into.
    proxy.bypass.set(["*".to_owned()]);
    let authority = format!("{HOST}:{}", origin.port());
    let request = outgoing("POST", format!("https://{authority}/a?b=C#d"), "body");
    let sending = proxy.handle.sender().prepare(request).unwrap();
    let client = sending.client();
    timeout(LIMIT, sending.run()).await.unwrap().unwrap();

    let (head, body) = seen_rx.recv().await.unwrap();
    assert!(head.starts_with("POST /a?b=C HTTP/1.1\r\n"), "{head}");
    assert!(head.contains(&format!("Host: {authority}\r\n")), "{head}");
    assert!(head.contains("X-Zebra: 1\r\naccept: */*\r\n"), "{head}");
    assert!(
        head.to_ascii_lowercase().contains("content-length: 4\r\n"),
        "{head}"
    );
    assert!(!head.contains("999"), "{head}");
    assert_eq!(&body, b"body");
    assert_eq!(first_client(&proxy).await, (Some(client), true));
    assert_eq!(body_ends(&proxy).await, COMPLETE);
}

#[tokio::test]
async fn own_requests_use_http2_unless_told_otherwise() {
    let (origin, root) = tls_origin(&["h2", "http/1.1"], |io| async move {
        let service = service_fn(|_: Request<hyper::body::Incoming>| async move {
            Ok::<_, Infallible>(Response::new(Full::new(Bytes::from("hi"))))
        });
        let _ = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(io), service)
            .await;
    })
    .await;
    for (http1_only, expected) in [(false, "HTTP/2.0"), (true, "HTTP/1.1")] {
        let proxy = TestProxy::start(vec![root.clone()]).await;
        let url = format!("https://{HOST}:{}/", origin.port());
        let request = OutgoingRequest {
            http1_only,
            ..outgoing("POST", url, "body")
        };
        let sending = proxy.handle.sender().prepare(request).unwrap();
        timeout(LIMIT, sending.run()).await.unwrap().unwrap();
        let (_, version, _) = proxy.wait_for(recorded_request).await;
        assert_eq!(version, expected);
        assert_eq!(body_ends(&proxy).await, COMPLETE);
    }
}

#[tokio::test]
async fn own_plain_requests_and_failures_are_recorded() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = tokio::spawn(async move {
        let (mut io, _) = listener.accept().await.unwrap();
        let head = read_head(&mut io).await;
        io.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
        head
    });
    let proxy = TestProxy::start(vec![]).await;
    let sender = proxy.handle.sender();
    let send = |url: String| sender.prepare(outgoing("GET", url, "")).unwrap().run();
    let sent = timeout(LIMIT, send(format!("http://127.0.0.1:{port}?x"))).await;
    sent.unwrap().unwrap();
    let head = timeout(LIMIT, origin).await.unwrap().unwrap();
    assert!(head.starts_with("GET /?x HTTP/1.1\r\n"), "{head}");
    assert!(first_client(&proxy).await.1);

    // Nothing listens there any more.
    let failed = timeout(LIMIT, send(format!("https://127.0.0.1:{port}/"))).await;
    assert!(failed.unwrap().is_err());
    proxy
        .wait_for(|event| matches!(event, Event::ConnectFailed { .. }).then_some(()))
        .await;
}

#[tokio::test]
async fn hosts_that_an_application_keeps_rejecting_are_passed_on() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        let _ = io.write_all(b"secret").await;
        let _ = io.shutdown().await;
    })
    .await;
    let proxy = TestProxy::start(vec![root.clone()]).await;
    proxy.rejections.set_enabled(true);
    let mut only_origin = RootCertStore::empty();
    only_origin.add(root).unwrap();

    let connect = || proxy.try_tls(origin.port(), &["http/1.1"], only_origin.clone());
    for _ in 0..3 {
        assert!(connect().await.is_err());
    }
    let host = proxy
        .wait_for(|event| match event {
            Event::HostRejected { host, .. } => Some(host.clone()),
            _ => None,
        })
        .await;
    assert_eq!(host, HOST);
    let mut content = String::new();
    let mut io = connect().await.unwrap();
    timeout(LIMIT, io.read_to_string(&mut content))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(content, "secret");
    let reason = proxy
        .wait_for(|event| match event {
            Event::TunnelOpened { reason, .. } => Some(*reason),
            _ => None,
        })
        .await;
    assert_eq!(reason, TunnelReason::Rejected);

    proxy.rejections.forget(&proxy.rejections.list()[0]);
    assert!(connect().await.is_err());
}

const EMPTY_ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";

fn failure(event: &Event) -> Option<String> {
    match event {
        Event::Failed { error, .. } => Some(error.clone()),
        _ => None,
    }
}

/// Without a proxy, the application would see it and connect again.
#[tokio::test]
async fn a_server_that_closes_an_idle_connection_closes_that_of_the_application() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        read_head(&mut io).await;
        io.write_all(EMPTY_ANSWER).await.unwrap();
        io.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = io.shutdown().await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let head = timeout(LIMIT, read_head(&mut io)).await.unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let mut rest = Vec::new();
    timeout(LIMIT, io.read_to_end(&mut rest))
        .await
        .expect("the connection stays open")
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&rest), "");
    assert_eq!(proxy.events().iter().find_map(failure), None);
}

/// The request and the end of the connection may cross on their way.
#[tokio::test]
async fn a_used_connection_that_the_server_closes_is_not_answered_for_it() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        read_head(&mut io).await;
        io.write_all(EMPTY_ANSWER).await.unwrap();
        io.flush().await.unwrap();
        read_head(&mut io).await;
        let _ = io.shutdown().await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    timeout(LIMIT, read_head(&mut io)).await.unwrap();
    io.write_all(request.as_bytes()).await.unwrap();
    let mut rest = Vec::new();
    // It may also be cut off without a word.
    let _ = timeout(LIMIT, io.read_to_end(&mut rest)).await.unwrap();
    assert_eq!(String::from_utf8_lossy(&rest), "");
    proxy.wait_for(failure).await;
}

#[tokio::test]
async fn a_server_that_never_answers_is_reported_to_the_application() {
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        read_head(&mut io).await;
        let _ = io.shutdown().await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = timeout(LIMIT, io.read_to_end(&mut answer))
        .await
        .expect("the connection stays open");
    let answer = String::from_utf8_lossy(&answer).to_ascii_lowercase();
    assert!(answer.starts_with("http/1.1 502"), "{answer}");
    assert!(answer.contains("connection: close"), "{answer}");
    proxy.wait_for(failure).await;
}

#[tokio::test]
async fn slow_applications_get_the_whole_answer_of_a_server_that_closes() {
    const LENGTH: usize = 8 * 1024 * 1024;
    let (origin, root) = tls_origin(&["http/1.1"], |mut io| async move {
        read_head(&mut io).await;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {LENGTH}\r\n\r\n");
        io.write_all(head.as_bytes()).await.unwrap();
        io.write_all(&vec![7; LENGTH]).await.unwrap();
        let _ = io.shutdown().await;
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let mut io = proxy.tls(origin.port(), &["http/1.1"]).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    timeout(LIMIT, read_head(&mut io)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut content = Vec::new();
    let read = timeout(LIMIT, io.read_to_end(&mut content)).await;
    read.expect("the connection stays open").unwrap();
    assert_eq!(content.len(), LENGTH);
}

/// Some connections always end early. Only those in a row tell something.
#[tokio::test]
async fn successes_count_even_if_rules_replace_the_server() {
    let proxy = TestProxy::start(vec![]).await;
    proxy.rejections.set_enabled(true);
    let set = r#"{"formatVersion":1,"enabled":true,"rules":[{"id":1,"enabled":true,
        "kind":"block","match":{"url":"localhost"}}]}"#;
    let set = peekwire_core::RuleSet::parse(set.as_bytes()).unwrap();
    assert_eq!(proxy.rules.set(&set), []);
    for _ in 0..3 {
        let refused = proxy.try_tls(9, &["http/1.1"], RootCertStore::empty());
        assert!(refused.await.is_err());
        // Both are counted only once the name of the application is overdue.
        let counted = Duration::from_millis(500);
        tokio::time::sleep(counted).await;
        proxy.tls(9, &["http/1.1"]).await;
        tokio::time::sleep(counted).await;
    }
    assert_eq!(proxy.rejections.list(), []);
}
