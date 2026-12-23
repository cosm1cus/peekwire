use std::{convert::Infallible, sync::Arc, time::Duration};

use peekwire_core::{Request as RequestParts, Url};
use rama::{
    Layer, Service,
    error::extra::OpaqueError,
    extensions::{Extension, Extensions, ExtensionsRef},
    http::{
        Body, Request, Response, Version,
        body::{StreamingBody, util::BodyExt},
        headers::HeaderMapExt,
        layer::{
            upgrade::mitm::HttpUpgradeMitmRelayExtensions,
            version_adapter::{
                ResponseVersionAdaptCtx, adapt_request_version, adapt_response_version,
            },
        },
        proto::ext::Protocol,
        proxy::mitm::DefaultErrorResponse,
        ws::handshake::mitm::{
            WebSocketRelayDirection, WebSocketRelayInput, WebSocketRelayMessage,
            WebSocketRelayOutput, WebSocketRelayService,
        },
    },
    io::{BridgeIo, Io},
    net::client::ConnectorTarget,
    service::BoxService,
};
use tokio::time::timeout;

use crate::{
    change::{Exchange, Next, headers},
    connect::{Route, ServerSide, ServerSlot, client},
    event::{Direction, Event, FlowId, Opened, Payload, Recorder, ServerUse},
    rejection::Rejections,
    rules::Rules,
    send::Own,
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

/// Sends requests to wherever their address says.
pub(crate) type Outside = BoxService<Request, Response, OpaqueError>;

/// Records each exchange and applies the rules to it. Without a matching rule,
/// nothing is changed or buffered.
#[derive(Clone)]
pub(crate) struct CaptureLayer {
    pub(crate) recorder: Arc<dyn Recorder>,
    pub(crate) rules: Arc<Rules>,
    /// For requests that rules send elsewhere. `None` if the inner service
    /// goes anywhere by itself.
    pub(crate) outside: Option<Outside>,
    /// For requests outside of tunnels, where nothing else asks whether the
    /// user chose to look only into another application.
    pub(crate) rejections: Option<Arc<Rejections>>,
}

impl CaptureLayer {
    async fn leaves_out(&self, req: &Request) -> bool {
        let extensions = req.extensions();
        match &self.rejections {
            Some(rejections) if extensions.get_ref::<Own>().is_none() => {
                rejections.leaves_out(client(extensions)).await
            }
            _ => false,
        }
    }
}

impl<S> Layer<S> for CaptureLayer {
    type Service = Capture<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Capture {
            inner,
            shared: self.clone(),
        }
    }
}

/// Records that an exchange failed if it is dropped before its answer came:
/// the application gave up, or its connection is gone.
struct Unanswered {
    id: FlowId,
    recorder: Arc<dyn Recorder>,
    server: Option<ServerUse>,
    is_over: bool,
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        if !self.is_over {
            self.recorder.record(Event::Failed {
                id: self.id,
                error: "It was cancelled before the answer came.".to_owned(),
                server: self.server.take(),
            });
        }
    }
}

#[derive(Clone)]
pub(crate) struct Capture<S> {
    inner: S,
    shared: CaptureLayer,
}

