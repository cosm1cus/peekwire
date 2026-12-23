//! A TLS origin and a proxy client that share no HTTP or TLS setup with the engine.

#![allow(dead_code, reason = "every test file uses a part of it")]

use std::{
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use peekwire_engine::{
    CertAuthority, ClientIdentities, Event, HostList, ProxyConfig, ProxyHandle, Rejections, Rules,
    Upstream, start,
};
use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
    server::{NoClientAuth, WebPkiClientVerifier, danger::ClientCertVerifier},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

pub const HOST: &str = "localhost";
/// A name that only another proxy knows. Certificates of origins cover it.
pub const REMOTE: &str = "origin.test";

/// Start a TLS server that runs `handler` for every connection.
pub async fn tls_origin<F, Fut>(alpn: &[&str], handler: F) -> (SocketAddr, CertificateDer<'static>)
where
    F: Fn(server::TlsStream<TcpStream>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let verifier = Arc::new(NoClientAuth);
    tls_origin_with(verifier, alpn, handler).await
}

/// Like [`tls_origin`], but only for clients with this certificate.
pub async fn tls_origin_asking_for<F, Fut>(
    client: CertificateDer<'static>,
    handler: F,
) -> (SocketAddr, CertificateDer<'static>)
where
    F: Fn(server::TlsStream<TcpStream>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let mut roots = RootCertStore::empty();
    roots.add(client).unwrap();
    let provider = aws_lc_rs::default_provider().into();
    let verifier = WebPkiClientVerifier::builder_with_provider(roots.into(), provider);
    tls_origin_with(verifier.build().unwrap(), &["http/1.1"], handler).await
}

async fn tls_origin_with<F, Fut>(
    verifier: Arc<dyn ClientCertVerifier>,
    alpn: &[&str],
    handler: F,
) -> (SocketAddr, CertificateDer<'static>)
where
    F: Fn(server::TlsStream<TcpStream>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let CertifiedKey { cert, signing_key } =
        generate_simple_self_signed([HOST.to_owned(), REMOTE.to_owned()]).unwrap();
    let key = PrivateKeyDer::try_from(signing_key.serialize_der()).unwrap();
    let mut config = ServerConfig::builder_with_provider(aws_lc_rs::default_provider().into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert.der().clone()], key)
        .unwrap();
    config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    let acceptor = TlsAcceptor::from(Arc::new(config));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (acceptor, handler) = (acceptor.clone(), handler.clone());
            tokio::spawn(async move {
                if let Ok(stream) = acceptor.accept(socket).await {
                    handler(stream).await;
                }
            });
        }
    });
    (addr, cert.der().clone())
}

pub struct TestProxy {
    pub handle: ProxyHandle,
    pub ca: Arc<CertAuthority>,
    pub bypass: Arc<HostList>,
    pub rejections: Arc<Rejections>,
    pub rules: Arc<Rules>,
    pub upstream: Arc<Upstream>,
    pub identities: Arc<ClientIdentities>,
    events: Arc<Mutex<Vec<Event>>>,
}

impl TestProxy {
    pub async fn start(server_roots: Vec<CertificateDer<'static>>) -> Self {
        Self::start_with(server_roots, |_| {}).await
    }

    pub async fn start_with(
        server_roots: Vec<CertificateDer<'static>>,
        change: impl FnOnce(&mut ProxyConfig),
    ) -> Self {
        let ca = Arc::new(CertAuthority::generate().unwrap());
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut config = ProxyConfig::new(ca.clone());
        config.server_roots = Some(server_roots);
        change(&mut config);
        let bypass = config.bypass.clone();
        let rejections = config.rejections.clone();
        let rules = config.rules.clone();
        let upstream = config.upstream.clone();
        let identities = config.identities.clone();
        let handle = start(
            config,
            Arc::new(move |event| sink.lock().unwrap().push(event)),
        )
        .await
        .unwrap();
        Self {
            handle,
            ca,
            bypass,
            rejections,
            rules,
            upstream,
            identities,
            events,
        }
    }

    fn own_root(&self) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(self.ca.cert_pem().as_bytes()).unwrap())
            .unwrap();
        roots
    }

    /// Open a tunnel to `port` on [`HOST`]. The client trusts only the proxy's root.
    pub async fn tls(&self, port: u16, alpn: &[&str]) -> client::TlsStream<TcpStream> {
        self.try_tls(port, alpn, self.own_root()).await.unwrap()
    }

    /// Speak TLS with whoever is at the other end, who must show a certificate
    /// for `name` from the proxy.
    pub async fn tls_over(&self, socket: TcpStream, name: &str) -> client::TlsStream<TcpStream> {
        let tls = tls_trusting(self.own_root(), socket, name).await;
        tls.unwrap()
    }

    pub async fn try_tls(
        &self,
        port: u16,
        alpn: &[&str],
        roots: RootCertStore,
    ) -> std::io::Result<client::TlsStream<TcpStream>> {
        let config = client_config(roots, alpn);
        let tunnel = self.tunnel(port).await;
        TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from(HOST).unwrap(), tunnel)
            .await
    }

    pub async fn tunnel(&self, port: u16) -> TcpStream {
        self.tunnel_to(HOST, port).await
    }

    pub async fn tunnel_to(&self, host: &str, port: u16) -> TcpStream {
        let mut socket = TcpStream::connect(self.handle.addr()).await.unwrap();
        let connect = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
        socket.write_all(connect.as_bytes()).await.unwrap();
        let head = read_head(&mut socket).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        socket
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    /// Wait until an event matches, because recording runs beside the client.
    pub async fn wait_for<T>(&self, pick: impl Fn(&Event) -> Option<T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(found) = self.events().iter().find_map(&pick) {
                    return found;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no matching event in {:#?}", self.events()))
    }
}

/// Speak TLS with whoever is at the other end, who must show a certificate for
/// `name` from one of `roots`.
pub async fn tls_trusting(
    roots: RootCertStore,
    socket: TcpStream,
    name: &str,
) -> std::io::Result<client::TlsStream<TcpStream>> {
    let name = ServerName::try_from(name.to_owned()).unwrap();
    let config = client_config(roots, &["http/1.1"]);
    TlsConnector::from(Arc::new(config))
        .connect(name, socket)
        .await
}

fn client_config(roots: RootCertStore, alpn: &[&str]) -> ClientConfig {
    let mut config = ClientConfig::builder_with_provider(aws_lc_rs::default_provider().into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
    config
}

/// Read up to and including the blank line that ends an HTTP/1 head.
pub async fn read_head(io: &mut (impl AsyncReadExt + Unpin)) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(io.read_u8().await.expect("connection closed inside head"));
    }
    String::from_utf8(head).unwrap()
}
