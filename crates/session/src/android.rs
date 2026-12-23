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

    /// Start a device if needed and connect it. May take minutes.
    pub fn open_android(&self, name: &str) -> Result<(), String> {
        let launcher = self.launcher()?;
        let serial = self.need_android()?.open(name, &launcher);
        let serial = serial.map_err(|e| e.to_string())?;
        let port = launcher.proxy.port();
        self.connected().insert(serial, port);
        Ok(())
    }

    /// Without this, a device has no internet after PeekWire is closed.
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
        android.install(&serial, files).map_err(|e| e.to_string())
    }
}
