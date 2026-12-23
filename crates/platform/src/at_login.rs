//! One command that the system runs when the user signs in the next time.
//!
//! It is only there while there is something to put back, so that nothing of
//! PeekWire starts by itself on other days.

use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

/// The entry of one data folder, so that a second copy of PeekWire has its own.
pub(crate) struct AtLogin {
    name: String,
}

impl AtLogin {
    pub(crate) fn new(data_dir: &Path) -> Self {
        let folder = data_dir.file_name().unwrap_or_default().to_string_lossy();
        let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
        let folder = folder.replace(|c| !is_plain(c), "-");
        Self {
            name: format!("peekwire-restore-proxy.{folder}"),
        }
    }

    /// Replaces the last one.
    pub(crate) fn set(&self, args: &[&OsStr]) -> io::Result<()> {
        let program = this_program()?;
        let mut command = vec![text(program.as_os_str())?];
        for arg in args {
            command.push(text(arg)?);
        }
        os::set(&self.name, &command)
    }

    pub(crate) fn clear(&self) -> io::Result<()> {
        match os::clear(&self.name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn text(part: &OsStr) -> io::Result<&str> {
    part.to_str()
        .filter(|part| !part.contains(['\n', '\r', '\0']))
        .ok_or_else(|| io::Error::other("the path has characters that cannot be written down"))
}

/// Where this program will still be after a restart.
fn this_program() -> io::Result<PathBuf> {
    // The program inside an AppImage is gone with the running one.
    if let Some(image) = env::var_os("APPIMAGE").filter(|_| cfg!(target_os = "linux")) {
        return Ok(image.into());
    }
    let program = env::current_exe()?;
    if cfg!(target_os = "macos") && is_temporary(&program) {
        return Err(io::Error::other(
            "move PeekWire to the Applications folder first",
        ));
    }
    Ok(program)
}

/// macOS runs apps from another place until they were moved out of the folder
/// for downloads, and disk images may be closed.
fn is_temporary(program: &Path) -> bool {
    program.starts_with("/Volumes")
        || program
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use std::io;

    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
    };

    /// Windows deletes what is in there before it runs it.
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
    /// Longer ones are not run.
    const MAX_COMMAND: usize = 260;

    pub(super) fn set(name: &str, command: &[&str]) -> io::Result<()> {
        let line = line(command);
        if line.encode_utf16().count() > MAX_COMMAND {
            return Err(io::Error::other("the path of PeekWire is too long"));
        }
        let (key, name, line) = (wide(KEY), wide(name), wide(&line));
        // SAFETY: all texts end with a zero and live until the end of the call,
        // and the size is that of the last one in bytes.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                line.as_ptr().cast(),
                size_of_val(line.as_slice()) as u32,
            )
        };
        done(status)
    }

    pub(super) fn clear(name: &str) -> io::Result<()> {
        let (key, name) = (wide(KEY), wide(name));
        // SAFETY: both texts end with a zero and live until the end of the call.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        done(status)
    }

    fn done(status: u32) -> io::Result<()> {
        match status {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Paths have no quotes. Before the last quote, a backslash counts double.
    pub(super) fn line(command: &[&str]) -> String {
        let quoted = command.iter().map(|part| {
            let slashes = part.len() - part.trim_end_matches('\\').len();
            format!("\"{part}{}\"", "\\".repeat(slashes))
        });
        quoted.collect::<Vec<_>>().join(" ")
    }
}

#[cfg(unix)]
mod os {
    use std::{env, fs, io, path::PathBuf};

    pub(super) fn set(name: &str, command: &[&str]) -> io::Result<()> {
        let file = file(name)?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(file, content(name, command))
    }

    pub(super) fn clear(name: &str) -> io::Result<()> {
        fs::remove_file(file(name)?)
    }

    fn home() -> io::Result<PathBuf> {
        env::home_dir().ok_or_else(|| io::Error::other("there is no home folder"))
    }

    #[cfg(target_os = "macos")]
    fn file(name: &str) -> io::Result<PathBuf> {
        Ok(home()?.join(format!("Library/LaunchAgents/{name}.plist")))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn content(name: &str, command: &[&str]) -> String {
        let parts: String = command
            .iter()
            .map(|part| {
                let part = part
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                format!("    <string>{part}</string>\n")
            })
            .collect();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{name}</string>
  <key>ProgramArguments</key>
  <array>
{parts}  </array>
  <key>RunAtLoad</key>
  <true/>
</dict>
</plist>
"#
        )
    }

    #[cfg(target_os = "linux")]
    fn file(name: &str) -> io::Result<PathBuf> {
        let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = match config.filter(|folder| folder.is_absolute()) {
            Some(folder) => folder,
            None => home()?.join(".config"),
        };
        Ok(config.join(format!("autostart/{name}.desktop")))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn content(_name: &str, command: &[&str]) -> String {
        let quoted = command.iter().map(|part| {
            let mut quoted = String::from("\"");
            for c in part.chars() {
                match c {
                    // Escaped once for the quotes and once for the file.
                    '\\' => quoted.push_str(r"\\\\"),
                    '"' | '`' | '$' => {
                        quoted.push_str(r"\\");
                        quoted.push(c);
                    }
                    '%' => quoted.push_str("%%"),
                    c => quoted.push(c),
                }
            }
            quoted + "\""
        });
        let line = quoted.collect::<Vec<_>>().join(" ");
        format!(
            "[Desktop Entry]\nType=Application\nName=PeekWire: restore the proxy settings\n\
             Comment=Runs once after a power cut\nExec={line}\nTerminal=false\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_data_folder_has_an_entry_of_its_own() {
        let name = |dir: &str| AtLogin::new(Path::new(dir)).name;
        assert_eq!(
            name("/home/me/io.github.cosm1cus.peekwire"),
            "peekwire-restore-proxy.io.github.cosm1cus.peekwire"
        );
        assert_eq!(name("/a/my data\u{456}"), "peekwire-restore-proxy.my-data-");
    }

    #[test]
    fn apps_that_were_not_moved_yet_are_recognised() {
        let is_temporary = |program: &str| super::is_temporary(Path::new(program));
        assert!(is_temporary(
            "/Volumes/PeekWire/PeekWire.app/Contents/MacOS/peekwire"
        ));
        assert!(is_temporary(
            "/private/var/folders/x/T/AppTranslocation/1/d/PeekWire.app/Contents/MacOS/peekwire"
        ));
        assert!(!is_temporary(
            "/Applications/PeekWire.app/Contents/MacOS/peekwire"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn commands_are_quoted() {
        let line = os::line(&[r"C:\Program Files\p.exe", "--a", r"D:\"]);
        assert_eq!(line, r#""C:\Program Files\p.exe" "--a" "D:\\""#);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn commands_are_escaped() {
        let content = os::content("name", &["/a b/R&D", "--a"]);
        assert!(content.contains("<string>/a b/R&amp;D</string>\n    <string>--a</string>"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn commands_are_quoted() {
        let content = os::content("name", &[r#"/a b/100%$x\"#, "--a"]);
        assert!(
            content.contains("\nExec=\"/a b/100%%\\\\$x\\\\\\\\\" \"--a\"\n"),
            "{content}"
        );
    }
}
