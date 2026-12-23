//! Ways into and out of the proxy: SOCKS5, reverse ports, other proxies,
//! client certificates, and what is needed for gRPC.

mod support;

use std::{convert::Infallible, net::SocketAddr, time::Duration};

use bytes::Bytes;
use futures_util::stream;
use http_body_util::{BodyExt, Empty, Full, StreamBody};
use hyper::{HeaderMap, Request, Response, body::Frame, service::service_fn};
use hyper_util::rt::{TokioExecutor, TokioIo};
use peekwire_core::RuleSet;
use peekwire_engine::{
    ClientCertificate, ClientIdentity, Direction, Event, Reverse, ServerUse, TunnelReason,
    UpstreamKind, UpstreamProxy,
};
use rcgen::{CertifiedKey, generate_simple_self_signed};
use serde_json::json;
use support::{
    HOST, REMOTE, TestProxy, read_head, tls_origin, tls_origin_asking_for, tls_trusting,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(10);
const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi";

/// A plain HTTP server that answers every request the same way.
async fn plain_origin(answer: &'static [u8]) -> (SocketAddr, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen, heads) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                // Not every test looks at them.
                let _ = seen.send(read_head(&mut socket).await);
                socket.write_all(answer).await.unwrap();
            });
        }
    });
    (addr, heads)
}

async fn hello_origin() -> (SocketAddr, rustls::pki_types::CertificateDer<'static>) {
    tls_origin(&["http/1.1"], |mut io| async move {
        read_head(&mut io).await;
        io.write_all(OK).await.unwrap();
        io.flush().await.unwrap();
    })
    .await
}

async fn get(io: &mut (impl AsyncReadExt + AsyncWriteExt + Unpin), host: &str) -> String {
    let request = format!("GET /a HTTP/1.1\r\nHost: {host}\r\n\r\n");
    io.write_all(request.as_bytes()).await.unwrap();
    io.flush().await.unwrap();
    let mut answer = vec![0; OK.len()];
    timeout(LIMIT, io.read_exact(&mut answer))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&answer).into_owned()
}

async fn requested(proxy: &TestProxy) -> String {
    proxy
        .wait_for(|event| match event {
            Event::Request { uri, .. } => Some(uri.clone()),
            _ => None,
        })
        .await
}

async fn server_of(proxy: &TestProxy) -> ServerUse {
    proxy
        .wait_for(|event| match event {
            Event::Response { server, .. } => server.clone(),
            _ => None,
        })
        .await
}

/// Ask the proxy for a tunnel in SOCKS5. Returns its answer.
async fn socks(proxy: &TestProxy, command: u8, host: &str, port: u16) -> (TcpStream, u8) {
    let mut socket = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    socket.write_all(&[5, 2, 0, 2]).await.unwrap();
    let mut choice = [0; 2];
    socket.read_exact(&mut choice).await.unwrap();
    assert_eq!(choice, [5, 0]);
    let mut request = vec![5, command, 0, 3, host.len() as u8];
    request.extend(host.as_bytes());
    request.extend(port.to_be_bytes());
    socket.write_all(&request).await.unwrap();
    let mut answer = [0; 10];
    socket.read_exact(&mut answer).await.unwrap();
    (socket, answer[1])
}

#[tokio::test]
async fn socks5_connections_are_intercepted_like_others() {
    let (origin, root) = hello_origin().await;
    let proxy = TestProxy::start(vec![root]).await;
    let (socket, answer) = socks(&proxy, 1, HOST, origin.port()).await;
    assert_eq!(answer, 0);
    let mut tls = proxy.tls_over(socket, HOST).await;
    assert!(get(&mut tls, HOST).await.ends_with("hi"));
    assert_eq!(requested(&proxy).await, format!("https://{HOST}/a"));

    let (origin, _) = plain_origin(OK).await;
    let proxy = TestProxy::start(vec![]).await;
    let (mut socket, answer) = socks(&proxy, 1, "127.0.0.1", origin.port()).await;
    assert_eq!(answer, 0);
    assert!(get(&mut socket, "plain.test").await.ends_with("hi"));
    assert_eq!(requested(&proxy).await, "http://plain.test/a");
}

