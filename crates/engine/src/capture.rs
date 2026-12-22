use std::{convert::Infallible, sync::Arc};

use rama::{
    Layer, Service,
    extensions::{Extension, Extensions, ExtensionsRef},
    http::{
        Body, HeaderMap, Request, Response,
        layer::upgrade::mitm::HttpUpgradeMitmRelayExtensions,
        ws::handshake::mitm::{
            WebSocketRelayDirection, WebSocketRelayInput, WebSocketRelayMessage,
            WebSocketRelayOutput, WebSocketRelayService,
        },
    },
    io::{BridgeIo, Io},
};

use crate::{
    connect::{ServerSide, ServerSlot, client},
    event::{Direction, Event, FlowId, Header, Opened, Payload, Recorder},
    tap::Tap,
};

/// Ties later WebSocket messages to the request that opened the socket.
#[derive(Debug, Clone, Copy, Extension)]
struct FlowTag(FlowId);

/// Set on client connections whose TLS we terminate.
#[derive(Debug, Clone, Copy, Extension)]
pub(crate) struct Intercepted;

/// The full URL. Inside a tunnel, HTTP/1 requests only carry the path.
fn absolute_uri(req: &Request) -> String {
    let uri = req.uri().to_string();
    let host = req.headers().get("host").and_then(|h| h.to_str().ok());
    match host {
        Some(host) if uri.starts_with('/') => {
            let secure = req.extensions().get_ref::<Intercepted>().is_some();
            format!("{}://{host}{uri}", if secure { "https" } else { "http" })
        }
        _ => uri,
    }
}

/// If this message leads to an upgrade, make `id` readable on the upgraded stream.
fn tag_upgrade(extensions: &Extensions, id: FlowId) {
    extensions
        .self_get_ref_or_insert(HttpUpgradeMitmRelayExtensions::default)
        .0
        .insert(FlowTag(id));
}

/// Records each exchange without buffering or changing it.
#[derive(Clone)]
pub(crate) struct CaptureLayer(pub(crate) Arc<dyn Recorder>);

impl<S> Layer<S> for CaptureLayer {
    type Service = Capture<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Capture {
            inner,
            recorder: self.0.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Capture<S> {
    inner: S,
    recorder: Arc<dyn Recorder>,
}

impl<S> Service<Request> for Capture<S>
where
    S: Service<Request, Output = Response>,
    S::Error: std::fmt::Display,
{
    type Output = Response;
    type Error = S::Error;

    async fn serve(&self, req: Request) -> Result<Response, S::Error> {
        let id = FlowId::next();
        tag_upgrade(req.extensions(), id);
        // Inside a tunnel the server connection is already open.
        let server = req.extensions().get_ref::<ServerSide>();
        let mut server_use = server.map(|side| side.start_use(Opened::Before));
        let slot = ServerSlot::default();
        if server.is_none() {
            req.extensions().insert(slot.clone());
        }
        self.recorder.record(Event::Request {
            id,
            client: client(req.extensions()),
            method: req.method().to_string(),
            uri: absolute_uri(&req),
            version: format!("{:?}", req.version()),
            headers: headers(req.headers()),
        });
        let req = req.map(|body| self.tap(body, id, Direction::ToServer));

        let result = self.inner.serve(req).await;
        if server_use.is_none() {
            server_use = slot.0.get().map(|side| side.start_use(Opened::During));
        }
        match result {
            Ok(res) => {
                tag_upgrade(res.extensions(), id);
                self.recorder.record(Event::Response {
                    id,
                    status: res.status().as_u16(),
                    version: format!("{:?}", res.version()),
                    headers: headers(res.headers()),
                    server: server_use,
                });
                Ok(res.map(|body| self.tap(body, id, Direction::ToClient)))
            }
            Err(error) => {
                self.recorder.record(Event::Failed {
                    id,
                    error: format!("{error:#}"),
                    server: server_use,
                });
                Err(error)
            }
        }
    }
}

impl<S> Capture<S> {
    fn tap(&self, body: Body, id: FlowId, direction: Direction) -> Body {
        Body::new(Tap::new(body, self.recorder.clone(), id, direction))
    }
}

fn headers(map: &HeaderMap) -> Vec<Header> {
    // `iter` would group repeated names together.
    map.ordered_iter()
        .map(|(name, value)| Header {
            name: name.as_original_str().into_owned(),
            value: bytes::Bytes::copy_from_slice(value.as_bytes()),
        })
        .collect()
}

/// Relays a WebSocket and records its messages and when it was closed.
#[derive(Clone)]
pub(crate) struct RelayWebSocket {
    recorder: Arc<dyn Recorder>,
    relay: WebSocketRelayService<CaptureMessages>,
}

impl RelayWebSocket {
    pub(crate) fn new(recorder: Arc<dyn Recorder>) -> Self {
        Self {
            relay: WebSocketRelayService::new(CaptureMessages(recorder.clone())),
            recorder,
        }
    }
}

impl<I, E> Service<BridgeIo<I, E>> for RelayWebSocket
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
{
    type Output = ();
    type Error = Infallible;

    async fn serve(&self, bridge: BridgeIo<I, E>) -> Result<(), Infallible> {
        let tag = bridge.ingress.extensions().get_ref::<FlowTag>().copied();
        self.relay.serve(bridge).await?;
        if let Some(FlowTag(id)) = tag {
            self.recorder.record(Event::WebSocketClosed { id });
        }
        Ok(())
    }
}

/// Records WebSocket messages and passes them on unchanged.
#[derive(Clone)]
struct CaptureMessages(Arc<dyn Recorder>);

impl Service<WebSocketRelayInput> for CaptureMessages {
    type Output = WebSocketRelayOutput;
    type Error = Infallible;

    async fn serve(&self, input: WebSocketRelayInput) -> Result<Self::Output, Infallible> {
        self.0.record(Event::WebSocketMessage {
            id: input.extensions().get_ref::<FlowTag>().map(|tag| tag.0),
            direction: match input.direction {
                WebSocketRelayDirection::Ingress => Direction::ToServer,
                WebSocketRelayDirection::Egress => Direction::ToClient,
            },
            payload: match &input.message {
                WebSocketRelayMessage::Text(text) => Payload::Text(text.as_str().to_owned()),
                WebSocketRelayMessage::Binary(data) => Payload::Binary(data.clone()),
            },
        });
        Ok(input.into())
    }
}
