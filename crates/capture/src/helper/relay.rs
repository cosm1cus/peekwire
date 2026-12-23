//! Turns packets into connections and sends each where it belongs.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, PoisonError, RwLock, RwLockReadGuard},
    time::Duration,
};

use ipstack::{IpStack, IpStackConfig, IpStackStream, TcpConfig};
use netstat2::ProtocolFlags;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional_with_sizes},
    net::{TcpSocket, TcpStream},
    time::timeout,
};

use super::{
    adapter::MTU,
    network::Network,
    owner::{self, Owner},
    udp::Sockets,
};
use crate::{GUEST_PREFIX, Wanted};

/// The number of our own way to connect, which names the program.
const GUEST: u8 = 0x80;
const PATIENCE: Duration = Duration::from_secs(3);
/// Idle connections are the business of their two ends.
const FOREVER: Duration = Duration::from_secs(24 * 60 * 60);
const UDP_SILENCE: Duration = Duration::from_secs(60);
const HTTPS: u16 = 443;
const OURS: [&str; 2] = ["peekwire.exe", "peekwire-cli.exe"];
const BUFFER: usize = 256 * 1024;
/// Of the packets of UDP, over IPv4 and over IPv6.
const UDP_HEADERS: [usize; 2] = [28, 48];

pub struct Relay {
    wanted: Arc<RwLock<Wanted>>,
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
    sockets: Sockets,
}

impl Relay {
    pub fn new(network: &Network, wanted: Arc<RwLock<Wanted>>) -> Self {
        Self {
            wanted,
            ipv4: network.ipv4,
            ipv6: network.ipv6,
            sockets: Sockets::default(),
        }
    }

    pub async fn run<D>(self, device: D)
    where
        D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let relay = Arc::new(self);
        let mut tcp = TcpConfig::default();
        tcp.timeout = FOREVER;
        let mut config = IpStackConfig::default();
        config.mtu_unchecked(MTU).udp_timeout(UDP_SILENCE);
        config.with_tcp_config(tcp);
        let mut stack = IpStack::new(config, device);
        while let Ok(stream) = stack.accept().await {
            let relay = relay.clone();
            match stream {
                IpStackStream::Tcp(stream) => {
                    let (client, server) = (stream.local_addr(), stream.peer_addr());
                    tokio::spawn(async move { relay.tcp(stream, client, server).await });
                }
                IpStackStream::Udp(stream) => {
                    let (client, server) = (stream.local_addr(), stream.peer_addr());
                    tokio::spawn(async move { relay.udp(stream, client, server).await });
                }
                // Such as ping.
                IpStackStream::UnknownTransport(_) | IpStackStream::UnknownNetwork(_) => {}
            }
        }
    }

    /// The program behind this connection, if it was chosen, and where
    /// PeekWire listens.
    async fn find(&self, client: SocketAddr, protocol: ProtocolFlags) -> Option<(Owner, u16)> {
        if self.wanted().programs.is_empty() {
            return None;
        }
        let owner = tokio::task::spawn_blocking(move || owner::find(client, protocol));
        let owner = owner.await.ok()??;
        let wanted = self.wanted();
        is_wanted(&wanted.programs, &owner.name).then_some((owner, wanted.port))
    }

    fn wanted(&self) -> RwLockReadGuard<'_, Wanted> {
        self.wanted.read().unwrap_or_else(PoisonError::into_inner)
    }

    async fn tcp<S>(&self, mut app: S, client: SocketAddr, server: SocketAddr) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let through = match self.find(client, ProtocolFlags::TCP).await {
            Some((owner, port)) => {
                let proxy = (Ipv4Addr::LOCALHOST, port).into();
                timeout(PATIENCE, ask(proxy, server, owner.pid)).await.ok()
            }
            None => None,
        };
        let mut other = match through {
            Some(Ok(stream)) => stream,
            // PeekWire may be starting again. The program should not suffer.
            _ => self.connect(server).await?,
        };
        other.set_nodelay(true)?;
        copy_bidirectional_with_sizes(&mut app, &mut other, BUFFER, BUFFER).await?;
        Ok(())
    }

    async fn udp<S>(&self, mut app: S, client: SocketAddr, server: SocketAddr) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        // Without HTTP/3, programs use what PeekWire can read.
        if server.port() == HTTPS && self.find(client, ProtocolFlags::UDP).await.is_some() {
            return Ok(());
        }
        let mut flow = self.sockets.flow(client, self.source(server)?, server)?;
        let mut up = vec![0; 65536];
        let largest = usize::from(MTU) - UDP_HEADERS[usize::from(server.is_ipv6())];
        loop {
            tokio::select! {
                length = app.read(&mut up) => match length? {
                    0 => return Ok(()),
                    // Windows also tells here that an earlier one was refused.
                    length => { let _ = flow.send(&up[..length]).await; }
                },
                answer = timeout(UDP_SILENCE, flow.receive()) => match answer {
                    Ok(Some(answer)) if answer.len() <= largest => app.write_all(&answer).await?,
                    // It would arrive in pieces that mean something else. Losing
                    // it is something that programs can deal with.
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => return Ok(()),
                },
            }
        }
    }

    /// Connect around our adapter.
    async fn connect(&self, server: SocketAddr) -> io::Result<TcpStream> {
        let socket = if server.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        // Windows only uses the adapter that has this address.
        socket.bind((self.source(server)?, 0).into())?;
        socket.connect(server).await
    }

    fn source(&self, server: SocketAddr) -> io::Result<IpAddr> {
        let source = if server.is_ipv4() {
            self.ipv4
        } else {
            self.ipv6
        };
        source.ok_or_else(|| io::ErrorKind::NetworkUnreachable.into())
    }
}

