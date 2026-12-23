use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use rama::{
    Layer, Service,
    error::BoxError,
    extensions::ExtensionsRef,
    graceful::{Cause, Scope, WeakScope},
    http::{
        Body,
        client::{EasyHttpWebClient, HttpConnector},
        layer::{
            map_response_body::MapResponseBodyLayer,
            remove_header::{RemoveRequestHeaderLayer, RemoveResponseHeaderLayer},
            upgrade::{UpgradeLayer, Upgraded, mitm::HttpUpgradeMitmRelayLayer},
            version_adapter::RequestVersionAdapter,
        },
        matcher::MethodMatcher,
        proxy::mitm::{DefaultErrorResponse, HttpMitmRelay},
        server::HttpServer,
        ws::handshake::matcher::HttpWebSocketRelayServiceRequestMatcher,
    },
    io::BridgeIo,
    layer::{ArcLayer, ConsumeErrLayer},
    net::{http::server::HttpPeekRouter, proxy::IoForwardService, stream::SocketInfo},
    tcp::{TcpStream, server::TcpListener},
    tls::server::TlsPeekRouter,
};
use rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::CertificateDer};
use rustls_platform_verifier::BuilderVerifierExt;

use crate::{
    ca::CertAuthority,
    capture::{CaptureLayer, RelayWebSocket},
    connect::{Client, Connector, RequestConnector},
    devices::{AdmitLayer, Devices, Peer},
    event::{ClientId, Event, Recorder, TunnelReason},
    hang_up::{FollowServer, ReportFailuresLayer},
    hosts::HostList,
    identity::{ClientIdentities, ServerTls},
    local::LocalPageLayer,
    network_check::PassChecks,
    rejection::Rejections,
    reverse::{RebaseLayer, Reverse, is_endless},
    rules::Rules,
    send::{Own, OwnConnections, Sender},
    socks::{self, ServeSocks},
    tls::{Terminate, TlsAlone, TlsIntercept},
    tunnel::{AwaitRequest, Forward, OpenTunnel, TunnelEntry},
    upstream::{HandOver, Upstream},
};

const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

pub struct ProxyConfig {
    /// Keep this on loopback unless the user explicitly allows other devices.
    pub listen: SocketAddr,
    pub ca: Arc<CertAuthority>,
    pub bypass: Arc<HostList>,
    pub rejections: Arc<Rejections>,
    pub rules: Arc<Rules>,
    /// Sends everything through another proxy.
    pub upstream: Arc<Upstream>,
    /// For servers that want to see a certificate.
    pub identities: Arc<ClientIdentities>,
    /// Decides who may use the proxy if it listens to the network.
    pub devices: Arc<Devices>,
    /// Further ports that stand in for servers. They listen where the proxy does.
    pub reverse: Vec<Reverse>,
    /// Trust only these roots for server certificates instead of the operating system's.
    pub server_roots: Option<Vec<CertificateDer<'static>>>,
}

