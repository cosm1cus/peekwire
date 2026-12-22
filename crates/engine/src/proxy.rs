use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use rama::{
    Layer, Service,
    error::BoxError,
    extensions::ExtensionsRef,
    graceful::{Cause, Scope},
    http::{
        client::EasyHttpWebClient,
        layer::{
            map_response_body::MapResponseBodyLayer,
            remove_header::{RemoveRequestHeaderLayer, RemoveResponseHeaderLayer},
            upgrade::{UpgradeLayer, mitm::HttpUpgradeMitmRelayLayer},
        },
        matcher::MethodMatcher,
        proxy::mitm::{DefaultErrorResponse, HttpMitmRelay},
        server::HttpServer,
        ws::handshake::matcher::HttpWebSocketRelayServiceRequestMatcher,
    },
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
    event::{ClientId, Event, Recorder, TunnelReason},
    hosts::HostList,
    local::LocalPageLayer,
    rejection::Rejections,
    rules::Rules,
    send::{Own, OwnConnections, Sender},
    tls::{Terminate, TlsAlone, TlsIntercept},
    tunnel::{Forward, OpenTunnel, TunnelEntry},
};

const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

pub struct ProxyConfig {
    /// Keep this on loopback unless the user explicitly allows other devices.
    pub listen: SocketAddr,
    pub ca: Arc<CertAuthority>,
    pub bypass: Arc<HostList>,
    pub rejections: Arc<Rejections>,
    pub rules: Arc<Rules>,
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
}

impl ProxyHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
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
    let client_config = Arc::new(client_config(config.server_roots)?);
    let scope = Scope::new().with_grace(SHUTDOWN_GRACE);
    let weak = scope.clone_weak();

    let listener = TcpListener::build(weak.clone())
        .bind_address(config.listen)
        .await
        .map_err(|source| StartError::Listen {
            addr: config.listen,
            source,
        })?;
    let addr = listener.local_addr()?;

    let connector = Connector {
        recorder: recorder.clone(),
        rules: config.rules.clone(),
    };
    // For requests that do not use the server connection of a tunnel.
    let outside = EasyHttpWebClient::connector_builder(weak.clone())
        .with_custom_tcp_connector(RequestConnector {
            connector: connector.clone(),
            client_config: client_config.clone(),
        })
        .without_dns_connector()
        .without_proxy_support()
        .without_tls_support()
        .with_default_http_connector()
        .without_connection_pool()
        .build_client();
    let web_socket = HttpUpgradeMitmRelayLayer::new(
        weak.clone(),
        HttpWebSocketRelayServiceRequestMatcher::new(RelayWebSocket::new(recorder.clone())),
    );
    let capture = CaptureLayer {
        recorder: recorder.clone(),
        rules: config.rules.clone(),
        outside: None,
    };
    // For everything that arrives without a server connection of its own.
    let alone = HttpServer::auto(weak.clone()).service(Arc::new(
        (
            ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
            MapResponseBodyLayer::new_boxed_streaming_body(),
            RemoveRequestHeaderLayer::hop_by_hop(),
            RemoveResponseHeaderLayer::hop_by_hop(),
            capture.clone(),
            web_socket.clone(),
            ArcLayer::new(),
        )
            .into_layer(outside.clone()),
    ));

    let relay = HttpMitmRelay::new(weak.clone()).with_http_middleware((
        ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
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
    let tunnelled = HttpPeekRouter::new(relay).with_fallback(forward(TunnelReason::NotHttp));
    let tls = TlsIntercept {
        terminate: Terminate {
            ca: config.ca.clone(),
            provider: client_config.crypto_provider().clone(),
        },
        client_config,
        rejections: config.rejections.clone(),
        rules: config.rules,
        recorder: recorder.clone(),
        inner: tunnelled.clone(),
        alone: alone.clone(),
    };
    let connect = OpenTunnel {
        connector,
        bypass: config.bypass,
        rejections: config.rejections,
        alone: Arc::new(
            ConsumeErrLayer::trace_as_debug()
                .into_layer(TlsPeekRouter::new(TlsAlone(tls.clone())).with_fallback(alone)),
        ),
        tunnel: Arc::new(ConsumeErrLayer::trace_as_debug().into_layer(TunnelEntry {
            forward: forward(TunnelReason::Bypassed),
            inner: TlsPeekRouter::new(tls).with_fallback(tunnelled),
        })),
    };
    // Requests for http:// URLs arrive whole instead of through a tunnel.
    let http = HttpServer::auto(weak.clone()).service(Arc::new(
        (
            UpgradeLayer::new(weak.clone(), MethodMatcher::CONNECT, connect),
            ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
            MapResponseBodyLayer::new_boxed_streaming_body(),
            LocalPageLayer(config.ca.clone()),
            capture,
            RemoveRequestHeaderLayer::hop_by_hop(),
            RemoveResponseHeaderLayer::hop_by_hop(),
        )
            .into_layer(outside),
    ));
    let own = OwnConnections::default();
    scope.spawn_task(listener.serve(Accept {
        recorder,
        own: own.clone(),
        inner: http,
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
    })
}

/// Gives every accepted connection an identity.
#[derive(Clone)]
struct Accept<S> {
    recorder: Arc<dyn Recorder>,
    own: OwnConnections,
    inner: S,
}

impl<S: Service<TcpStream>> Service<TcpStream> for Accept<S> {
    type Output = S::Output;
    type Error = S::Error;

    async fn serve(&self, stream: TcpStream) -> Result<S::Output, S::Error> {
        let addr: Option<SocketAddr> = stream
            .extensions()
            .get_ref::<SocketInfo>()
            .map(|info| info.peer_addr().into());
        let own = addr.and_then(|addr| self.own.take(addr));
        let client = own.unwrap_or_else(ClientId::next);
        stream.extensions().insert(Client(client));
        if own.is_some() {
            stream.extensions().insert(Own);
        }
        if let Some(addr) = addr {
            self.recorder.record(Event::ClientConnected {
                client,
                addr,
                own: own.is_some(),
            });
        }
        self.inner.serve(stream).await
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
