//! Which program a connection is from.

use std::net::SocketAddr;

use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, iterate_sockets_info};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, PartialEq, Eq)]
pub struct Owner {
    pub pid: u32,
    /// Of its file, such as `curl.exe`.
    pub name: String,
}

/// The program with this end of a connection.
pub fn find(client: SocketAddr, protocol: ProtocolFlags) -> Option<Owner> {
    // A program that uses one socket for both is only in the list of IPv6.
    let families = if client.is_ipv4() {
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6
    } else {
        AddressFamilyFlags::IPV6
    };
    let sockets = iterate_sockets_info(families, protocol).ok()?;
    let socket = sockets.flatten().find(|socket| {
        let (address, port) = match &socket.protocol_socket_info {
            ProtocolSocketInfo::Tcp(tcp) => (tcp.local_addr, tcp.local_port),
            ProtocolSocketInfo::Udp(udp) => (udp.local_addr, udp.local_port),
        };
        port == client.port()
            && (address.to_canonical() == client.ip()
                // A server of another program can wait at the same port.
                || protocol == ProtocolFlags::UDP && address.is_unspecified())
    })?;
    // Of processes sharing a socket, the first is the one that made it.
    let pid = *socket.associated_pids.iter().min()?;
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
        true,
        ProcessRefreshKind::nothing(),
    );
    let process = system.process(Pid::from_u32(pid))?;
    let name = process.name().to_string_lossy().into_owned();
    Some(Owner { pid, name })
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream, UdpSocket};

    use super::*;

    #[test]
    fn finds_this_program() {
        let me = std::env::current_exe().unwrap();
        let me = Some(Owner {
            pid: std::process::id(),
            name: me.file_name().unwrap().to_string_lossy().into_owned(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        assert_eq!(find(client.local_addr().unwrap(), ProtocolFlags::TCP), me);
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(find(socket.local_addr().unwrap(), ProtocolFlags::UDP), me);
    }
}
