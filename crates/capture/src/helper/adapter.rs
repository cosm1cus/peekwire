//! A network adapter whose packets come to us instead of a cable.

use std::{
    error::Error,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::windows::process::CommandExt,
    pin::Pin,
    process::Command,
    sync::Arc,
    task::{Context, Poll, ready},
    thread::{self, JoinHandle},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc::{self, error::TrySendError},
};
use wintun::{Session, Wintun};

use super::network::{Network, own_address, somewhere};

/// As usual in networks. Larger packets were 200 times slower.
pub const MTU: u16 = 1500;
const NAME: &str = "PeekWire";
/// Of networks that are for private use and seldom used.
const IPV4: Ipv4Addr = Ipv4Addr::new(10, 213, 77, 1);
const IPV6: Ipv6Addr = Ipv6Addr::new(0xfd5b, 0x9a1c, 0x77e0, 0, 0, 0, 0, 1);
/// Together, each pair covers every address. They win against the usual route,
/// which stays in place, but not against that of the local network.
const IPV4_ROUTES: [&str; 2] = ["0.0.0.0/1", "128.0.0.0/1"];
const IPV6_ROUTES: [&str; 2] = ["::/1", "8000::/1"];
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Packets that wait here. More are dropped, as any network does.
const QUEUE: usize = 4096;

/// Keeps the adapter until it is closed.
pub struct Adapter {
    session: Arc<Session>,
    reader: JoinHandle<()>,
}

/// The packets that programs send, and the way back to them.
pub struct Device {
    session: Arc<Session>,
    packets: mpsc::Receiver<Vec<u8>>,
}

impl Adapter {
    /// Only takes IPv6 if there is any. Otherwise, programs would believe that
    /// they can use it.
    pub fn open(library: &Wintun, ipv6: bool) -> Result<(Self, Device), Box<dyn Error>> {
        let adapter = wintun::Adapter::create(library, NAME, NAME, None)
            .map_err(|e| format!("cannot make a network adapter: {e}"))?;
        // Another one if the name was taken.
        let name = adapter.get_name()?;
        let session = Arc::new(adapter.start_session(wintun::MAX_RING_CAPACITY)?);
        let (sender, packets) = mpsc::channel(QUEUE);
        let incoming = session.clone();
        let reader = thread::spawn(move || {
            // Ends with the session.
            while let Ok(packet) = incoming.receive_blocking() {
                if let Err(TrySendError::Closed(_)) = sender.try_send(packet.bytes().to_vec()) {
                    break;
                }
            }
        });
        let device = Device {
            session: session.clone(),
            packets,
        };
        let adapter = Self { session, reader };
        let mut done = set_up("ipv4", &name, &format!("{IPV4}/32"), IPV4_ROUTES);
        if ipv6 && done.is_ok() {
            done = set_up("ipv6", &name, &format!("{IPV6}/128"), IPV6_ROUTES);
        }
        if let Err(error) = done {
            drop(device);
            adapter.close();
            return Err(error.into());
        }
        Ok((adapter, device))
    }

    /// The adapter and its routes are gone after this, if the [`Device`] is.
    pub fn close(self) {
        let _ = self.session.shutdown();
        let _ = self.reader.join();
    }
}

/// Whether this address is that of our adapter.
pub fn is_ours(address: IpAddr) -> bool {
    address == IPV4 || address == IPV6
}

/// Wait until connections begin at our adapter.
pub async fn wait_until_ready(network: &Network) -> io::Result<()> {
    for _ in 0..100 {
        let ipv4 = own_address(somewhere(true)).is_some_and(is_ours);
        let ipv6 = network.ipv6.is_none() || own_address(somewhere(false)).is_some_and(is_ours);
        if ipv4 && ipv6 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(io::Error::other("Windows does not use the network adapter"))
}

fn set_up(family: &str, name: &str, address: &str, routes: [&str; 2]) -> io::Result<()> {
    let mtu = format!("mtu={MTU}");
    let netsh = |args: &[&str]| netsh(&[&["interface", family], args, &["store=active"]].concat());
    // Nobody else is on this network, so nobody can have the same address.
    // Looking for one takes seconds.
    netsh(&["set", "interface", name, "dadtransmits=0", &mtu])?;
    netsh(&["add", "address", name, address])?;
    for route in routes {
        netsh(&["add", "route", route, name, "metric=0"])?;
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

impl AsyncRead for Device {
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

impl AsyncWrite for Device {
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
