//! Starting browsers, terminals and Android whose traffic goes through PeekWire, while
//! the rest of the computer stays as it is.

mod android;
mod browser;
mod environment;
mod terminal;

use std::{
    env,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

pub use android::{Android, AndroidDevice};
pub use browser::{Browser, browsers};
pub use terminal::Shell;

use crate::PlatformError;

/// How started programs reach PeekWire.
pub struct Launcher<'a> {
    pub proxy: SocketAddr,
    pub cert_pem: &'a str,
    /// The hash of the public key of that certificate.
    pub cert_key: [u8; 32],
    /// Whether browsers accept the certificate already.
    pub is_trusted: bool,
    /// For profiles and settings of the started programs.
    pub dir: PathBuf,
}

/// Why this program cannot be started like that.
fn refused(program: &str, message: impl ToString) -> PlatformError {
    PlatformError::Command {
        command: program.to_owned(),
        message: message.to_string(),
    }
}

/// Start a program that goes on when PeekWire ends.
fn start(mut command: Command) -> Result<(), PlatformError> {
    let program = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    leave_app_image(&mut command);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|error| refused(&program, error))?;
    // Somebody has to take note of its end.
    thread::spawn(move || child.wait());
    Ok(())
}

/// An AppImage brings its own libraries, which other programs must not use.
pub(crate) fn leave_app_image(command: &mut Command) {
    let Some(image) = env::var_os("APPDIR").filter(|dir| !dir.is_empty()) else {
        return;
    };
    for (name, value) in env::vars_os() {
        let parts: Vec<_> = env::split_paths(&value).collect();
        let is_foreign = |path: &PathBuf| !path.starts_with(Path::new(&image));
        if parts.iter().all(is_foreign) {
            continue;
        }
        let kept = env::join_paths(parts.into_iter().filter(is_foreign)).unwrap_or_default();
        if kept.is_empty() {
            command.env_remove(name);
        } else {
            command.env(name, kept);
        }
    }
}

/// Find a program the way a shell does.
fn in_path(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
}
