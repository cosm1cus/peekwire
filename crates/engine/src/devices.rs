use std::{
    net::{IpAddr, SocketAddr},
    sync::{Mutex, MutexGuard, PoisonError},
};

use rama::{
    Layer, Service,
    extensions::{Extension, Extensions, ExtensionsRef},
    http::{Request, Response, StatusCode, service::web::response::IntoResponse},
    net::stream::SocketInfo,
};
use tokio::sync::watch;

use crate::local::is_for_proxy;

/// Without lookalikes, because it may have to be typed.
const KEY_LETTERS: &[u8; 31] = b"abcdefghjkmnpqrstuvwxyz23456789";
const KEY_LENGTH: usize = 10;
/// Enough for any desk. Protects against someone who tries many addresses.
const MAX_DEVICES: usize = 100;

const REFUSED: &str = "This device may not use PeekWire yet. \
Allow it in the PeekWire window on the computer, or scan the QR code there.\n";

/// Another device on the network that used the proxy, or tried to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub address: IpAddr,
    /// Such as `iPhone`, once it opened our page.
    pub name: Option<String>,
    pub allowed: bool,
    /// Sent traffic through the proxy since it was allowed.
    pub connected: bool,
    /// Opened our page over TLS, so it accepts the certificate.
    pub trusts: bool,
}

/// Decides which other devices may use the proxy. This computer always may.
///
/// A device is let in by the secret in the QR code, or by the user.
pub struct Devices {
    key: Mutex<String>,
    known: Mutex<Vec<Device>>,
    /// Changes when a device was locked out.
    forgotten: watch::Sender<()>,
}

impl Default for Devices {
    fn default() -> Self {
        Self::new()
    }
}

impl Devices {
    pub fn new() -> Self {
        Self {
            key: Mutex::new(new_key()),
            known: Mutex::default(),
            forgotten: watch::Sender::default(),
        }
    }

    /// The secret. Opening `/<key>` on the proxy lets a device in.
    pub fn key(&self) -> String {
        let key = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        key.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Device>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// In the order they came.
    pub fn list(&self) -> Vec<Device> {
        self.lock().clone()
    }

    pub fn allow(&self, address: IpAddr) {
        self.change(address, |device| device.allowed = true);
    }

    /// Lock a device out again. The secret changes, because this device may
    /// know it. Others that are allowed stay so.
    pub fn forget(&self, address: IpAddr) {
        *self.key.lock().unwrap_or_else(PoisonError::into_inner) = new_key();
        self.lock().retain(|device| device.address != address);
        self.forgotten.send_replace(());
    }

    /// Waits until a device that uses the proxy is locked out.
    pub(crate) async fn locked_out(&self, peer: Peer) {
        let mut forgotten = self.forgotten.subscribe();
        while self.is_allowed(peer) {
            // The sender lives as long as `self`.
            let _ = forgotten.changed().await;
        }
    }

    fn change(&self, address: IpAddr, change: impl FnOnce(&mut Device)) {
        let mut known = self.lock();
        if let Some(device) = known.iter_mut().find(|device| device.address == address) {
            return change(device);
        }
        if known.len() >= MAX_DEVICES {
            // Someone may be flooding the list, so only strangers make room.
            let Some(stranger) = known.iter().position(|device| !device.allowed) else {
                return;
            };
            known.remove(stranger);
        }
        let mut device = Device {
            address,
            name: None,
            allowed: false,
            connected: false,
            trusts: false,
        };
        change(&mut device);
        known.push(device);
    }

    /// Whether this device may use the proxy. A stranger is put on the list.
    pub(crate) fn admits(&self, peer: Peer) -> bool {
        let mut allowed = peer.local;
        if !peer.local {
            self.change(peer.address, |device| {
                allowed = device.allowed;
                device.connected |= allowed;
            });
        }
        allowed
    }

    /// Whether a device has the certificate. `None` for this computer.
    pub(crate) fn trusts(&self, peer: Peer) -> Option<bool> {
        if peer.guest {
            return Some(true);
        }
        let known = self.lock();
        let device = known.iter().find(|device| device.address == peer.address);
        (!peer.local).then(|| device.is_some_and(|device| device.trusts))
    }

    /// A device accepted our certificate.
    pub(crate) fn accepted(&self, peer: Peer) {
        let mut known = self.lock();
        let device = known.iter_mut().find(|d| d.address == peer.address);
        if let Some(device) = device.filter(|_| !peer.local) {
            device.trusts = true;
        }
    }

    /// Whether this device may use the proxy, without leaving a trace.
    pub(crate) fn is_allowed(&self, peer: Peer) -> bool {
        let known = self.lock();
        let mut known = known.iter();
        peer.local || known.any(|device| device.address == peer.address && device.allowed)
    }

    /// A device opened our page. `key` is what it knows.
    pub(crate) fn visited(&self, peer: Peer, key: &str, agent: &str, secure: bool) {
        if peer.local {
            return;
        }
        let is_right = key == self.key();
        self.change(peer.address, |device| {
            device.allowed |= is_right;
            device.trusts |= secure;
            if let Some(name) = name_of(agent) {
                device.name = Some(name.to_owned());
            }
        });
    }
}

fn new_key() -> String {
    let mut random = [0; KEY_LENGTH];
    aws_lc_rs::rand::fill(&mut random).expect("the system has no random numbers");
    let key = random.map(|byte| KEY_LETTERS[usize::from(byte) % KEY_LETTERS.len()] as char);
    key.iter().collect()
}

/// The kind of device, from the `User-Agent` of its browser.
pub(crate) fn name_of(agent: &str) -> Option<&'static str> {
    // An Android browser may claim to be anything else besides.
    ["Android", "iPhone", "iPad", "Windows", "Macintosh", "Linux"]
        .into_iter()
        .find(|name| agent.contains(name))
        .map(|name| if name == "Macintosh" { "Mac" } else { name })
}