/// Connect as the relay in an emulator does.
async fn from_emulator(proxy: &TestProxy, name: &str, port: u16) -> TcpStream {
    let mut socket = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let mut turn = async |sent: &[u8], count: usize| {
        socket.write_all(sent).await.unwrap();
        let mut answer = vec![0; count];
        socket.read_exact(&mut answer).await.unwrap();
        answer
    };
    assert_eq!(turn(&[5, 1, 0x80], 2).await, [5, 0x80]);
    let [high, low] = port.to_be_bytes();
    let request = [5, 1, 0, 1, 127, 0, 0, 1, high, low];
    let request = [&[name.len() as u8], name.as_bytes(), &request].concat();
    assert_eq!(turn(&request, 10).await[..2], [5, 0]);
    socket
}

#[tokio::test]
async fn redirected_connections_get_the_name_of_their_server() {
    let app = "emulator-5554/10143";
    let guest = |event: &Event| match event {
        Event::ClientConnected { guest, .. } => guest.clone(),
        _ => None,
    };
    let (origin, root) = hello_origin().await;
    let proxy = TestProxy::start(vec![root]).await;
    let socket = from_emulator(&proxy, app, origin.port()).await;
    let mut tls = proxy.tls_over(socket, HOST).await;
    assert!(get(&mut tls, HOST).await.ends_with("hi"));
    assert_eq!(requested(&proxy).await, format!("https://{HOST}/a"));
    assert_eq!(proxy.wait_for(guest).await, app);

    // A name that is not known here does not matter.
    let (origin, _) = plain_origin(OK).await;
    let proxy = TestProxy::start(vec![]).await;
    let mut socket = from_emulator(&proxy, app, origin.port()).await;
    assert!(get(&mut socket, "plain.invalid").await.ends_with("hi"));
    assert_eq!(requested(&proxy).await, "http://plain.invalid/a");

    // The server may speak first.
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let mut socket = from_emulator(&proxy, app, port).await;
    let (mut accepted, _) = timeout(LIMIT, server.accept()).await.unwrap().unwrap();
    accepted.write_all(b"220 hi").await.unwrap();
    let mut greeting = [0; 6];
    let read = socket.read_exact(&mut greeting);
    timeout(LIMIT, read).await.unwrap().unwrap();
    assert_eq!(&greeting, b"220 hi");
}

#[tokio::test]
async fn socks5_refusals_are_told_apart() {
    let proxy = TestProxy::start(vec![]).await;
    let (_, bind) = socks(&proxy, 2, HOST, 80).await;
    assert_eq!(bind, 7, "only connections are supported");
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let (_, refused) = socks(&proxy, 1, "127.0.0.1", port).await;
    assert_eq!(refused, 5);
    let failed = |event: &Event| matches!(event, Event::ConnectFailed { .. }).then_some(());
    proxy.wait_for(failed).await;

    let mut socket = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    socket.write_all(&[5, 1, 2]).await.unwrap();
    let mut choice = [0; 2];
    socket.read_exact(&mut choice).await.unwrap();
    assert_eq!(choice, [5, 0xff], "it has no login");
}

/// Another HTTP proxy. Every name leads to `origin`.
async fn http_proxy(
    origin: SocketAddr,
    login: Option<&'static str>,
) -> (SocketAddr, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen, heads) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let head = read_head(&mut socket).await;
                seen.send(head.clone()).unwrap();
                let lower = head.to_ascii_lowercase();
                let login = login.map(|login| format!("proxy-authorization: basic {login}\r\n"));
                if login.is_some_and(|login| !lower.contains(&login.to_ascii_lowercase())) {
                    let refusal = b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n";
                    return socket.write_all(refusal).await.unwrap();
                }
                let mut server = TcpStream::connect(origin).await.unwrap();
                if head.starts_with("CONNECT ") {
                    let ok = b"HTTP/1.1 200 Connection established\r\n\r\n";
                    socket.write_all(ok).await.unwrap();
                } else {
                    server.write_all(head.as_bytes()).await.unwrap();
                }
                let _ = copy_bidirectional(&mut socket, &mut server).await;
            });
        }
    });
    (addr, heads)
}

