use std::{
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use serde::{Deserialize, Serialize};

use crate::PlatformError;

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod os;

const SAVED_FILE: &str = "system-proxy.json";

/// What must be undone, written before anything is changed.
#[derive(Serialize, Deserialize)]
struct Saved {
    addr: SocketAddr,
    previous: os::Settings,
}

/// Switches the system proxy to PeekWire and back.
///
/// The settings found before are kept in a file, so they can be put back even
/// if PeekWire was killed.
pub struct SystemProxy {
    saved: PathBuf,
}

impl SystemProxy {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            saved: data_dir.join(SAVED_FILE),
        }
    }

    pub fn enable(&self, addr: SocketAddr) -> Result<(), PlatformError> {
        self.restore()?;
        let previous = os::read()?;
        let ours = os::ours(&previous, addr);
        if let Some(dir) = self.saved.parent() {
            fs::create_dir_all(dir)?;
        }
        // Renaming makes sure that the file is either whole or not there.
        let new = self.saved.with_extension("new");
        fs::write(&new, serde_json::to_vec_pretty(&Saved { addr, previous })?)?;
        fs::rename(&new, &self.saved)?;
        os::apply(&ours).inspect_err(|_| {
            let _ = self.restore();
        })
    }

    /// Put back the settings from before [`enable`](Self::enable), also after a
    /// crash. Settings changed by someone else in the meantime are left alone.
    pub fn restore(&self) -> Result<(), PlatformError> {
        let text = match fs::read(&self.saved) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let saved: Saved = serde_json::from_slice(&text)?;
        if os::uses(&os::read()?, saved.addr) {
            os::apply(&saved.previous)?;
        }
        fs::remove_file(&self.saved)?;
        Ok(())
    }

    /// Whether the system proxy points to `addr` right now.
    pub fn is_enabled(&self, addr: SocketAddr) -> bool {
        os::read().is_ok_and(|settings| os::uses(&settings, addr))
    }

    pub fn is_supported() -> bool {
        os::read().is_ok()
    }
}

/// A process that outlives this one and restores the system proxy after it,
/// however it ends. Without that, a crash would cut off every application.
pub struct Guard {
    _child: Child,
}

impl Guard {
    /// Run `command`, which must call [`run_guard`].
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
        }
        // Ctrl+C in a terminal must not reach it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.spawn().map(|child| Self { _child: child })
    }
}

/// Wait until the parent process is gone, then restore the system proxy.
pub fn run_guard(data_dir: &Path) -> Result<(), PlatformError> {
    // The parent never writes. Its end closes the pipe, whatever the reason.
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
    SystemProxy::new(data_dir).restore()
}