/// PeekWire itself is never captured: its connections would come back to it.
fn is_wanted(programs: &[String], name: &str) -> bool {
    let is = |other: &str| name.eq_ignore_ascii_case(other);
    !OURS.iter().any(|ours| is(ours)) && programs.iter().any(|program| is(program))
}

/// Ask PeekWire for a connection to this server.
async fn ask(proxy: SocketAddr, server: SocketAddr, pid: u32) -> io::Result<TcpStream> {
    let guest = format!("{GUEST_PREFIX}{pid}");
    let mut stream = TcpStream::connect(proxy).await?;
    stream.write_all(&[5, 1, GUEST]).await?;
    expect(&mut stream, &[5, GUEST]).await?;
    let mut request = vec![u8::try_from(guest.len()).map_err(io::Error::other)?];
    request.extend(guest.as_bytes());
    request.extend([5, 1, 0]);
    match server.ip() {
        IpAddr::V4(ip) => {
            request.push(1);
            request.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            request.push(4);
            request.extend(ip.octets());
        }
    }
    request.extend(server.port().to_be_bytes());
    stream.write_all(&request).await?;
    expect(&mut stream, &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    Ok(stream)
}

async fn expect(stream: &mut TcpStream, wanted: &[u8]) -> io::Result<()> {
    let mut answer = vec![0; wanted.len()];
    stream.read_exact(&mut answer).await?;
    if answer == wanted {
        Ok(())
    } else {
        Err(io::Error::other("PeekWire refused"))
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::{TcpListener, UdpSocket};

    use super::*;

    #[test]
    fn peekwire_is_never_captured() {
        let programs = ["Discord.exe", "peekwire.exe"].map(str::to_owned);
        assert!(is_wanted(&programs, "discord.EXE"));
        assert!(!is_wanted(&programs, "PeekWire.exe"));
        assert!(!is_wanted(&programs, "curl.exe"));
    }

    /// Or calls and games could not find a direct way to each other.
    #[tokio::test]
    async fn servers_see_one_port_for_one_socket() {
        let relay = Arc::new(Relay {
            wanted: Arc::default(),
            ipv4: Some(Ipv4Addr::LOCALHOST.into()),
            ipv6: None,
            sockets: Sockets::default(),
        });
        let client = "10.213.77.1:5000".parse().unwrap();
        let mut seen = vec![];
        let mut open = vec![];
        for _ in 0..2 {
            let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let address = server.local_addr().unwrap();
            let (mut app, stack) = tokio::io::duplex(65536);
            let relay = relay.clone();
            tokio::spawn(async move { relay.udp(stack, client, address).await });
            app.write_all(b"hello").await.unwrap();
            let mut buffer = [0; 100];
            let (length, from) = server.recv_from(&mut buffer).await.unwrap();
            assert_eq!(&buffer[..length], b"hello");
            seen.push(from);
            open.push((app, server));
        }
        assert_eq!(seen[0], seen[1]);

        let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        stranger.send_to(b"stranger", seen[0]).await.unwrap();
        // Each program gets the answers of its own server, and those whole.
        for (number, (app, server)) in open.iter_mut().enumerate() {
            server.send_to(&[7; 2000], seen[0]).await.unwrap();
            let answer = format!("answer {number}");
            server.send_to(answer.as_bytes(), seen[0]).await.unwrap();
            let mut buffer = [0; 100];
            let length = timeout(PATIENCE, app.read(&mut buffer)).await.unwrap();
            assert_eq!(&buffer[..length.unwrap()], answer.as_bytes());
        }
    }

    #[tokio::test]
    async fn peekwire_is_asked_for_a_server() {
        for (server, address) in [
            ("1.2.3.4:443", &[1, 1, 2, 3, 4][..]),
            (
                "[2001:db8::7]:443",
                &[4, 0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7][..],
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = listener.local_addr().unwrap();
            let length = address.len();
            let peekwire = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                expect(&mut stream, &[5, 1, GUEST]).await.unwrap();
                stream.write_all(&[5, GUEST]).await.unwrap();
                expect(&mut stream, b"\x0aprogram/42\x05\x01\x00")
                    .await
                    .unwrap();
                let mut target = vec![0; length + 2];
                stream.read_exact(&mut target).await.unwrap();
                let answer = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
                stream.write_all(&answer).await.unwrap();
                target
            });
            ask(proxy, server.parse().unwrap(), 42).await.unwrap();
            assert_eq!(peekwire.await.unwrap(), [address, &[1, 187]].concat());
        }
    }
}