impl ProxyConfig {
    /// Listen on a free loopback port and trust what the operating system trusts.
    pub fn new(ca: Arc<CertAuthority>) -> Self {
        Self {
            listen: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            ca,
            bypass: Arc::default(),
            rejections: Arc::default(),
            rules: Arc::default(),
            upstream: Arc::default(),
            identities: Arc::default(),
            devices: Arc::default(),
            reverse: Vec::new(),
            server_roots: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("TLS setup failed: {0}")]
    Tls(#[from] rustls::Error),
    #[error("cannot listen on {addr}: {source}")]
    Listen { addr: SocketAddr, source: BoxError },
    #[error("cannot read the listening address: {0}")]
    Address(#[from] std::io::Error),
}

/// A running proxy. Dropping it also stops the proxy.
pub struct ProxyHandle {
    addr: SocketAddr,
    scope: Option<Scope>,
    sender: Sender,
    reverse: Vec<Result<SocketAddr, String>>,
}

impl ProxyHandle {
    /// Where programs on this computer reach the proxy.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The addresses of the reverse ports, or why they could not be opened, in
    /// the order they were given.
    pub fn reverse(&self) -> &[Result<SocketAddr, String>] {
        &self.reverse
    }

    /// Makes requests of our own through this proxy.
    pub fn sender(&self) -> Sender {
        self.sender.clone()
    }

    /// Stop accepting connections and wait briefly for open ones to finish.
    pub async fn shutdown(mut self) {
        if let Some(scope) = self.scope.take() {
            scope.cancel(Cause::Owner);
            // An error only means that connections were cut after the grace period.
            let _ = scope.join().await;
        }
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        if let Some(scope) = &self.scope {
            scope.abort(Cause::Owner);
        }
    }
}

pub async fn start(
    config: ProxyConfig,
    recorder: Arc<dyn Recorder>,
) -> Result<ProxyHandle, StartError> {
    let server_tls = ServerTls::new(client_config(config.server_roots)?, config.identities);
    let scope = Scope::new().with_grace(SHUTDOWN_GRACE);
    let weak = scope.clone_weak();

    let listener = TcpListener::build(weak.clone())
        .bind_address(config.listen)
        .await
        .map_err(|source| StartError::Listen {
            addr: config.listen,
            source,
        })?;
    let mut addr = listener.local_addr()?;
    if addr.ip().is_unspecified() {
        addr.set_ip(Ipv4Addr::LOCALHOST.into());
    }

    let connector = Connector {
        recorder: recorder.clone(),
        rules: config.rules.clone(),
        upstream: config.upstream.clone(),
    };
    // For requests that do not use the server connection of a tunnel.
    let request_connector = RequestConnector {
        connector: connector.clone(),
        tls: server_tls.clone(),
    };
    // Not from rama's builder, whose clients drop the login for another proxy.
    let outside = EasyHttpWebClient::new(RequestVersionAdapter::new(
        HttpConnector::<_, Body>::new(request_connector, weak.clone()),
    ));
    let outside = HandOver(config.upstream).into_layer(outside);
    let pages = |in_tunnel| LocalPageLayer {
        ca: config.ca.clone(),
        devices: config.devices.clone(),
        in_tunnel,
    };
    let web_socket = HttpUpgradeMitmRelayLayer::new(
        weak.clone(),
        HttpWebSocketRelayServiceRequestMatcher::new(RelayWebSocket::new(recorder.clone())),
    );
    let capture = CaptureLayer {
        recorder: recorder.clone(),
        rules: config.rules.clone(),
        outside: None,
        rejections: None,
    };
    // For everything that arrives without a server connection of its own.
    let answer = (
        ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
        MapResponseBodyLayer::new_boxed_streaming_body(),
        RemoveRequestHeaderLayer::hop_by_hop(),
        RemoveResponseHeaderLayer::hop_by_hop(),
        capture.clone(),
        web_socket.clone(),
        ArcLayer::new(),
    )
        .into_layer(outside.clone())
        .boxed();
    let alone =
        HttpServer::auto(weak.clone()).service(Arc::new(pages(true).into_layer(answer.clone())));

    let relay = HttpMitmRelay::new(weak.clone()).with_http_middleware((
        ReportFailuresLayer,
        MapResponseBodyLayer::new_boxed_streaming_body(),
        CaptureLayer {
            outside: Some(web_socket.clone().into_layer(outside.clone()).boxed()),
            ..capture.clone()
        },
        web_socket,
        ArcLayer::new(),
    ));
    let forward = |reason| Forward {
        recorder: recorder.clone(),
        reason,
        io: IoForwardService::new(weak.clone()),
    };
    // What is inside a tunnel: TLS, then HTTP, then raw bytes.
    let tunnelled = HttpPeekRouter::new(FollowServer(relay))
        .with_peek_policy(AwaitRequest)
        .with_fallback(forward(TunnelReason::NotHttp));
    let tls = TlsIntercept {
        terminate: Terminate {
            ca: config.ca.clone(),
            provider: server_tls.provider().clone(),
        },
        server_tls,
        rejections: config.rejections.clone(),
        devices: config.devices.clone(),
        rules: config.rules,
        recorder: recorder.clone(),
        inner: tunnelled.clone(),
        alone: alone.clone(),
    };
    let connect = OpenTunnel {
        connector,
        bypass: config.bypass.clone(),
        rejections: config.rejections.clone(),
        devices: config.devices.clone(),
        alone: Arc::new(
            ConsumeErrLayer::trace_as_debug()
                .into_layer(TlsPeekRouter::new(TlsAlone(tls.clone())).with_fallback(alone.clone())),
        ),
        tunnel: Arc::new(
            ConsumeErrLayer::trace_as_debug().into_layer(TunnelEntry {
                forward: forward(TunnelReason::Bypassed),
                inner: TlsPeekRouter::new(PassChecks {
                    devices: config.devices.clone(),
                    bypass: config.bypass.clone(),
                    forward: forward(TunnelReason::NetworkCheck),
                    inner: tls.clone(),
                })
                .with_fallback(tunnelled),
            }),
        ),
    };
    let socks = ServeSocks {
        open: connect.clone(),
        devices: config.devices.clone(),
    };
    // Requests for http:// URLs arrive whole instead of through a tunnel.
    let http = HttpServer::auto(weak.clone()).service(Arc::new(
        (
            AdmitLayer(config.devices.clone()),
            UpgradeLayer::new(weak.clone(), MethodMatcher::CONNECT, connect),
            ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
            MapResponseBodyLayer::new_boxed_streaming_body(),
            pages(false),
            CaptureLayer {
                rejections: Some(config.rejections.clone()),
                ..capture
            },
            RemoveRequestHeaderLayer::hop_by_hop(),
            RemoveResponseHeaderLayer::hop_by_hop(),
        )
            .into_layer(outside),
    ));
    let own = OwnConnections::default();
    let accept = Accept {
        recorder,
        own: own.clone(),
        scope: weak.clone(),
        inner: Arc::new(http),
    };

    let mut reverse = Vec::new();
    for asked in &config.reverse {
        if is_endless(asked, &config.reverse) {
            reverse.push(Err("the server cannot be PeekWire itself".to_owned()));
            continue;
        }
        let Reverse { port, target } = asked;
        let listen = SocketAddr::new(config.listen.ip(), *port);
        let listener = TcpListener::build(weak.clone()).bind_address(listen).await;
        let addr = match &listener {
            Ok(listener) => listener.local_addr().map_err(|e| e.to_string()),
            Err(error) => Err(format!("{error:#}")),
        };
        reverse.push(addr);
        let Ok(listener) = listener else { continue };
        let rebase = RebaseLayer {
            target: target.trim().into(),
            devices: config.devices.clone(),
        };
        let server =
            HttpServer::auto(weak.clone()).service(Arc::new(rebase.into_layer(answer.clone())));
        // Applications may also speak TLS with it, if they accept our certificate.
        let secure = TlsAlone(TlsIntercept {
            alone: server.clone(),
            terminate: tls.terminate.clone(),
            server_tls: tls.server_tls.clone(),
            rejections: tls.rejections.clone(),
            devices: tls.devices.clone(),
            rules: tls.rules.clone(),
            recorder: tls.recorder.clone(),
            inner: (),
        });
        let serve = TlsPeekRouter::new(secure).with_fallback(server);
        scope.spawn_task(listener.serve(Accept {
            recorder: accept.recorder.clone(),
            own: accept.own.clone(),
            scope: accept.scope.clone(),
            inner: Arc::new(serve),
        }));
    }
    scope.spawn_task(listener.serve(Speaking {
        accept,
        socks: Arc::new(socks),
    }));

    Ok(ProxyHandle {
        addr,
        scope: Some(scope),
        sender: Sender {
            proxy: addr,
            ca: config.ca,
            own,
            scope: weak,
        },
        reverse,
    })
}

/// Gives every accepted connection an identity.
#[derive(Clone)]
struct Accept<S> {
    recorder: Arc<dyn Recorder>,
    own: OwnConnections,
    scope: WeakScope,
    inner: S,
}

impl<S> Accept<S> {
    fn identify(&self, stream: &TcpStream, guest: Option<String>) {
        let extensions = stream.extensions();
        let info = extensions.get_ref::<SocketInfo>();
        let peer = info.map(Peer::of);
        let addr: Option<SocketAddr> = info.map(|info| info.peer_addr().into());
        if let Some(peer) = peer {
            extensions.insert(Peer {
                guest: guest.is_some(),
                ..peer
            });
        }
        let own = addr.and_then(|addr| self.own.take(addr));
        let client = own.unwrap_or_else(ClientId::next);
        extensions.insert(Client(client));
        if own.is_some() {
            extensions.insert(Own);
        }
        if let Some(addr) = addr {
            self.recorder.record(Event::ClientConnected {
                client,
                addr,
                own: own.is_some(),
                guest,
            });
        }
    }
}

impl<S> Service<TcpStream> for Accept<S>
where
    S: Service<TcpStream, Output: Send + 'static, Error: Into<BoxError>>,
{
    type Output = ();
    type Error = BoxError;

    async fn serve(&self, stream: TcpStream) -> Result<(), BoxError> {
        self.identify(&stream, None);
        self.inner.serve(stream).await.map(drop).map_err(Into::into)
    }
}

/// Finds out by the first byte whether an application speaks HTTP or SOCKS5.
#[derive(Clone)]
struct Speaking<S, T, O> {
    accept: Accept<S>,
    socks: Arc<ServeSocks<T, O>>,
}

impl<S, T, O> Service<TcpStream> for Speaking<S, T, O>
where
    S: Service<TcpStream, Output: Send + 'static, Error: Into<BoxError>>,
    T: Service<BridgeIo<Upgraded, TcpStream>, Output = (), Error: Into<BoxError>> + Clone,
    O: Service<Upgraded, Output = (), Error: Into<BoxError>> + Clone,
{
    type Output = ();
    type Error = BoxError;

    async fn serve(&self, mut stream: TcpStream) -> Result<(), BoxError> {
        let mut first = [0];
        // Browsers open connections in advance. They must not delay the end.
        tokio::select! {
            peeked = stream.stream.peek(&mut first) => { peeked?; }
            () = self.accept.scope.cancelled() => return Ok(()),
        }
        if first == [socks::VERSION] {
            let asked = socks::read_request(&mut stream).await?;
            let guest = asked.as_ref().and_then(|asked| asked.guest.clone());
            self.accept.identify(&stream, guest);
            let Some(asked) = asked else { return Ok(()) };
            self.socks.serve(stream, asked).await
        } else {
            self.accept.serve(stream).await
        }
    }
}

fn client_config(
    roots: Option<Vec<CertificateDer<'static>>>,
) -> Result<ClientConfig, rustls::Error> {
    let builder = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?;
    let builder = match roots {
        None => builder.with_platform_verifier()?,
        Some(roots) => {
            let mut store = RootCertStore::empty();
            for root in roots {
                store.add(root)?;
            }
            builder.with_root_certificates(store)
        }
    };
    Ok(builder.with_no_client_auth())
}