/// The other end of a connection to the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Extension)]
pub(crate) struct Peer {
    pub(crate) address: IpAddr,
    /// This computer itself.
    pub(crate) local: bool,
    /// An emulator on this computer, which has the certificate.
    pub(crate) guest: bool,
}

impl Peer {
    pub(crate) fn of(info: &SocketInfo) -> Self {
        let peer: SocketAddr = info.peer_addr().into();
        let address = peer.ip().to_canonical();
        let own: Option<SocketAddr> = info.local_addr().map(Into::into);
        // Under the address it has on the network, this computer is still itself.
        let is_same = own.is_some_and(|own| own.ip().to_canonical() == address);
        Self {
            address,
            local: address.is_loopback() || is_same,
            guest: false,
        }
    }

    /// Whoever cannot be told apart counts as a stranger.
    pub(crate) fn from(extensions: &Extensions) -> Self {
        extensions.get_ref::<Self>().copied().unwrap_or(Self {
            address: IpAddr::from([0, 0, 0, 0]),
            local: false,
            guest: false,
        })
    }
}

/// Turns away the traffic of devices that are not allowed. They still get the
/// pages that explain what to do.
#[derive(Clone)]
pub(crate) struct AdmitLayer(pub(crate) std::sync::Arc<Devices>);

impl<S> Layer<S> for AdmitLayer {
    type Service = Admit<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Admit {
            devices: self.0.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Admit<S> {
    devices: std::sync::Arc<Devices>,
    inner: S,
}

impl<S: Service<Request, Output = Response>> Service<Request> for Admit<S> {
    type Output = Response;
    type Error = S::Error;

    async fn serve(&self, req: Request) -> Result<Response, S::Error> {
        if is_for_proxy(&req) || self.devices.admits(Peer::from(req.extensions())) {
            self.inner.serve(req).await
        } else {
            Ok((StatusCode::FORBIDDEN, REFUSED).into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    fn peer(last: u8) -> Peer {
        Peer {
            address: IpAddr::from([192, 168, 1, last]),
            local: false,
            guest: false,
        }
    }

    #[test]
    fn strangers_are_let_in_by_the_key_or_the_user() {
        let devices = Devices::new();
        let here = Peer {
            local: true,
            guest: false,
            ..peer(1)
        };
        assert!(devices.admits(here));
        assert!(devices.list().is_empty(), "this computer is no device");

        assert!(!devices.admits(peer(2)));
        devices.visited(peer(2), "wrong", "Mozilla/5.0 (iPhone; CPU)", false);
        assert!(!devices.admits(peer(2)));
        devices.visited(peer(2), &devices.key(), "Mozilla/5.0 (iPhone; CPU)", false);
        assert!(devices.admits(peer(2)));
        let device = &devices.list()[0];
        assert_eq!(device.name.as_deref(), Some("iPhone"));
        assert!(device.connected && !device.trusts);
        assert_eq!(devices.trusts(peer(2)), Some(false));
        devices.accepted(peer(2));
        assert_eq!(devices.trusts(peer(2)), Some(true));
        assert_eq!(devices.trusts(here), None);

        assert!(!devices.admits(peer(3)));
        devices.allow(peer(3).address);
        assert!(devices.admits(peer(3)));
        let old_key = devices.key();
        devices.forget(peer(3).address);
        devices.visited(peer(3), &old_key, "", false);
        assert!(!devices.admits(peer(3)), "the old link is of no use");
        assert!(devices.admits(peer(2)));
    }

    #[tokio::test]
    async fn a_device_notices_that_it_is_locked_out() {
        let devices = Devices::new();
        devices.allow(peer(1).address);
        devices.allow(peer(2).address);
        let out = devices.locked_out(peer(1));
        tokio::pin!(out);
        let still = Duration::from_millis(50);
        assert!(timeout(still, &mut out).await.is_err());
        devices.forget(peer(2).address);
        assert!(timeout(still, &mut out).await.is_err());
        devices.forget(peer(1).address);
        timeout(Duration::from_secs(5), out).await.unwrap();
    }

    #[test]
    fn a_flood_of_strangers_does_not_push_out_a_device() {
        let devices = Devices::new();
        devices.allow(peer(1).address);
        for last in 2..=250 {
            devices.admits(peer(last));
        }
        assert_eq!(devices.list().len(), MAX_DEVICES);
        assert!(devices.admits(peer(1)));
    }

    #[test]
    fn every_key_is_new() {
        let (a, b) = (Devices::new(), Devices::new());
        assert_eq!(a.key().len(), KEY_LENGTH);
        assert_ne!(a.key(), b.key());
    }
}
