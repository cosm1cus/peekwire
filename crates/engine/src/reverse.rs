use std::sync::Arc;

use peekwire_core::Url;
use rama::{
    Layer, Service,
    extensions::ExtensionsRef,
    http::{
        HeaderValue, Request, Response, StatusCode, Version,
        header::{HOST, LOCATION},
        service::web::response::IntoResponse,
    },
};

use crate::{
    capture::Intercepted,
    devices::{Devices, Peer},
    upstream::is_this_computer,
};

/// A port that stands in for a server, for applications that cannot use a
/// proxy but can be given another address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reverse {
    pub port: u16,
    /// Where requests go, such as `https://api.example.com`. May have a path,
    /// which is put in front of theirs.
    pub target: String,
}

impl Reverse {
    /// Tells what is wrong with the target.
    pub fn check(&self) -> Result<(), String> {
        let url = Url::parse(self.target.trim())
            .ok_or("the server must look like https://api.example.com")?;
        if url.path.contains(['?', '#']) {
            return Err("the server must not contain a query".to_owned());
        }
        if self.port == 0 {
            return Err("choose a port".to_owned());
        }
        Ok(())
    }
}

/// Whether requests to this port would come back to it, or to others that do,
/// and never leave.
pub(crate) fn is_endless(reverse: &Reverse, all: &[Reverse]) -> bool {
    let next = |from: &Reverse| {
        let target = Url::parse(from.target.trim())?;
        let is_here = is_this_computer(target.host);
        all.iter().find(|to| is_here && to.port == target.port)
    };
    let mut at = reverse;
    for _ in all {
        match next(at) {
            Some(next) => at = next,
            None => return false,
        }
    }
    true
}

/// Points requests at the target, as if they had been sent to it.
#[derive(Clone)]
pub(crate) struct RebaseLayer {
    pub(crate) target: Arc<str>,
    pub(crate) devices: Arc<Devices>,
}

impl<S> Layer<S> for RebaseLayer {
    type Service = Rebase<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Rebase {
            shared: self.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Rebase<S> {
    shared: RebaseLayer,
    inner: S,
}

impl<S: Service<Request, Output = Response>> Service<Request> for Rebase<S> {
    type Output = Response;
    type Error = S::Error;

    async fn serve(&self, mut req: Request) -> Result<Response, S::Error> {
        let refuse = |status: StatusCode| Ok(status.into_response());
        if !self.shared.devices.admits(Peer::from(req.extensions())) {
            return refuse(StatusCode::FORBIDDEN);
        }
        let Some(target) = Url::parse(&self.shared.target) else {
            return refuse(StatusCode::BAD_GATEWAY);
        };
        let asked_uri = req.uri().to_string();
        let path = Url::parse(&asked_uri).map_or(asked_uri.clone(), |url| url.path);
        let origin = format!("{}://{}", target.scheme(), target.authority);
        let base = target.path.trim_end_matches('/');
        let Ok(uri) = format!("{origin}{base}{path}").parse() else {
            return refuse(StatusCode::BAD_REQUEST);
        };
        let Ok(host) = HeaderValue::from_str(target.authority) else {
            return refuse(StatusCode::BAD_GATEWAY);
        };
        let secure = req.extensions().get_ref::<Intercepted>().is_some();
        let asked = if req.version() == Version::HTTP_2 {
            // Here the address carries the name.
            Url::parse(&asked_uri).map(|url| url.authority.to_owned())
        } else {
            // Changed in place, to keep how the name is written.
            let old = req.headers_mut().get_mut(HOST);
            let old = old.map(|old| std::mem::replace(old, host));
            old.and_then(|host| host.to_str().map(str::to_owned).ok())
        };
        *req.uri_mut() = uri;

        let mut response = self.inner.serve(req).await?;
        // A redirect to the server would lead past this port.
        let location = response.headers().get(LOCATION);
        if let Some(asked) = asked
            && let Some(rest) = location
                .and_then(|location| location.to_str().ok())
                .and_then(|location| location.strip_prefix(&origin))
                .filter(|rest| rest.is_empty() || rest.starts_with(['/', '?']))
            && let Ok(here) = HeaderValue::from_str(&format!(
                "{}://{asked}{}",
                if secure { "https" } else { "http" },
                rest.strip_prefix(base).unwrap_or(rest)
            ))
            && let Some(location) = response.headers_mut().get_mut(LOCATION)
        {
            *location = here;
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_are_checked() {
        for (port, target, ok) in [
            (8080, "https://api.example.com", true),
            (8080, "http://localhost:3000/base/", true),
            (8080, "api.example.com", false),
            (8080, "https://api.example.com/?a=b", false),
            (0, "https://api.example.com", false),
        ] {
            let reverse = Reverse {
                port,
                target: target.to_owned(),
            };
            assert_eq!(reverse.check().is_ok(), ok, "{target}");
        }
    }

    #[test]
    fn ports_that_lead_to_themselves_are_found() {
        let all = [
            (1, "http://localhost:1"),
            (2, "https://127.0.0.1:3/a"),
            (3, "http://localhost:2"),
            (4, "http://localhost:3"),
            (5, "http://localhost:6"),
            (6, "http://localhost:7"),
            (8, "http://example.com:8"),
        ];
        let all = all.map(|(port, target)| Reverse {
            port,
            target: target.to_owned(),
        });
        let endless = all.iter().filter(|reverse| is_endless(reverse, &all));
        let ports: Vec<_> = endless.map(|reverse| reverse.port).collect();
        assert_eq!(ports, [1, 2, 3, 4]);
    }
}
