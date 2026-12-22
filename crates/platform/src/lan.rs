use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use if_addrs::{IfAddr, IfOperStatus, get_if_addrs};

/// Where other devices on the network may find this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanAddress {
    pub address: Ipv4Addr,
    /// Such as `Wi-Fi` or `en0`.
    pub network: String,
}

/// The likeliest first. Without a network, there are none.
pub fn lan_addresses() -> Vec<LanAddress> {
    let mut found: Vec<_> = get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|interface| interface.oper_status != IfOperStatus::Down)
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(addr) if is_reachable(addr.ip) => Some(LanAddress {
                address: addr.ip,
                network: interface.name,
            }),
            _ => None,
        })
        .collect();
    let main = main_address();
    // Virtual machines and VPNs bring networks of their own.
    found.sort_by_key(|lan| (Some(lan.address) != main, !lan.address.is_private()));
    found
}

fn is_reachable(address: Ipv4Addr) -> bool {
    !address.is_loopback() && !address.is_link_local() && !address.is_unspecified()
}

/// The address that connections to the internet begin at. Sends nothing.
fn main_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // Reserved for documentation, so it belongs to nobody.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(address) => Some(address),
        IpAddr::V6(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_address_comes_first() {
        let found = lan_addresses();
        assert!(found.iter().all(|lan| is_reachable(lan.address)));
        if let Some(main) = main_address().filter(|main| is_reachable(*main)) {
            assert_eq!(found[0].address, main);
        }
    }
}
