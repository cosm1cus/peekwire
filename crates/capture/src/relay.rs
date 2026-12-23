//! Turns packets into connections and sends each where it belongs.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdUdpSocket},
    sync::Arc,
    time::Duration,
};

use ipstack::{IpStack, IpStackConfig, IpStackStream, TcpConfig};
use netstat2::ProtocolFlags;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional_with_sizes},
    net::{TcpSocket, TcpStream, UdpSocket},
    time::timeout,
};

use crate::owner;

/// The number of our own way to connect, which names the program.
const GUEST: u8 = 0x80;
const PATIENCE: Duration = Duration::from_secs(3);
/// Idle connections are the business of their two ends.
const FOREVER: Duration = Duration::from_secs(24 * 60 * 60);
const UDP_SILENCE: Duration = Duration::from_secs(60);
const HTTPS: u16 = 443;
const BUFFER: usize = 256 * 1024;

/// Reserved for documentation, so these belong to nobody.
pub const SOMEWHERE_V4: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 9);
const SOMEWHERE_V6: SocketAddr = SocketAddr::new(
    IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
    9,
);

pub struct Relay {
    proxy: SocketAddr,
    program: String,
    /// How PeekWire gets to know it.
    guest: String,
    ipv4: Option<IpAddr>,
    ipv6: Option<IpAddr>,
}

impl Relay {
    /// Call it while the network is as usual.
    pub fn new(proxy: SocketAddr, program: &str) -> Self {
        let ipv4 = own_address(SOMEWHERE_V4);
        let ipv6 = own_address(SOMEWHERE_V6);
        Self {
            proxy,
            guest: format!("program/{}", program.trim_end_matches(".exe")),
            program: program.to_owned(),
            ipv4,
            ipv6,
        }
    }

    pub fn has_ipv6(&self) -> bool {
        self.ipv6.is_some()
    }

    pub async fn run<D>(self, device: D, mtu: u16)
    where
        D: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let relay = Arc::new(self);
        let mut tcp = TcpConfig::default();
        tcp.timeout = FOREVER;
        let mut config = IpStackConfig::default();
        config.mtu_unchecked(mtu).udp_timeout(UDP_SILENCE);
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

    async fn is_wanted(&self, client: SocketAddr, protocol: ProtocolFlags) -> bool {
        let owner = tokio::task::spawn_blocking(move || owner::find(client, protocol)).await;
        matches!(owner, Ok(Some(name)) if name.eq_ignore_ascii_case(&self.program))
    }

    async fn tcp<S>(&self, mut app: S, client: SocketAddr, server: SocketAddr) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let wanted = self.is_wanted(client, ProtocolFlags::TCP).await;
        let through = if wanted {
            timeout(PATIENCE, ask(self.proxy, server, &self.guest))
                .await
                .ok()
        } else {
            None
        };
        let mut other = match through {
            Some(Ok(stream)) => {
                println!("{} to {server} goes through PeekWire", self.program);
                stream
            }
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
        if server.port() == HTTPS && self.is_wanted(client, ProtocolFlags::UDP).await {
            return Ok(());
        }
        let socket = UdpSocket::bind((self.source(server)?, 0)).await?;
        socket.connect(server).await?;
        let (mut up, mut down) = (vec![0; 65536], vec![0; 65536]);
        loop {
            tokio::select! {
                length = app.read(&mut up) => match length? {
                    0 => return Ok(()),
                    // Windows also tells here that an earlier one was refused.
                    length => { let _ = socket.send(&up[..length]).await; }
                },
                length = timeout(UDP_SILENCE, socket.recv(&mut down)) => match length {
                    Ok(Ok(length)) => app.write_all(&down[..length]).await?,
                    Ok(Err(_)) => {}
                    Err(_) => return Ok(()),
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

/// The address that connections to this server begin at. Sends nothing.
pub fn own_address(server: SocketAddr) -> Option<IpAddr> {
    let any: IpAddr = if server.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let socket = StdUdpSocket::bind((any, 0)).ok()?;
    socket.connect(server).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Ask PeekWire for a connection to this server.
async fn ask(proxy: SocketAddr, server: SocketAddr, guest: &str) -> io::Result<TcpStream> {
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
