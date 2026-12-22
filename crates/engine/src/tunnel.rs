use std::{sync::Arc, time::Duration};

use rama::{
    Service,
    error::BoxError,
    extensions::{Extension, Extensions, ExtensionsRef},
    http::{
        Request, Response, StatusCode,
        layer::upgrade::{UpgradeOutput, UpgradeResponse, Upgraded},
        service::web::response::IntoResponse,
    },
    io::{Bridge, BridgeIo, Io},
    net::{
        ConnectorTargetInputExt, Protocol,
        client::{ConnectRequest, ConnectionErrorKind, ConnectorService},
        proxy::{IoForwardError, IoForwardService},
    },
    tcp::TcpStream,
};
use tokio::time::timeout;

use crate::{
    connect::{Connector, Quiet, ServerSide, client, target},
    event::{Event, FlowId, Recorder, TunnelReason},
    hosts::HostList,
    rejection::Rejections,
    send::Own,
};

/// Passes bytes on and records only that it happened.
#[derive(Clone)]
pub(crate) struct Forward {
    pub(crate) recorder: Arc<dyn Recorder>,
    pub(crate) reason: TunnelReason,
    pub(crate) io: IoForwardService,
}

impl<I, E> Service<BridgeIo<I, E>> for Forward
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
{
    type Output = ();
    type Error = IoForwardError;

    async fn serve(&self, bridge: BridgeIo<I, E>) -> Result<(), IoForwardError> {
        let id = FlowId::next();
        let extensions = bridge.ingress.extensions();
        self.recorder.record(Event::TunnelOpened {
            id,
            client: client(extensions),
            target: target(extensions.get_ref()),
            reason: self.reason,
            server: extensions
                .get_ref::<ServerSide>()
                .map(|side| side.connection.clone()),
        });
        let result = self.io.serve(bridge).await;
        let (to_server, to_client) = match &result {
            Ok(outcome) => (outcome.bytes_l_to_r(), outcome.bytes_r_to_l()),
            Err(error) => (error.bytes_l_to_r(), error.bytes_r_to_l()),
        };
        self.recorder.record(Event::TunnelClosed {
            id,
            to_server,
            to_client,
        });
        result.map(drop)
    }
}

/// Put on tunnels that nobody may look into.
#[derive(Debug, Clone, Copy, Extension)]
struct PassOn(TunnelReason);

/// How long to wait for a server that rules may not even need.
const SHORT_WAIT: Duration = Duration::from_secs(5);

/// Opens tunnels. The server is connected first, so that an application learns
/// at once if it cannot be reached.
#[derive(Clone)]
pub(crate) struct OpenTunnel<S, O> {
    pub(crate) connector: Connector,
    pub(crate) bypass: Arc<HostList>,
    pub(crate) rejections: Arc<Rejections>,
    pub(crate) tunnel: S,
    /// Serves an application without a connection to its server.
    pub(crate) alone: O,
}

impl<S, O> OpenTunnel<S, O> {
    async fn pass_on(&self, extensions: &Extensions, host: &str) -> Option<TunnelReason> {
        // Our own requests accept our certificate everywhere.
        if extensions.get_ref::<Own>().is_some() {
            None
        } else if self.bypass.contains(host) {
            Some(TunnelReason::Bypassed)
        } else if self.rejections.contains(client(extensions), host).await {
            Some(TunnelReason::Rejected)
        } else {
            None
        }
    }
}

impl<S, O> Service<Request> for OpenTunnel<S, O>
where
    S: Service<BridgeIo<Upgraded, TcpStream>, Output = (), Error: Into<BoxError>> + Clone,
    O: Service<Upgraded, Output = (), Error: Into<BoxError>> + Clone,
{
    type Output = UpgradeOutput<Request, Response>;
    type Error = Response;

    async fn serve(&self, req: Request) -> Result<Self::Output, Response> {
        let respond = |status: StatusCode| status.into_response();
        let target = req
            .connector_target_with_default_port(Protocol::HTTP_DEFAULT_PORT)
            .ok_or_else(|| respond(StatusCode::BAD_REQUEST))?;
        let (host, port) = (target.host().to_string(), target.port());
        let pass_on = self.pass_on(req.extensions(), &host).await;
        let rules = &self.connector.rules;
        let is_needed = pass_on.is_some() || !rules.replaces(&host, port);
        let is_final = pass_on.is_some() || !rules.may_answer(&host);

        let extensions = req.extensions().fork();
        let mut limit = Duration::MAX;
        if !is_final {
            extensions.insert(Quiet);
            limit = SHORT_WAIT;
        }
        let connected = if is_needed {
            let connect = ConnectRequest::for_target(target.clone(), extensions);
            let connecting = self.connector.connect(connect);
            match timeout(limit, connecting).await {
                Ok(Ok(established)) => Some(established.conn),
                Ok(Err(error)) if is_final => {
                    return Err(respond(match error.kind() {
                        ConnectionErrorKind::Timeout => StatusCode::GATEWAY_TIMEOUT,
                        _ => StatusCode::BAD_GATEWAY,
                    }));
                }
                Ok(Err(_)) | Err(_) => None,
            }
        } else {
            None
        };

        let response = UpgradeResponse::new(req, respond(StatusCode::OK)).with_extension(target);
        Ok(match connected {
            Some(egress) => {
                let tunnel = self.tunnel.clone();
                let response = match pass_on {
                    Some(reason) => response.with_extension(PassOn(reason)),
                    None => response,
                };
                response.with_handler(move |upgraded| async move {
                    let bridge = Bridge::io(upgraded, egress);
                    tunnel.serve(bridge).await.map_err(Into::into)
                })
            }
            None => {
                let alone = self.alone.clone();
                response.with_handler(move |upgraded| async move {
                    alone.serve(upgraded).await.map_err(Into::into)
                })
            }
        })
    }
}

/// The start of every tunnel to a server: decides whether to look inside.
#[derive(Clone)]
pub(crate) struct TunnelEntry<S> {
    pub(crate) forward: Forward,
    pub(crate) inner: S,
}

impl<S, I, E> Service<BridgeIo<I, E>> for TunnelEntry<S>
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
    S: Service<BridgeIo<I, E>, Output = ()>,
{
    type Output = ();
    type Error = S::Error;

    async fn serve(&self, bridge: BridgeIo<I, E>) -> Result<(), S::Error> {
        let ingress = bridge.ingress.extensions();
        if let Some(side) = bridge.egress.extensions().get_ref::<ServerSide>().cloned() {
            ingress.insert(side);
        }
        if let Some(PassOn(reason)) = ingress.get_ref::<PassOn>().copied() {
            let forward = Forward {
                reason,
                ..self.forward.clone()
            };
            if let Err(error) = forward.serve(bridge).await {
                tracing::debug!(%error, "bypassed tunnel ended");
            }
            return Ok(());
        }
        self.inner.serve(bridge).await
    }
}