fn through(kind: UpstreamKind, addr: SocketAddr, login: Option<(&str, &str)>) -> UpstreamProxy {
    UpstreamProxy {
        kind,
        host: addr.ip().to_string(),
        port: addr.port(),
        login: login.map(|(name, password)| (name.to_owned(), password.to_owned())),
        direct: vec![],
    }
}

#[tokio::test]
async fn https_goes_through_a_tunnel_of_the_other_proxy() {
    let (origin, root) = hello_origin().await;
    let (other, mut heads) = http_proxy(origin, Some("dXNlcjpwYXNz")).await;
    let proxy = TestProxy::start(vec![root]).await;
    let login = Some(("user", "pass"));
    let upstream = through(UpstreamKind::Http, other, login);
    proxy.upstream.set(Some(upstream));

    let tunnel = proxy.tunnel_to(REMOTE, 443).await;
    let mut tls = proxy.tls_over(tunnel, REMOTE).await;
    assert!(get(&mut tls, REMOTE).await.ends_with("hi"));
    let head = heads.recv().await.unwrap();
    assert!(head.starts_with(&format!("CONNECT {REMOTE}:443 HTTP/1.1\r\n")));
    let server = server_of(&proxy).await;
    assert_eq!(server.connection.proxy, Some(other.to_string()));
    assert_eq!(server.connection.address, Some(other));
}

#[tokio::test]
async fn plain_requests_are_handed_to_the_other_proxy_whole() {
    let (origin, mut seen) = plain_origin(OK).await;
    let (other, mut heads) = http_proxy(origin, Some("dXNlcjpwYXNz")).await;
    let proxy = TestProxy::start(vec![]).await;
    let login = Some(("user", "pass"));
    let upstream = through(UpstreamKind::Http, other, login);
    proxy.upstream.set(Some(upstream));

    let mut socket = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let request = format!("GET http://{REMOTE}/x?y HTTP/1.1\r\nHost: {REMOTE}\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let answer = read_head(&mut socket).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{:#?}", proxy.events());
    let head = heads.recv().await.unwrap();
    let line = format!("GET http://{REMOTE}/x?y HTTP/1.1\r\n");
    assert!(head.starts_with(&line), "{head}");
    seen.recv().await.unwrap();
    let headers = proxy.wait_for(|event| match event {
        Event::Request { headers, .. } => Some(headers.clone()),
        _ => None,
    });
    let secret = |name: &str| name.eq_ignore_ascii_case("proxy-authorization");
    assert!(!headers.await.iter().any(|header| secret(&header.name)));

    // This computer is reached without it.
    let mut direct = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let request = format!("GET http://{origin}/direct HTTP/1.1\r\nHost: {origin}\r\n\r\n");
    direct.write_all(request.as_bytes()).await.unwrap();
    read_head(&mut direct).await;
    let head = seen.recv().await.unwrap();
    assert!(head.starts_with("GET /direct "), "{head}");
    assert!(heads.try_recv().is_err());
}

#[tokio::test]
async fn refusals_of_the_other_proxy_are_reported() {
    let (origin, root) = hello_origin().await;
    let (other, _heads) = http_proxy(origin, Some("dXNlcjpwYXNz")).await;
    let proxy = TestProxy::start(vec![root]).await;
    proxy
        .upstream
        .set(Some(through(UpstreamKind::Http, other, None)));
    let mut socket = TcpStream::connect(proxy.handle.addr()).await.unwrap();
    let connect = format!("CONNECT {REMOTE}:443 HTTP/1.1\r\nHost: {REMOTE}\r\n\r\n");
    socket.write_all(connect.as_bytes()).await.unwrap();
    assert!(read_head(&mut socket).await.starts_with("HTTP/1.1 502"));
    let error = proxy.wait_for(|event| match event {
        Event::ConnectFailed { error, .. } => Some(error.clone()),
        _ => None,
    });
    let error = error.await;
    let expected = format!("the proxy {other} answered 407 Proxy Authentication Required");
    assert!(error.contains(&expected), "{error}");
}

