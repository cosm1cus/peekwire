use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use rama::{
    Service,
    error::BoxError,
    extensions::ExtensionsRef,
    http::layer::upgrade::Upgraded,
    io::BridgeIo,
    net::client::{ConnectionErrorKind, ConnectorTarget},
    tcp::TcpStream,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use crate::{
    devices::{Devices, Peer},
    guest,
    tunnel::OpenTunnel,
};

/// The first byte of every SOCKS5 connection. No HTTP request starts with it.
pub(crate) const VERSION: u8 = 5;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The way to connect without a login.
const OPEN: u8 = 0;
/// Our own way, for the relay in an emulator (`crates/android-relay`). It names
/// the app. The numbers from here on are free for such use.
const GUEST: u8 = 0x80;

const NOT_ALLOWED: u8 = 2;
const HOST_UNREACHABLE: u8 = 4;
const REFUSED: u8 = 5;
const UNKNOWN_COMMAND: u8 = 7;
const UNKNOWN_ADDRESS: u8 = 8;

/// Serves applications that speak SOCKS5 instead of HTTP with the proxy.
#[derive(Clone)]
pub(crate) struct ServeSocks<S, O> {
    pub(crate) open: OpenTunnel<S, O>,
    pub(crate) devices: Arc<Devices>,
}

/// What an application asks for.
pub(crate) struct Asked {
    pub(crate) target: ConnectorTarget,
    /// See [`Event::ClientConnected`](crate::Event::ClientConnected).
    pub(crate) guest: Option<String>,
}

/// `None` if the application was turned away.
pub(crate) async fn read_request(stream: &mut TcpStream) -> Result<Option<Asked>, BoxError> {
    Ok(timeout(HANDSHAKE_TIMEOUT, read(stream)).await??)
}

/// How the relay in an emulator introduces an app.
async fn read_guest(stream: &mut TcpStream) -> io::Result<String> {
    let mut name = vec![0; stream.read_u8().await?.into()];
    stream.read_exact(&mut name).await?;
    String::from_utf8(name).map_err(io::Error::other)
}

async fn read(stream: &mut TcpStream) -> io::Result<Option<Asked>> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    let mut methods = vec![0; greeting[1].into()];
    stream.read_exact(&mut methods).await?;
    let mut guest = None;
    let is_local = stream.stream.peer_addr()?.ip().to_canonical().is_loopback();
    if methods.contains(&OPEN) {
        stream.write_all(&[VERSION, OPEN]).await?;
    } else if methods.contains(&GUEST) && is_local {
        stream.write_all(&[VERSION, GUEST]).await?;
        guest = Some(read_guest(stream).await?);
    } else {
        // It insists on a login, and there is none.
        stream.write_all(&[VERSION, 0xff]).await?;
        return Ok(None);
    }

    let mut head = [0; 4];
    stream.read_exact(&mut head).await?;
    let host = match head[3] {
        1 => {
            let mut address = [0; 4];
            stream.read_exact(&mut address).await?;
            IpAddr::from(Ipv4Addr::from(address)).to_string()
        }
        3 => {
            let mut name = vec![0; stream.read_u8().await?.into()];
            stream.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(io::Error::other)?
        }
        4 => {
            let mut address = [0; 16];
            stream.read_exact(&mut address).await?;
            format!("[{}]", Ipv6Addr::from(address))
        }
        _ => {
            reply(stream, UNKNOWN_ADDRESS).await?;
            return Ok(None);
        }
    };
    let port = stream.read_u16().await?;
    if head[1] != 1 {
        reply(stream, UNKNOWN_COMMAND).await?;
        return Ok(None);
    }
    match format!("{host}:{port}").parse() {
        Ok(target) => Ok(Some(Asked { target, guest })),
        Err(_) => {
            reply(stream, HOST_UNREACHABLE).await?;
            Ok(None)
        }
    }
}

async fn reply(stream: &mut TcpStream, code: u8) -> io::Result<()> {
    // Nobody needs the address, so it is left empty.
    let reply = [VERSION, code, 0, 1, 0, 0, 0, 0, 0, 0];
    stream.write_all(&reply).await?;
    stream.flush().await
}

impl<S, O> ServeSocks<S, O>
where
    S: Service<BridgeIo<Upgraded, TcpStream>, Output = (), Error: Into<BoxError>> + Clone,
    O: Service<Upgraded, Output = (), Error: Into<BoxError>> + Clone,
{
    pub(crate) async fn serve(&self, mut stream: TcpStream, asked: Asked) -> Result<(), BoxError> {
        let Asked { mut target, guest } = asked;
        if !self.devices.admits(Peer::from(stream.extensions())) {
            reply(&mut stream, NOT_ALLOWED).await?;
            return Ok(());
        }
        let mut way = None;
        if guest.is_some() {
            // It gave only an IP address. The name comes with what it sends, and
            // for that it has to believe that it is connected.
            reply(&mut stream, 0).await?;
            if let Some(named) = guest::name_target(&stream.stream, &target).await? {
                way = self.open.open(&named, stream.extensions()).await.ok();
                // The name may be unknown outside the emulator.
                if way.is_some() {
                    target = named;
                }
            }
        }
        let opened = match way {
            Some(way) => Ok(way),
            None => self.open.open(&target, stream.extensions()).await,
        };
        let way = match opened {
            Ok(way) => way,
            Err(_) if guest.is_some() => return Ok(()),
            Err(kind) => {
                let code = match kind {
                    ConnectionErrorKind::Timeout => HOST_UNREACHABLE,
                    _ => REFUSED,
                };
                reply(&mut stream, code).await?;
                return Ok(());
            }
        };
        if guest.is_none() {
            reply(&mut stream, 0).await?;
        }
        stream.extensions().insert(target);
        let upgraded = Upgraded::new(stream, Bytes::new());
        self.open.serve_way(way, upgraded).await
    }
}
