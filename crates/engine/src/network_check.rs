//! Android asks a server of Google whether a network leads to the internet. It
//! accepts only the original certificate, even if ours is installed. Without a
//! good answer it uses mobile data, and nothing reaches the proxy any more.

use std::sync::Arc;

use rama::{
    Service,
    error::BoxError,
    extensions::ExtensionsRef,
    io::{BridgeIo, Io, peek::PeekPrefixedIo},
    tls::{
        client::ClientHello,
        server::{TlsClientHelloPrefixedIo, peek_client_hello_from_input},
    },
};

use crate::{
    connect::target,
    devices::{Devices, Peer},
    tunnel::Forward,
};

/// Used for little else.
const CHECKS: [&str; 3] = [
    "connectivitycheck.gstatic.com",
    "connectivitycheck.android.com",
    "clients3.google.com",
];
/// Also the search. Browsers offer HTTP/2 there, and the check does not.
const SEARCH: &str = "www.google.com";

fn is_check(host: &str, offers_http2: bool) -> bool {
    let is = |name: &str| name.eq_ignore_ascii_case(host);
    CHECKS.into_iter().any(is) || is(SEARCH) && !offers_http2
}

fn offers_http2(hello: &ClientHello) -> bool {
    let mut offered = hello.ext_alpn().into_iter().flatten();
    offered.any(|protocol| protocol.as_bytes() == b"h2")
}

/// Passes these checks of other devices on, and everything else to `inner`.
#[derive(Clone)]
pub(crate) struct PassChecks<S> {
    pub(crate) devices: Arc<Devices>,
    pub(crate) forward: Forward,
    pub(crate) inner: S,
}

type Peeked<I, E> = BridgeIo<TlsClientHelloPrefixedIo<I>, PeekPrefixedIo<E>>;

impl<S, I, E> Service<BridgeIo<I, E>> for PassChecks<S>
where
    I: Io + Unpin + ExtensionsRef,
    E: Io + Unpin + ExtensionsRef,
    S: Service<BridgeIo<I, E>, Output = (), Error: Into<BoxError>>
        + Service<Peeked<I, E>, Output = (), Error: Into<BoxError>>,
{
    type Output = ();
    type Error = BoxError;

    async fn serve(&self, bridge: BridgeIo<I, E>) -> Result<(), BoxError> {
        let extensions = bridge.ingress.extensions();
        let is_device = self.devices.trusts(Peer::from(extensions)).is_some();
        let host = target(extensions.get_ref()).host;
        if !is_device || !is_check(&host, false) {
            return self.inner.serve(bridge).await.map_err(Into::into);
        }
        let (bridge, hello) = peek_client_hello_from_input(bridge).await?;
        if is_check(&host, hello.as_ref().is_some_and(offers_http2)) {
            self.forward.serve(bridge).await.map_err(Into::into)
        } else {
            self.inner.serve(bridge).await.map_err(Into::into)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_that_searches_is_no_check() {
        assert!(is_check("www.google.com", false));
        assert!(!is_check("www.google.com", true));
        assert!(is_check("ConnectivityCheck.gstatic.com", true));
        assert!(!is_check("google.com", false));
        assert!(!is_check("example.com", false));
    }
}
