//! A network adapter whose packets come to us instead of a cable.

use std::{
    io,
    net::Ipv4Addr,
    os::windows::process::CommandExt,
    pin::Pin,
    process::Command,
    sync::Arc,
    task::{Context, Poll, ready},
    thread,
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
};
use wintun::Session;

use crate::relay;

const NAME: &str = "PeekWire";
/// Of networks that are for private use and seldom used.
const IPV4: Ipv4Addr = Ipv4Addr::new(10, 213, 77, 1);
const IPV6: &str = "fd5b:9a1c:77e0::1";
/// Together, each pair covers every address. They win against the usual route,
/// which stays in place, but not against that of the local network.
const IPV4_ROUTES: [&str; 2] = ["0.0.0.0/1", "128.0.0.0/1"];
const IPV6_ROUTES: [&str; 2] = ["::/1", "8000::/1"];
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Packets that wait here. More are dropped, as any network does.
const QUEUE: usize = 4096;

pub struct Adapter {
    session: Arc<Session>,
    packets: mpsc::Receiver<Vec<u8>>,
}

impl Adapter {
    /// Only takes IPv6 if there is any. Otherwise, programs would believe that
    /// they can use it.
    pub fn open(library: &str, mtu: u16, ipv6: bool) -> Result<Self, Box<dyn std::error::Error>> {
        // SAFETY: the library is that of WireGuard, whose functions `wintun`
        // describes. The caller checked its signature.
        #[allow(unsafe_code)]
        let library = unsafe { wintun::load_from_path(library)? };
        let adapter = wintun::Adapter::create(&library, NAME, NAME, None)?;
        let session = Arc::new(adapter.start_session(wintun::MAX_RING_CAPACITY)?);
        let (sender, packets) = mpsc::channel(QUEUE);
        let reader = session.clone();
        thread::spawn(move || {
            // Ends with the session.
            while let Ok(packet) = reader.receive_blocking() {
                if let Err(mpsc::error::TrySendError::Closed(_)) =
                    sender.try_send(packet.bytes().to_vec())
                {
                    break;
                }
            }
        });
        set_up("ipv4", &format!("{IPV4}/32"), IPV4_ROUTES, mtu)?;
        if ipv6 {
            set_up("ipv6", &format!("{IPV6}/128"), IPV6_ROUTES, mtu)?;
        }
        Ok(Self { session, packets })
    }
}

/// Wait until connections begin at our adapter.
pub async fn wait_until_ready() -> io::Result<()> {
    for _ in 0..100 {
        if relay::own_address(relay::SOMEWHERE_V4) == Some(IPV4.into()) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(io::Error::other("Windows does not use the adapter"))
}

impl Drop for Adapter {
    fn drop(&mut self) {
        let _ = self.session.shutdown();
    }
}

fn set_up(family: &str, address: &str, routes: [&str; 2], mtu: u16) -> io::Result<()> {
    let mtu = format!("mtu={mtu}");
    let netsh = |args: &[&str]| netsh(&[&["interface", family], args, &["store=active"]].concat());
    // Nobody else is on this network, so nobody can have the same address.
    // Looking for one takes seconds.
    netsh(&["set", "interface", NAME, "dadtransmits=0", &mtu])?;
    netsh(&["add", "address", NAME, address])?;
    for route in routes {
        netsh(&["add", "route", route, NAME, "metric=0"])?;
    }
    Ok(())
}

fn netsh(args: &[&str]) -> io::Result<()> {
    let output = Command::new("netsh")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let reason = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Err(io::Error::other(format!(
        "netsh {}: {reason}",
        args.join(" ")
    )))
}

impl AsyncRead for Adapter {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(packet) = ready!(self.packets.poll_recv(context)) {
            let length = packet.len().min(buffer.remaining());
            buffer.put_slice(&packet[..length]);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Adapter {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        packet: &[u8],
    ) -> Poll<io::Result<usize>> {
        let size = u16::try_from(packet.len()).map_err(io::Error::other)?;
        // Full if Windows is too slow. A lost packet is sent again, while an
        // error would end every connection.
        if let Ok(mut place) = self.session.allocate_send_packet(size) {
            place.bytes_mut().copy_from_slice(packet);
            self.session.send_packet(place);
        }
        Poll::Ready(Ok(packet.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
