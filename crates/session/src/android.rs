//! Android emulators that go through the proxy.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{MutexGuard, PoisonError},
};

use peekwire_platform::Android;
use serde::Serialize;

use crate::Session;

#[derive(Debug, Serialize)]
pub struct AndroidState {
    /// Where the Android SDK is, if it was found.
    pub sdk: Option<PathBuf>,
    pub devices: Vec<Device>,
}

#[derive(Debug, Serialize)]
pub struct Device {
    pub name: String,
    pub running: bool,
    /// Its apps go through PeekWire.
    pub connected: bool,
}

impl Session {
    fn find_android(&self) -> Option<Android> {
        let chosen = self.lock().settings.android_sdk.clone();
        Android::find(chosen.as_deref())
    }

    fn connected(&self) -> MutexGuard<'_, HashMap<String, u16>> {
        self.android.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn need_android(&self) -> Result<Android, String> {
        self.find_android()
            .ok_or_else(|| "the Android SDK was not found".to_owned())
    }

    pub fn android(&self) -> Result<AndroidState, String> {
        let Some(android) = self.find_android() else {
            return Ok(AndroidState {
                sdk: None,
                devices: vec![],
            });
        };
        self.clear_android();
        let port = self.proxy_addr().ok().map(|addr| addr.port());
        let devices = android.devices().map_err(|e| e.to_string())?;
        let mut connected = self.connected();
        // The next device may get the same serial.
        connected.retain(|serial, _| {
            let mut serials = devices.iter().filter_map(|device| device.serial.as_ref());
            serials.any(|running| running == serial)
        });
        let devices = devices.into_iter().map(|device| Device {
            running: device.serial.is_some(),
            connected: device.serial.is_some_and(|serial| {
                // It keeps looking for the port that it was given.
                port.is_some() && connected.get(&serial).copied() == port
            }),
            name: device.name,
        });
        Ok(AndroidState {
            sdk: Some(android.sdk().to_owned()),
            devices: devices.collect(),
        })
    }

    pub fn set_android_sdk(&self, sdk: PathBuf) -> Result<(), String> {
        if Android::find(Some(&sdk)).is_none_or(|android| android.sdk() != sdk) {
            return Err(
                "this folder has no Android SDK: “platform-tools” and “emulator” should be in it"
                    .to_owned(),
            );
        }
        self.lock().settings.android_sdk = Some(sdk);
        self.save()
    }

    /// Take our proxy out of devices that kept it from an earlier time, or that
    /// look for a port that is no longer ours.
    pub fn clear_android(&self) {
        // A device that is being connected looks like one of these.
        let Ok(_connecting) = self.connecting_android.try_lock() else {
            return;
        };
        let Some(android) = self.find_android() else {
            return;
        };
        let port = self.proxy_addr().ok().map(|addr| addr.port());
        let connected = self.connected().clone();
        let is_connected = |serial: &str| port.is_some() && connected.get(serial).copied() == port;
        if let Err(error) = android.clear_leftovers(&self.dir, is_connected) {
            eprintln!("cannot disconnect an Android device: {error}");
        }
    }

    /// Start a device if needed and connect it. May take minutes.
    pub fn open_android(&self, name: &str) -> Result<(), String> {
        let connecting = self.connecting_android.lock();
        let _connecting = connecting.unwrap_or_else(PoisonError::into_inner);
        let launcher = self.launcher()?;
        let serial = self.need_android()?.open(name, &launcher);
        let serial = serial.map_err(|e| e.to_string())?;
        let port = launcher.proxy.port();
        // It may be another device than before.
        self.android_apps().remove(&serial);
        self.connected().insert(serial, port);
        Ok(())
    }

    /// The name of an app that is known already. See
    /// [`Event::ClientConnected`](peekwire_engine::Event::ClientConnected).
    pub(super) fn known_android_app(&self, guest: &str) -> Option<String> {
        let (serial, uid) = split(guest)?;
        if uid < 10_000 {
            return Some("Android system".to_owned());
        }
        let apps = self.android_apps();
        let name = apps.get(serial)?.get(&uid)?;
        // The computer may have a program with the same name.
        Some(format!("{name} (Android)"))
    }

    /// Ask the device for its name.
    pub(super) fn find_android_app(&self, guest: &str) -> String {
        let asking = self.asking_android.lock();
        let _asking = asking.unwrap_or_else(PoisonError::into_inner);
        // Apps open many connections at once, and one answer is for all.
        if let Some(name) = self.known_android_app(guest) {
            return name;
        }
        if let (Some((serial, uid)), Some(android)) = (split(guest), self.find_android()) {
            let mut apps = android.apps(serial).unwrap_or_default();
            // It is not asked again for one that it does not know.
            let number = || format!("app {uid}");
            apps.entry(uid).or_insert_with(number);
            self.android_apps().insert(serial.to_owned(), apps);
        }
        self.known_android_app(guest)
            .unwrap_or_else(|| "Android".to_owned())
    }

    fn android_apps(&self) -> MutexGuard<'_, HashMap<String, HashMap<u32, String>>> {
        self.android_apps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Without this, apps go on through PeekWire, or past it if it is closed.
    pub fn disconnect_android(&self) {
        let connected = std::mem::take(&mut *self.connected());
        if connected.is_empty() {
            return;
        }
        if let Some(android) = self.find_android() {
            for serial in connected.keys() {
                let _ = android.disconnect(serial);
            }
        }
    }

    /// Install an app on a running device. Several files are the parts of one.
    pub fn install_on_android(&self, name: &str, files: &[PathBuf]) -> Result<(), String> {
        let android = self.need_android()?;
        let devices = android.devices().map_err(|e| e.to_string())?;
        let device = devices.into_iter().find(|device| device.name == name);
        let serial = device.and_then(|device| device.serial);
        let serial = serial.ok_or("this device is not running")?;
        let installed = android.install(&serial, files);
        // An app may have got the id of another one that was removed.
        self.android_apps().remove(&serial);
        installed.map_err(|e| e.to_string())
    }
}

/// The device and the user id of an app.
fn split(guest: &str) -> Option<(&str, u32)> {
    let (serial, uid) = guest.split_once('/')?;
    Some((serial, uid.parse().ok()?))
}
