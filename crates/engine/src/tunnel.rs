use std::sync::Arc;

use rama::{
    Service,
    extensions::ExtensionsRef,
    io::{BridgeIo, Io},
    net::{
        client::ConnectorTarget,
        proxy::{IoForwardError, IoForwardService},
    },
};

use crate::{
    bypass::BypassList,
    connect::{ServerSide, client, target},
    event::{Event, FlowId, Recorder, TunnelReason},
    rejection::Rejections,
    send::is_own,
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

/// The start of every tunnel: decides whether to look inside.
#[derive(Clone)]
pub(crate) struct TunnelEntry<S> {
    pub(crate) bypass: Arc<BypassList>,
    pub(crate) rejections: Arc<Rejections>,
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
        let host = ingress
            .get_ref::<ConnectorTarget>()
            .map(|target| target.host().to_string());
        // Our own requests accept our certificate everywhere.
        let reason = match host.filter(|_| !is_own(&bridge.ingress)) {
            Some(host) if self.bypass.contains(&host) => Some(TunnelReason::Bypassed),
            Some(host) if self.rejections.contains(client(ingress), &host).await => {
                Some(TunnelReason::Rejected)
            }
            _ => None,
        };
        if let Some(reason) = reason {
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
