//! What an application notices when a server closes its connection.
//!
//! Servers close connections that were idle for a few seconds. An application
//! that sees it opens another one before its next request. If its side stayed
//! open, that request would go nowhere.

use std::{
    io::{self, IoSlice},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use rama::{
    Layer, Service,
    error::{BoxError, error_chain},
    extensions::{Extensions, ExtensionsRef},
    graceful::{Cause, Scope, WeakScope, enter_scope},
    http::{
        HeaderValue, Request, Response, Version, conn::TargetHttpVersion, core, header::CONNECTION,
        proxy::mitm::DefaultErrorResponse,
    },
    io::{Bridge, BridgeIo, Io},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::connect::ServerSide;

const SERVER_CLOSED: Cause = Cause::Reason("the server closed its connection");
/// Many servers close right after an answer. What is left of it goes out as it
/// is in this time. A later answer gets a header that tells of the end.
const LAST_ANSWER: Duration = Duration::from_millis(100);

/// Closes the connection of an application when that of its server is gone.
/// An answer that is still on its way arrives first.
///
/// With HTTP/2, the relay in `inner` does this by itself.
#[derive(Clone)]
pub(crate) struct FollowServer<S>(pub(crate) S);

impl<S, I, E> Service<BridgeIo<I, E>> for FollowServer<S>
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
    S: Service<BridgeIo<I, Followed<E>>, Output = (), Error: Into<BoxError>>,
{
    type Output = ();
    type Error = BoxError;

    async fn serve(&self, Bridge { ingress, egress }: BridgeIo<I, E>) -> Result<(), BoxError> {
        let version = egress.extensions().get_ref::<TargetHttpVersion>();
        let is_http2 = version.is_some_and(|version| version.0 == Version::HTTP_2);
        let connection = Scope::new();
        // Held until the end, because a scope that nobody holds takes no work.
        let _held = if is_http2 {
            None
        } else {
            let scope = enter_scope(ingress.extensions())?;
            Some(scope.with_delayed_signal(connection.cancelled(), LAST_ANSWER))
        };
        let egress = Followed {
            inner: egress.into_inner(),
            connection: connection.into_weak_scope(),
        };
        let bridge = Bridge::io(ingress.into_inner(), egress);
        self.0.serve(bridge).await.map_err(Into::into)
    }
}

/// A server connection. Whoever uses it drops it once it is closed.
pub(crate) struct Followed<E> {
    inner: E,
    connection: WeakScope,
}

impl<E> Drop for Followed<E> {
    fn drop(&mut self) {
        self.connection.cancel(SERVER_CLOSED);
    }
}

impl<E: ExtensionsRef> ExtensionsRef for Followed<E> {
    fn extensions(&self) -> &Extensions {
        self.inner.extensions()
    }
}

impl<E: AsyncRead + Unpin> AsyncRead for Followed<E> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<E: AsyncWrite + Unpin> AsyncWrite for Followed<E> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Tells an application in a tunnel that its request failed.
#[derive(Clone)]
pub(crate) struct ReportFailuresLayer;

impl<S> Layer<S> for ReportFailuresLayer {
    type Service = ReportFailures<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ReportFailures(inner)
    }
}

#[derive(Clone)]
pub(crate) struct ReportFailures<S>(S);

impl<S> Service<Request> for ReportFailures<S>
where
    S: Service<Request, Output = Response, Error: Into<BoxError>>,
{
    type Output = Response;
    type Error = BoxError;

    async fn serve(&self, req: Request) -> Result<Response, BoxError> {
        let is_http1 = req.version() < Version::HTTP_2;
        let side = req.extensions().get_ref::<ServerSide>().cloned();
        let error = match self.0.serve(req).await {
            Ok(response) => return Ok(response),
            Err(error) => error.into(),
        };
        tracing::debug!(%error, "request in a tunnel failed");
        // The request may have crossed with the end of an idle connection. As
        // the application knows this, it asks again, but only if it gets no
        // answer. The relay closes its connection after an error.
        if is_http1 && side.is_some_and(|side| side.has_answered()) && is_closed(&error) {
            return Err(error);
        }
        let mut response = Response::from(DefaultErrorResponse::new());
        if is_http1 {
            // The server connection cannot be used again.
            let close = HeaderValue::from_static("close");
            response.headers_mut().insert(CONNECTION, close);
        }
        Ok(response)
    }
}

/// Whether the server closed the connection instead of answering.
fn is_closed(error: &BoxError) -> bool {
    error_chain(error.as_ref())
        .filter_map(|error| error.downcast_ref::<core::Error>())
        .any(|error| error.is_canceled() || error.is_closed() || error.is_incomplete_message())
}
