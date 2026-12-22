use std::sync::Arc;

use rama::{
    Layer, Service,
    http::{Body, HeaderValue, Request, Response, StatusCode, header::CONTENT_TYPE},
};

use crate::ca::CertAuthority;

const CERT_PATH: &str = "/peekwire-ca.pem";
const PAGE: &str = "<!doctype html><meta charset=utf-8><title>PeekWire</title>\
<h1>PeekWire is running</h1>\
<p><a href=/peekwire-ca.pem>Download the root certificate</a></p>";

/// Answers requests meant for the proxy itself. Passing them on would send
/// them back here without end.
#[derive(Clone)]
pub(crate) struct LocalPageLayer(pub(crate) Arc<CertAuthority>);

impl<S> Layer<S> for LocalPageLayer {
    type Service = LocalPage<S>;

    fn layer(&self, inner: S) -> Self::Service {
        LocalPage {
            ca: self.0.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub(crate) struct LocalPage<S> {
    ca: Arc<CertAuthority>,
    inner: S,
}

impl<S: Service<Request, Output = Response>> Service<Request> for LocalPage<S> {
    type Output = Response;
    type Error = S::Error;

    async fn serve(&self, req: Request) -> Result<Response, S::Error> {
        // Requests to be passed on carry a full URL.
        let uri = req.uri().to_string();
        if !uri.starts_with('/') {
            return self.inner.serve(req).await;
        }
        let (status, kind, body) = match uri.as_str() {
            "/" => (StatusCode::OK, "text/html", PAGE.to_owned()),
            CERT_PATH => (
                StatusCode::OK,
                "application/x-x509-ca-cert",
                self.ca.cert_pem().to_owned(),
            ),
            _ => (StatusCode::NOT_FOUND, "text/plain", "Not found".to_owned()),
        };
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = status;
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        Ok(response)
    }
}
