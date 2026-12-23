//! Which program a connection is from.

use std::net::SocketAddr;

use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, iterate_sockets_info};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// The file name of the program with this end of a connection.
pub fn find(client: SocketAddr, protocol: ProtocolFlags) -> Option<String> {
    let family = if client.is_ipv4() {
        AddressFamilyFlags::IPV4
    } else {
        AddressFamilyFlags::IPV6
    };
    // Also in the list of IPv6, if the program uses one socket for both.
    let sockets = iterate_sockets_info(family | AddressFamilyFlags::IPV6, protocol).ok()?;
    let socket = sockets.flatten().find(|socket| {
        let (address, port) = match &socket.protocol_socket_info {
            ProtocolSocketInfo::Tcp(tcp) => (tcp.local_addr, tcp.local_port),
            ProtocolSocketInfo::Udp(udp) => (udp.local_addr, udp.local_port),
        };
        port == client.port() && (address.to_canonical() == client.ip() || address.is_unspecified())
    })?;
    let pid = Pid::from_u32(*socket.associated_pids.first()?);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    Some(system.process(pid)?.name().to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream, UdpSocket};

    use super::*;

    #[test]
    fn finds_this_program() {
        let me = std::env::current_exe().unwrap();
        let me = me
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        assert_eq!(find(client.local_addr().unwrap(), ProtocolFlags::TCP), me);
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(find(socket.local_addr().unwrap(), ProtocolFlags::UDP), me);
    }
}
