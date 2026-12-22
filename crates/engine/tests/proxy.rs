//! The M0 acceptance criteria, checked over real sockets.

mod support;

use std::{convert::Infallible, time::Duration};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt, stream};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{Request, Response, body::Frame, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use peekwire_engine::{BodyOutcome, Direction, Event, Header, Payload, TlsSide};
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
        Event::TlsFailed { host, side, .. } => Some((host.clone(), *side)),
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
