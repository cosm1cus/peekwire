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
    tunnel::OpenTunnel,
};

/// The first byte of every SOCKS5 connection. No HTTP request starts with it.
pub(crate) const VERSION: u8 = 5;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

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

/// Read what the application asks for. `None` if it was turned away.
async fn read_target(stream: &mut TcpStream) -> io::Result<Option<ConnectorTarget>> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    let mut methods = vec![0; greeting[1].into()];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        // It insists on a login, and there is none.
        stream.write_all(&[VERSION, 0xff]).await?;
        return Ok(None);
    }
    stream.write_all(&[VERSION, 0]).await?;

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
        Ok(target) => Ok(Some(target)),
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
    pub(crate) async fn serve(&self, mut stream: TcpStream) -> Result<(), BoxError> {
        let Some(target) = timeout(HANDSHAKE_TIMEOUT, read_target(&mut stream)).await?? else {
            return Ok(());
        };
        if !self.devices.admits(Peer::from(stream.extensions())) {
            reply(&mut stream, NOT_ALLOWED).await?;
            return Ok(());
        }
        let way = match self.open.open(&target, stream.extensions()).await {
            Ok(way) => way,
            Err(kind) => {
                let code = match kind {
                    ConnectionErrorKind::Timeout => HOST_UNREACHABLE,
                    _ => REFUSED,
                };
                reply(&mut stream, code).await?;
                return Ok(());
            }
        };
        reply(&mut stream, 0).await?;
        stream.extensions().insert(target);
        let upgraded = Upgraded::new(stream, Bytes::new());
        self.open.serve_way(way, upgraded).await
    }
}