#[tokio::test]
async fn the_other_proxy_may_speak_socks5() {
    let (origin, root) = hello_origin().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = listener.local_addr().unwrap();
    let (seen, mut asked) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut greeting = [0; 4];
        socket.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 2, 0, 2]);
        socket.write_all(&[5, 2]).await.unwrap();
        let mut login = [0; 11];
        socket.read_exact(&mut login).await.unwrap();
        assert_eq!(&login, b"\x01\x04user\x04pass");
        socket.write_all(&[1, 0]).await.unwrap();
        let mut request = vec![0; 5 + REMOTE.len() + 2];
        socket.read_exact(&mut request).await.unwrap();
        seen.send(request).unwrap();
        // The address it connects from is a name here.
        socket
            .write_all(b"\x05\x00\x00\x03\x01x\x00\x50")
            .await
            .unwrap();
        let mut server = TcpStream::connect(origin).await.unwrap();
        let _ = copy_bidirectional(&mut socket, &mut server).await;
    });
    let proxy = TestProxy::start(vec![root]).await;
    let login = Some(("user", "pass"));
    let upstream = through(UpstreamKind::Socks5, other, login);
    proxy.upstream.set(Some(upstream));
    let tunnel = proxy.tunnel_to(REMOTE, 443).await;
    let mut tls = proxy.tls_over(tunnel, REMOTE).await;
    assert!(get(&mut tls, REMOTE).await.ends_with("hi"));
    let mut expected = vec![5, 1, 0, 3, REMOTE.len() as u8];
    expected.extend(REMOTE.as_bytes());
    expected.extend(443_u16.to_be_bytes());
    assert_eq!(
        asked.recv().await.unwrap(),
        expected,
        "the name is not looked up here"
    );
}

#[tokio::test]
async fn servers_get_the_client_certificate_they_ask_for() {
    let CertifiedKey { cert, signing_key } =
        generate_simple_self_signed(["client".to_owned()]).unwrap();
    let (origin, root) = tls_origin_asking_for(cert.der().clone(), |mut io| async move {
        read_head(&mut io).await;
        io.write_all(OK).await.unwrap();
        io.flush().await.unwrap();
    })
    .await;
    let pem = format!("{}{}", signing_key.serialize_pem(), cert.pem());
    let proxy = TestProxy::start(vec![root]).await;

    // Without it, the server hangs up, even before the request comes.
    let mut tls = proxy.tls(origin.port(), &["http/1.1"]).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let request = format!("GET / HTTP/1.1\r\nHost: {HOST}\r\n\r\n");
    tls.write_all(request.as_bytes()).await.unwrap();
    let failed = proxy.wait_for(|event| match event {
        Event::Failed { server, .. } => server.clone(),
        _ => None,
    });
    let tls_of = |server: ServerUse| server.connection.tls.clone().unwrap();
    let session = tls_of(failed.await);
    assert_eq!(session.client_certificate, ClientCertificate::Missing);

    let identity = |hosts| ClientIdentity::from_pem(hosts, &pem).unwrap();
    proxy
        .identities
        .set(vec![identity("*.example.com"), identity("LOCAL*")]);
    let mut tls = proxy.tls(origin.port(), &["http/1.1"]).await;
    assert!(get(&mut tls, HOST).await.ends_with("hi"));
    let session = tls_of(server_of(&proxy).await);
    assert_eq!(session.client_certificate, ClientCertificate::Sent);
}