impl<S> Service<Request> for Capture<S>
where
    S: Service<Request, Output = Response>,
    S::Error: std::fmt::Display,
{
    type Output = Response;
    type Error = S::Error;

    async fn serve(&self, req: Request) -> Result<Response, S::Error> {
        if self.shared.leaves_out(&req).await {
            let url = absolute_uri(&req);
            return self.inner.serve(address(req, &url, &url)).await;
        }
        let recorder = &self.shared.recorder;
        let id = FlowId::next();
        tag_upgrade(req.extensions(), id);
        let request = RequestParts {
            method: req.method().to_string(),
            url: absolute_uri(&req),
            headers: headers(req.headers()),
            body: None,
        };
        recorder.record(Event::Request {
            id,
            client: client(req.extensions()),
            method: request.method.clone(),
            uri: request.url.clone(),
            version: format!("{:?}", req.version()),
            headers: request.headers.clone(),
        });
        let mut unanswered = Unanswered {
            id,
            recorder: recorder.clone(),
            server: None,
            is_over: false,
        };
        let asked_url = request.url.clone();
        let mut exchange = Exchange {
            id,
            plan: self.shared.rules.plan(&request.method, &request.url),
            rules: self.shared.rules.clone(),
            recorder: recorder.clone(),
            request,
            version: req.version(),
        };

        let next = exchange.on_request(req).await;
        let (delay, upload, download) = exchange.speed();
        tokio::time::sleep(delay).await;
        let mut server = None;
        let answer = match next {
            Next::Send(req) => {
                let is_elsewhere = !same_origin(&asked_url, &exchange.request.url);
                let slot = ServerSlot::default();
                // Inside a tunnel the server connection is already open.
                let side = req.extensions().get_ref::<ServerSide>().cloned();
                let side = side.filter(|_| self.shared.outside.is_some() && !is_elsewhere);
                server = side.as_ref().map(|side| side.start_use(Opened::Before));
                unanswered.server.clone_from(&server);
                if server.is_none() {
                    req.extensions().insert(slot.clone());
                }
                let req = req.map(|body| self.tap(upload.apply(body), id, Direction::ToServer));
                let result = match &self.shared.outside {
                    Some(outside) if is_elsewhere => {
                        serve_elsewhere(outside, req, &asked_url, &exchange.request.url).await
                    }
                    Some(_) => self.inner.serve(req).await.map_err(Failure::Inner),
                    None => {
                        let req = address(req, &asked_url, &exchange.request.url);
                        self.inner.serve(req).await.map_err(Failure::Inner)
                    }
                };
                if server.is_none() {
                    server = slot.0.get().map(|side| side.start_use(Opened::During));
                }
                if let Some(side) = side.filter(|_| result.is_ok()) {
                    side.note_answer();
                }
                match result {
                    Ok(res) => exchange.on_response(res).await.ok_or(Failure::Stopped),
                    Err(error) => Err(error),
                }
            }
            Next::Answer(res, unread) => {
                self.drain(unread, id);
                exchange.on_response(res).await.ok_or(Failure::Stopped)
            }
            Next::Refuse(res, unread) => {
                self.drain(unread, id);
                Ok(res)
            }
            Next::Stop => Err(Failure::Stopped),
        };
        unanswered.is_over = true;
        let error = match answer {
            Ok(res) => {
                tag_upgrade(res.extensions(), id);
                recorder.record(Event::Response {
                    id,
                    status: res.status().as_u16(),
                    version: format!("{:?}", res.version()),
                    headers: headers(res.headers()),
                    server,
                });
                return Ok(res.map(|b| self.tap(download.apply(b), id, Direction::ToClient)));
            }
            Err(error) => error,
        };
        recorder.record(Event::Failed {
            id,
            error: match &error {
                Failure::Inner(error) => format!("{error:#}"),
                Failure::Elsewhere(error) => error.clone(),
                Failure::Stopped => "You stopped it at a breakpoint.".to_owned(),
            },
            server,
        });
        match error {
            Failure::Inner(error) => Err(error),
            _ => Ok(DefaultErrorResponse::new().into()),
        }
    }
}

enum Failure<E> {
    /// Of the connection that the application opened.
    Inner(E),
    Elsewhere(String),
    Stopped,
}

fn same_origin(a: &str, b: &str) -> bool {
    let (a, b) = (Url::parse(a), Url::parse(b));
    a.zip(b).is_none_or(|(a, b)| a.same_origin(&b))
}

/// Send a request to another server than that of its tunnel. A WebSocket that
/// was asked for over HTTP/2 is opened over HTTP/1.1, which every server knows.
async fn serve_elsewhere<E>(
    outside: &Outside,
    mut req: Request,
    asked: &str,
    url: &str,
) -> Result<Response, Failure<E>> {
    let mut socket = None;
    if req.extensions().get_ref::<Protocol>().is_some() {
        let mut asked = ResponseVersionAdaptCtx::from_request(&req);
        adapt_request_version(&mut req, Version::HTTP_11)
            .map_err(|error| Failure::Elsewhere(format!("{error:#}")))?;
        asked.websocket_key = req.headers().typed_get();
        socket = Some(asked);
    }
    let result = outside.serve(address(req, asked, url)).await;
    let mut res = result.map_err(|error| Failure::Elsewhere(format!("{error:#}")))?;
    if let Some(asked) = socket {
        adapt_response_version(&mut res, &asked)
            .map_err(|error| Failure::Elsewhere(format!("{error:#}")))?;
    }
    Ok(res)
}

/// Write the whole address into a request, for a client that connects by it.
fn address(mut req: Request, asked: &str, url: &str) -> Request {
    if let Ok(uri) = url.parse() {
        *req.uri_mut() = uri;
    }
    if let Some(url) = Url::parse(url) {
        let place = format!("{}:{}", url.host, url.port);
        if let Ok(target) = place.parse::<ConnectorTarget>() {
            // Or the place that the tunnel leads to would count.
            req.extensions().insert(target);
        }
        // Hardly any server speaks HTTP/2 without TLS.
        let loses_tls = !url.secure && Url::parse(asked).is_some_and(|asked| asked.secure);
        let version = match req.version() {
            Version::HTTP_2 if loses_tls => Version::HTTP_11,
            version => version,
        };
        req.extensions().insert(Route {
            tls: url
                .secure
                .then(|| url.host.trim_matches(['[', ']']).to_owned()),
            version,
        });
    }
    req
}

impl<S> Capture<S> {
    fn tap(&self, body: Body, id: FlowId, direction: Direction) -> Body {
        Body::new(Tap::new(body, self.shared.recorder.clone(), id, direction))
    }

    /// Record a body that no server will read. The application may still be
    /// sending it, and could not use its connection again otherwise.
    fn drain(&self, body: Body, id: FlowId) {
        const PATIENCE: Duration = Duration::from_secs(60);
        let mut body = self.tap(body, id, Direction::ToServer);
        if !body.is_end_stream() {
            tokio::spawn(timeout(PATIENCE, async move {
                while let Some(Ok(_)) = body.frame().await {}
            }));
        }
    }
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
