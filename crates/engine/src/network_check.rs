//! Tunnels that are passed on because of what the application says at the start
//! of TLS.
//!
//! Android asks a server of Google whether a network leads to the internet. It
//! accepts only the original certificate, even if ours is installed. Without a
//! good answer it uses mobile data, and nothing reaches the proxy any more.

use std::{net::IpAddr, sync::Arc};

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
    event::TunnelReason,
    hosts::HostList,
    send::Own,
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

/// Passes on these checks of other devices, and hosts that the user does not
/// want to be decrypted, if the application connected to an IP address and only
/// now tells their name. Everything else goes to `inner`.
#[derive(Clone)]
pub(crate) struct PassChecks<S> {
    pub(crate) devices: Arc<Devices>,
    pub(crate) bypass: Arc<HostList>,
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
        let may_be_check = is_device && is_check(&host, false);
        // Our own requests accept our certificate everywhere.
        let may_be_bypassed = extensions.get_ref::<Own>().is_none()
            && host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok();
        if !may_be_check && !may_be_bypassed {
            return self.inner.serve(bridge).await.map_err(Into::into);
        }
        let (bridge, hello) = peek_client_hello_from_input(bridge).await?;
        let name = hello.as_ref().and_then(ClientHello::ext_server_domain);
        let reason = if may_be_check && is_check(&host, hello.as_ref().is_some_and(offers_http2)) {
            TunnelReason::NetworkCheck
        } else if may_be_bypassed && name.is_some_and(|name| self.bypass.contains(name.as_str())) {
            TunnelReason::Bypassed
        } else {
            return self.inner.serve(bridge).await.map_err(Into::into);
        };
        let forward = Forward {
            reason,
            ..self.forward.clone()
        };
        forward.serve(bridge).await.map_err(Into::into)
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