#[test]
fn unusable_client_certificates_are_explained() {
    let make = || generate_simple_self_signed(["client".to_owned()]).unwrap();
    let (a, b) = (make(), make());
    let key = a.signing_key.serialize_pem();
    for (pem, reason) in [
        (String::new(), "there is no certificate"),
        (key.clone(), "there is no certificate"),
        (a.cert.pem(), "there is no private key"),
        (format!("{key}{}", b.cert.pem()), "do not belong together"),
    ] {
        let error = ClientIdentity::from_pem("*", &pem).err().unwrap();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

async fn reverse_proxy(
    target: String,
    roots: Vec<rustls::pki_types::CertificateDer<'static>>,
) -> (TestProxy, SocketAddr) {
    let proxy = TestProxy::start_with(roots, |config| {
        config.reverse = vec![Reverse { port: 0, target }];
    })
    .await;
    let addr = proxy.handle.reverse()[0].clone().unwrap();
    (proxy, addr)
}

#[tokio::test]
async fn a_reverse_port_stands_in_for_a_server() {
    let (seen, mut heads) = mpsc::unbounded_channel();
    let (origin, root) = tls_origin(&["http/1.1"], move |mut io| {
        let seen = seen.clone();
        async move {
            let head = read_head(&mut io).await;
            let host = head.lines().find_map(|line| line.split_once("ost: "));
            let answer = format!(
                "HTTP/1.1 302 Found\r\nLocation: https://{}/base/next?q\r\nContent-Length: 0\r\n\r\n",
                host.unwrap().1
            );
            io.write_all(answer.as_bytes()).await.unwrap();
            io.flush().await.unwrap();
            seen.send(head).unwrap();
        }
    })
    .await;
    let place = format!("{HOST}:{}", origin.port());
    let (proxy, addr) = reverse_proxy(format!("https://{place}/base/"), vec![root]).await;

    let request = "POST /a?b=c HTTP/1.1\r\nHost: here.test:1\r\nContent-Length: 0\r\n\r\n";
    let mut socket = TcpStream::connect(addr).await.unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    let answer = read_head(&mut socket).await;
    assert!(
        answer.contains("Location: http://here.test:1/next?q\r\n"),
        "{answer}"
    );
    let head = heads.recv().await.unwrap();
    assert!(head.starts_with("POST /base/a?b=c HTTP/1.1\r\n"), "{head}");
    assert!(head.contains(&format!("Host: {place}\r\n")), "{head}");
    assert_eq!(
        requested(&proxy).await,
        format!("https://{place}/base/a?b=c")
    );

    // The same port also speaks TLS.
    let socket = TcpStream::connect(addr).await.unwrap();
    let mut tls = proxy.tls_over(socket, "here.test").await;
    tls.write_all(request.as_bytes()).await.unwrap();
    let answer = read_head(&mut tls).await;
    assert!(
        answer.contains("Location: https://here.test:1/next?q\r\n"),
        "{answer}"
    );
}

#[tokio::test]
async fn a_reverse_port_that_is_taken_does_not_stop_the_proxy() {
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let proxy = TestProxy::start_with(vec![], |config| {
        let target = "http://example.com".to_owned();
        config.reverse = vec![Reverse { port, target }];
    })
    .await;
    assert!(proxy.handle.reverse()[0].is_err());
    TcpStream::connect(proxy.handle.addr()).await.unwrap();
}

/// An HTTP/2 server that answers like gRPC.
async fn grpc_answer(
    request: Request<hyper::body::Incoming>,
) -> Result<Response<impl hyper::body::Body<Data = Bytes, Error = Infallible>>, Infallible> {
    let body = request.into_body().collect().await.unwrap();
    assert_eq!(body.trailers().unwrap()["x-sent"], "all");
    let mut trailers = HeaderMap::new();
    trailers.insert("grpc-status", "5".parse().unwrap());
    trailers.insert("grpc-message", "not%20found".parse().unwrap());
    let frames = [
        Ok(Frame::data(Bytes::from_static(b"\0\0\0\0\x02hi"))),
        Ok(Frame::trailers(trailers)),
    ];
    Ok(Response::builder()
        .header("content-type", "application/grpc")
        .body(StreamBody::new(stream::iter(frames)))
        .unwrap())
}

fn grpc_request(uri: String) -> Request<impl hyper::body::Body<Data = Bytes, Error = Infallible>> {
    let mut trailers = HeaderMap::new();
    trailers.insert("x-sent", "all".parse().unwrap());
    let frames = [
        Ok(Frame::data(Bytes::from_static(b"\0\0\0\0\x02yo"))),
        Ok(Frame::trailers(trailers)),
    ];
    Request::post(uri)
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .body(StreamBody::new(stream::iter(frames)))
        .unwrap()
}

async fn check_grpc<T>(proxy: &TestProxy, io: T, uri: String)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let (mut client, connection) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(io))
            .await
            .unwrap();
    tokio::spawn(connection);
    let response = timeout(LIMIT, client.send_request(grpc_request(uri)));
    let response = response.await.unwrap().unwrap();
    let body = response.into_body().collect().await.unwrap();
    assert_eq!(body.trailers().unwrap()["grpc-status"], "5");
    for (wanted, name, value) in [
        (Direction::ToServer, "x-sent", "all"),
        (Direction::ToClient, "grpc-message", "not%20found"),
    ] {
        let headers = proxy.wait_for(|event| match event {
            Event::Trailers {
                direction, headers, ..
            } if *direction == wanted => Some(headers.clone()),
            _ => None,
        });
        let headers = headers.await;
        let header = headers.iter().find(|header| header.name == name).unwrap();
        assert_eq!(header.value, value.as_bytes());
    }
}

