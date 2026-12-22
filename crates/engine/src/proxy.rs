use std::{
    convert::Infallible,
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
        client::EasyHttpWebClient,
        layer::{
            map_response_body::MapResponseBodyLayer,
            remove_header::{RemoveRequestHeaderLayer, RemoveResponseHeaderLayer},
            upgrade::{EagerHttpProxyConnector, UpgradeLayer, mitm::HttpUpgradeMitmRelayLayer},
        },
        matcher::MethodMatcher,
        proxy::mitm::{DefaultErrorResponse, HttpMitmRelay},
        server::HttpServer,
        ws::handshake::matcher::HttpWebSocketRelayServiceRequestMatcher,
    },
    io::{BridgeIo, Io},
    layer::{ArcLayer, ConsumeErrLayer},
    net::{http::server::HttpPeekRouter, proxy::IoForwardService, stream::SocketInfo},
    tcp::{TcpStream, server::TcpListener},
    tls::server::TlsPeekRouter,
};
use rustls::{ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::CertificateDer};
use rustls_platform_verifier::BuilderVerifierExt;

use crate::{
    bypass::BypassList,
    ca::CertAuthority,
    capture::{CaptureLayer, RelayWebSocket},
    connect::{Client, Connector},
    event::{ClientId, Event, Recorder, TunnelReason},
    local::LocalPageLayer,
    rejection::Rejections,
    send::{Own, OwnConnections, Sender},
    tls::TlsIntercept,
    tunnel::{Forward, TunnelEntry},
};

const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

pub struct ProxyConfig {
    /// Keep this on loopback unless the user explicitly allows other devices.
    pub listen: SocketAddr,
    pub ca: Arc<CertAuthority>,
    pub bypass: Arc<BypassList>,
    pub rejections: Arc<Rejections>,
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
    };
    let connect = EagerHttpProxyConnector::new(
        connector.clone(),
        tunnel(
            &weak,
            config.ca.clone(),
            config.bypass,
            config.rejections,
            client_config,
            recorder.clone(),
        ),
    );
    // Requests for http:// URLs arrive whole instead of through a tunnel.
    let plain_client = EasyHttpWebClient::connector_builder(weak.clone())
        .with_custom_tcp_connector(connector)
        .without_dns_connector()
        .without_proxy_support()
        .without_tls_support()
        .with_default_http_connector()
        .without_connection_pool()
        .build_client();
    let http = HttpServer::auto(weak.clone()).service(Arc::new(
        (
            UpgradeLayer::new(weak.clone(), MethodMatcher::CONNECT, connect),
            ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
            MapResponseBodyLayer::new_boxed_streaming_body(),
            LocalPageLayer(config.ca.clone()),
            CaptureLayer(recorder.clone()),
            RemoveRequestHeaderLayer::hop_by_hop(),
            RemoveResponseHeaderLayer::hop_by_hop(),
        )
            .into_layer(plain_client),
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

/// Handles the inside of a CONNECT tunnel: TLS, then HTTP, then raw bytes.
fn tunnel<I, E>(
    scope: &WeakScope,
    ca: Arc<CertAuthority>,
    bypass: Arc<BypassList>,
    rejections: Arc<Rejections>,
    client_config: Arc<ClientConfig>,
    recorder: Arc<dyn Recorder>,
) -> impl Service<BridgeIo<I, E>, Output = (), Error = Infallible> + Clone
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
{
    let web_socket = HttpUpgradeMitmRelayLayer::new(
        scope.clone(),
        HttpWebSocketRelayServiceRequestMatcher::new(RelayWebSocket::new(recorder.clone())),
    );
    let relay = HttpMitmRelay::new(scope.clone()).with_http_middleware((
        ConsumeErrLayer::trace_as_debug().with_response(DefaultErrorResponse::new()),
        MapResponseBodyLayer::new_boxed_streaming_body(),
        CaptureLayer(recorder.clone()),
        web_socket,
        ArcLayer::new(),
    ));
    let forward = |reason| Forward {
        recorder: recorder.clone(),
        reason,
        io: IoForwardService::new(scope.clone()),
    };
    let bypassed = forward(TunnelReason::Bypassed);
    let http = HttpPeekRouter::new(relay).with_fallback(forward(TunnelReason::NotHttp));
    let tls = TlsIntercept {
        ca,
        client_config,
        rejections: rejections.clone(),
        recorder,
        inner: http.clone(),
    };
    Arc::new(ConsumeErrLayer::trace_as_debug().into_layer(TunnelEntry {
        bypass,
        rejections,
        forward: bypassed,
        inner: TlsPeekRouter::new(tls).with_fallback(http),
    }))
}
