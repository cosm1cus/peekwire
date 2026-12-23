//! How connections leave this computer when ours is not in the way.

use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    time::Duration,
};

/// Reserved for documentation, so these belong to nobody.
const SOMEWHERE_V4: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 9);
const SOMEWHERE_V6: SocketAddr = SocketAddr::new(
    IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
    9,
);
const LOOK_AGAIN: Duration = Duration::from_secs(2);

/// The addresses that connections begin at, and with them the adapters they
/// go through.
#[derive(Debug)]
pub struct Network {
    pub ipv4: Option<IpAddr>,
    pub ipv6: Option<IpAddr>,
    /// Adapters that lead to the internet, such as that of a VPN.
    ways: BTreeSet<(String, bool)>,
}

impl Network {
    /// Call it while our adapter is closed.
    pub fn look() -> Self {
        Self {
            ipv4: own_address(SOMEWHERE_V4),
            ipv6: own_address(SOMEWHERE_V6),
            ways: ways(),
        }
    }

    pub fn is_none(&self) -> bool {
        self.ipv4.is_none() && self.ipv6.is_none()
    }

    #[cfg(test)]
    pub fn with_way(mut self, name: &str) -> Self {
        self.ways.insert((name.to_owned(), true));
        self
    }

    pub async fn wait_for_change(&self) {
        let mut changes = 0;
        // Adapters come and go for a moment, for example after sleep.
        while changes < 2 {
            tokio::time::sleep(LOOK_AGAIN).await;
            changes = if self.is_as_before() { 0 } else { changes + 1 };
        }
    }

    fn is_as_before(&self) -> bool {
        let addresses = self.ipv4.iter().chain(&self.ipv6);
        addresses.copied().all(is_way) && ways() == self.ways
    }
}

/// Where a connection to the internet would begin now. Sends nothing.
pub fn own_address(server: SocketAddr) -> Option<IpAddr> {
    let any: IpAddr = if server.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect(server).ok()?;
    Some(socket.local_addr().ok()?.ip()).filter(is_global)
}

pub fn somewhere(is_ipv4: bool) -> SocketAddr {
    if is_ipv4 { SOMEWHERE_V4 } else { SOMEWHERE_V6 }
}

/// Without a global address, Windows does not use IPv6 for the internet.
fn is_global(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => !ip.is_link_local(),
        IpAddr::V6(ip) => !ip.is_unicast_link_local(),
    }
}

/// Whether the adapter with this address leads to the internet.
fn is_way(address: IpAddr) -> bool {
    let socket = UdpSocket::bind((address, 0));
    socket.is_ok_and(|socket| socket.connect(somewhere(address.is_ipv4())).is_ok())
}

fn ways() -> BTreeSet<(String, bool)> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let interfaces = interfaces.into_iter().filter(|interface| {
        let ip = interface.ip();
        !ip.is_loopback() && is_global(&ip) && !super::adapter::is_ours(ip) && is_way(ip)
    });
    interfaces
        .map(|interface| {
            let is_ipv4 = interface.ip().is_ipv4();
            (interface.name, is_ipv4)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_network_stays_the_same() {
        let network = Network::look();
        assert!(network.is_as_before(), "{network:?}");
        if let Some(address) = network.ipv4 {
            assert!(!address.is_loopback() && !address.is_unspecified());
            assert!(network.ways.iter().any(|(_, is_ipv4)| *is_ipv4));
        }
        let gone = Network {
            // Of nobody here.
            ipv4: Some(Ipv4Addr::new(192, 0, 2, 7).into()),
            ..network
        };
        assert!(!gone.is_as_before());
    }
}