#[tokio::test]
async fn trailers_are_passed_on_and_recorded() {
    let (origin, root) = tls_origin(&["h2"], |io| async move {
        hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(io), service_fn(grpc_answer))
            .await
            .unwrap();
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let io = proxy.tls(origin.port(), &["h2"]).await;
    check_grpc(&proxy, io, format!("https://{HOST}/a.B/C")).await;
}

#[tokio::test]
async fn http2_without_tls_works_in_tunnels_and_on_reverse_ports() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((io, _)) = listener.accept().await {
            tokio::spawn(
                hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(io), service_fn(grpc_answer)),
            );
        }
    });
    let (proxy, addr) = reverse_proxy(format!("http://{origin}"), vec![]).await;
    let io = TcpStream::connect(addr).await.unwrap();
    check_grpc(&proxy, io, format!("http://{addr}/a.B/C")).await;

    let proxy = TestProxy::start(vec![]).await;
    let io = proxy.tunnel(origin.port()).await;
    check_grpc(&proxy, io, format!("http://{HOST}/a.B/C")).await;
}

/// Neither side of such a call may have to wait for the end of the other.
#[tokio::test]
async fn rules_do_not_hold_up_grpc_streams() {
    let (origin, root) = tls_origin(&["h2"], |io| async move {
        let echo = |request: Request<hyper::body::Incoming>| async move {
            let response = Response::builder().header("content-type", "application/grpc");
            Ok::<_, Infallible>(response.body(request.into_body()).unwrap())
        };
        hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(io), service_fn(echo))
            .await
            .unwrap();
    })
    .await;
    let proxy = TestProxy::start(vec![root]).await;
    let edit = |on| json!({ "on": on, "change": "replaceInBody", "find": "s", "value": "z" });
    let set = json!({
        "formatVersion": 1,
        "enabled": true,
        "rules": [{
            "id": 1,
            "enabled": true,
            "match": { "url": "*" },
            "kind": "rewrite",
            "edits": [edit("request"), edit("response")],
        }],
    });
    let set = RuleSet::parse(set.to_string().as_bytes()).unwrap();
    let errors = proxy.rules.set(&set);
    assert!(errors.is_empty(), "{errors:?}");

    let io = proxy.tls(origin.port(), &["h2"]).await;
    let (mut client, connection) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(io))
            .await
            .unwrap();
    tokio::spawn(connection);
    let (sender, receiver) = mpsc::unbounded_channel::<Result<Frame<Bytes>, Infallible>>();
    let frames = stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|frame| (frame, receiver))
    });
    let request = Request::post(format!("https://{HOST}/a.B/C"))
        .header("content-type", "application/grpc+proto")
        .body(StreamBody::new(Box::pin(frames)))
        .unwrap();
    let response = timeout(LIMIT, client.send_request(request));
    let mut body = response.await.unwrap().unwrap().into_body();
    for message in ["first", "second"] {
        sender.send(Ok(Frame::data(message.into()))).unwrap();
        let frame = timeout(LIMIT, body.frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(frame.into_data().unwrap(), message);
    }
}

