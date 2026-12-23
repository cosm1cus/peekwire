use std::{sync::Arc, time::Duration};

use rama::{
    Service,
    error::BoxError,
    extensions::{Extension, Extensions, ExtensionsRef},
    graceful::{Cause, enter_scope},
    http::{
        Request, Response, StatusCode,
        layer::upgrade::{UpgradeOutput, UpgradeResponse, Upgraded},
        service::web::response::IntoResponse,
    },
    io::{
        Bridge, BridgeIo, Io,
        peek::{PeekAction, PeekPolicy, PeekPolicyProvider},
    },
    net::{
        ConnectorTargetInputExt, Protocol,
        client::{ConnectRequest, ConnectionErrorKind, ConnectorService, ConnectorTarget},
        proxy::{IoForwardError, IoForwardService},
    },
    tcp::TcpStream,
};
use tokio::time::timeout;

use crate::{
    connect::{Connector, Quiet, ServerSide, client, target},
    devices::{Devices, Peer},
    event::{ClientCertificate, Event, FlowId, Recorder, TunnelReason},
    hosts::HostList,
    local::OUR_HOST,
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

/// What to do if a server hangs up before the application has sent anything.
///
/// The application should notice, too, and connect again. But a server that got
/// no certificate hangs up at once, and only a request can show the user why.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AwaitRequest;

impl<I, E> PeekPolicyProvider<BridgeIo<I, E>> for AwaitRequest
where
    I: ExtensionsRef,
{
    fn peek_policy(&self, bridge: &BridgeIo<I, E>) -> PeekPolicy {
        let side = bridge.ingress.extensions().get_ref::<ServerSide>();
        let tls = side.and_then(|side| side.connection.tls.as_ref());
        if tls.is_some_and(|tls| tls.client_certificate == ClientCertificate::Missing) {
            PeekPolicy::FAIL_OPEN
                .with_egress_closed_idle(PeekAction::Wait)
                .with_egress_closed_partial(PeekAction::Wait)
        } else {
            PeekPolicy::FAIL_OPEN
        }
    }
}

/// Put on tunnels that nobody may look into.
#[derive(Debug, Clone, Copy, Extension)]
struct PassOn(TunnelReason);

/// How long to wait for a server that rules may not even need.
const SHORT_WAIT: Duration = Duration::from_secs(5);

const LOCKED_OUT: Cause = Cause::Reason("the device was locked out");

/// Where a tunnel leads.
pub(crate) enum Way {
    /// To its server. Nobody may look inside if there is a reason.
    Server(TcpStream, Option<TunnelReason>),
    /// Only to us. Rules or our own pages answer.
    Alone,
}

/// Opens tunnels. The server is connected first, so that an application learns
/// at once if it cannot be reached.
#[derive(Clone)]
pub(crate) struct OpenTunnel<S, O> {
    pub(crate) connector: Connector,
    pub(crate) bypass: Arc<HostList>,
    pub(crate) rejections: Arc<Rejections>,
    pub(crate) devices: Arc<Devices>,
    pub(crate) tunnel: S,
    /// Serves an application without a connection to its server.
    pub(crate) alone: O,
}

impl<S, O> OpenTunnel<S, O> {
    /// Connect to the server, if it is needed. On failure, there is no tunnel.
    pub(crate) async fn open(
        &self,
        target: &ConnectorTarget,
        extensions: &Extensions,
    ) -> Result<Way, ConnectionErrorKind> {
        let (host, port) = (target.host().to_string(), target.port());
        if host.eq_ignore_ascii_case(OUR_HOST) {
            return Ok(Way::Alone);
        }
        let pass_on = self.pass_on(extensions, &host).await;
        let rules = &self.connector.rules;
        if pass_on.is_none() && rules.replaces(&host, port) {
            return Ok(Way::Alone);
        }
        let is_final = pass_on.is_some() || !rules.may_answer(&host);
        let extensions = extensions.fork();
        let mut limit = Duration::MAX;
        if !is_final {
            extensions.insert(Quiet);
            limit = SHORT_WAIT;
        }
        let connect = ConnectRequest::for_target(target.clone(), extensions);
        match timeout(limit, self.connector.connect(connect)).await {
            Ok(Ok(established)) => Ok(Way::Server(established.conn, pass_on)),
            Ok(Err(error)) if is_final => Err(error.kind()),
            Ok(Err(_)) | Err(_) => Ok(Way::Alone),
        }
    }

    /// Relay until one side ends, or the user locks the device out.
    pub(crate) async fn serve_way(&self, way: Way, ingress: Upgraded) -> Result<(), BoxError>
    where
        S: Service<BridgeIo<Upgraded, TcpStream>, Output = (), Error: Into<BoxError>>,
        O: Service<Upgraded, Output = (), Error: Into<BoxError>>,
    {
        let peer = Peer::from(ingress.extensions());
        let scope = enter_scope(ingress.extensions())?;
        let serve = async {
            match way {
                Way::Server(egress, pass_on) => {
                    if let Some(reason) = pass_on {
                        ingress.extensions().insert(PassOn(reason));
                    }
                    let bridge = Bridge::io(ingress, egress);
                    self.tunnel.serve(bridge).await.map_err(Into::into)
                }
                Way::Alone => self.alone.serve(ingress).await.map_err(Into::into),
            }
        };
        tokio::pin!(serve);
        tokio::select! {
            result = &mut serve => return result,
            () = self.devices.locked_out(peer) => scope.abort(LOCKED_OUT),
        }
        // Everything inside ends now, and records that it did.
        serve.await
    }

    async fn pass_on(&self, extensions: &Extensions, host: &str) -> Option<TunnelReason> {
        let trusts = self.devices.trusts(Peer::from(extensions));
        // Our own requests accept our certificate everywhere.
        if extensions.get_ref::<Own>().is_some() {
            None
        } else if self.bypass.contains(host) {
            Some(TunnelReason::Bypassed)
        } else if self.rejections.leaves_out(client(extensions)).await {
            Some(TunnelReason::OtherApp)
        } else if (self.rejections)
            .contains(client(extensions), trusts, host)
            .await
        {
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
        let way = self.open(&target, req.extensions()).await.map_err(|kind| {
            respond(match kind {
                ConnectionErrorKind::Timeout => StatusCode::GATEWAY_TIMEOUT,
                _ => StatusCode::BAD_GATEWAY,
            })
        })?;
        let response = UpgradeResponse::new(req, respond(StatusCode::OK)).with_extension(target);
        let this = self.clone();
        Ok(response
            .with_handler(move |upgraded| async move { this.serve_way(way, upgraded).await }))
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
