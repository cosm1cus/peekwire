//! What PeekWire needs from the operating system.
//!
//! Everything here blocks, so call it away from the proxy's own tasks.

mod at_login;
mod ca_files;
#[cfg(windows)]
mod copies;
mod lan;
mod launch;
mod private;
mod process;
mod proxy;
mod trust;

pub use ca_files::{CaFileError, load_or_create_ca, load_or_create_token, replace_token};
#[cfg(windows)]
pub use copies::wait_for_ending_copy;
pub use lan::{LanAddress, lan_addresses};
pub use launch::{Android, AndroidDevice, Browser, Launcher, Shell, browsers};
pub use private::{CertificateFileError, load_secret, read_certificate, save_secret};
pub use process::{Process, Program, find_processes, name_clients, running_apps, running_programs};
pub use proxy::{Guard, SystemProxy, run_guard};
pub use trust::{Trust, install_trust, remove_trust, trust};

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("this desktop has no system proxy setting that PeekWire can change")]
    NoSystemProxy,
    #[error("{command} failed: {message}")]
    Command { command: String, message: String },
    #[error("invalid certificate")]
    Certificate,
    #[error("the saved proxy settings are damaged: {0}")]
    Saved(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Run a program and return what it printed.
#[cfg(unix)]
fn run(program: &str, args: &[&str]) -> Result<String, PlatformError> {
    let command = || format!("{program} {}", args.first().unwrap_or(&""));
    let mut started = std::process::Command::new(program);
    started.args(args).env("LC_ALL", "C");
    launch::leave_app_image(&mut started);
    let output = started.output().map_err(|e| PlatformError::Command {
        command: command(),
        message: e.to_string(),
    })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    Err(PlatformError::Command {
        command: command(),
        message: match (stderr.trim(), stdout.trim()) {
            ("", "") => output.status.to_string(),
            ("", text) | (text, _) => text.to_owned(),
        },
    })
}