#[tokio::test]
async fn the_page_for_devices_works_inside_the_proxy() {
    let proxy = TestProxy::start(vec![]).await;
    let page = |answer: Bytes| String::from_utf8(answer.to_vec()).unwrap();
    let addr = proxy.handle.addr();
    for uri in [
        "http://peekwire.internal/".to_owned(),
        format!("http://{addr}/"),
        format!("http://localhost:{}/", addr.port()),
    ] {
        let io = TokioIo::new(TcpStream::connect(addr).await.unwrap());
        let (mut client, connection) = hyper::client::conn::http1::handshake(io).await.unwrap();
        tokio::spawn(connection);
        let request = Request::get(uri).body(Empty::<Bytes>::new()).unwrap();
        let response = client.send_request(request).await.unwrap();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(page(body).contains("PeekWire is running"));
    }

    // Over TLS, it proves that the certificate is accepted.
    let tunnel = proxy.tunnel_to("peekwire.internal", 443).await;
    let io = TokioIo::new(proxy.tls_over(tunnel, "peekwire.internal").await);
    let (mut client, connection) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(connection);
    let request = Request::get("/").header("host", "peekwire.internal");
    let request = request.body(Full::new(Bytes::new())).unwrap();
    let response = client.send_request(request).await.unwrap();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(page(body).contains("Everything works"));
    let requests = |event: &Event| matches!(event, Event::Request { .. });
    assert!(!proxy.events().iter().any(requests), "nobody's traffic");
}

/// Applications that look names up themselves tell them only in TLS.
#[tokio::test]
async fn hosts_are_passed_on_by_the_name_in_tls() {
    let (origin, root) = hello_origin().await;
    let proxy = TestProxy::start(vec![root.clone()]).await;
    proxy.bypass.set([REMOTE.to_owned()]);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root).unwrap();
    // It accepts only the certificate of the server.
    let socket = proxy.tunnel_to("127.0.0.1", origin.port()).await;
    let mut tls = tls_trusting(roots, socket, REMOTE).await.unwrap();
    assert!(get(&mut tls, REMOTE).await.ends_with("hi"));
    let reason = proxy.wait_for(|event| match event {
        Event::TunnelOpened { reason, .. } => Some(*reason),
        _ => None,
    });
    assert_eq!(reason.await, TunnelReason::Bypassed);

    // Other names at the same address are still looked into.
    let socket = proxy.tunnel_to("127.0.0.1", origin.port()).await;
    let mut tls = proxy.tls_over(socket, HOST).await;
    assert!(get(&mut tls, HOST).await.ends_with("hi"));
}

#[tokio::test]
async fn a_reverse_port_speaks_tls_for_its_ip_address() {
    let (origin, _heads) = plain_origin(OK).await;
    let (proxy, addr) = reverse_proxy(format!("http://{origin}"), vec![]).await;
    proxy.rejections.set_enabled(true);
    let socket = TcpStream::connect(addr).await.unwrap();
    let mut tls = proxy.tls_over(socket, "127.0.0.1").await;
    assert!(get(&mut tls, "127.0.0.1").await.ends_with("hi"));

    // It has no host that could be passed on.
    for _ in 0..3 {
        let socket = TcpStream::connect(addr).await.unwrap();
        let nobody = rustls::RootCertStore::empty();
        assert!(tls_trusting(nobody, socket, HOST).await.is_err());
    }
    let refused = || {
        let events = proxy.events().into_iter();
        let refused = events.filter(|event| matches!(event, Event::TlsFailed { .. }));
        refused.count()
    };
    while refused() < 3 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The list changes only after this.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(proxy.rejections.list(), []);
}

#[tokio::test]
async fn a_reverse_port_does_not_lead_to_itself() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let proxy = TestProxy::start_with(vec![], |config| {
        let target = format!("http://localhost:{port}");
        config.reverse = vec![Reverse { port, target }];
    })
    .await;
    assert!(proxy.handle.reverse()[0].is_err());
}
