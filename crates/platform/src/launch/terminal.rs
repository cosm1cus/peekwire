use std::{fs, path::PathBuf, process::Command};

use serde::{Deserialize, Serialize};

use super::{Launcher, start};
use crate::PlatformError;

/// What a line is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Shell {
    PowerShell,
    /// bash, zsh and their relatives.
    Posix,
}

impl Launcher<'_> {
    /// Open a terminal whose programs go through PeekWire.
    pub fn open_terminal(&self) -> Result<(), PlatformError> {
        start(self.terminal()?)
    }

    /// A line that does the same for a terminal that is already open.
    pub fn line_for(&self, shell: Shell) -> Result<String, PlatformError> {
        let file = self.write_script(shell)?;
        let mut path = file.display().to_string();
        if cfg!(windows) && shell == Shell::Posix {
            path = path.replace('\\', "/");
        }
        let path = quoted(&path, shell);
        Ok(match shell {
            // Running the file itself may be forbidden.
            Shell::PowerShell => format!("Get-Content -Raw {path} | Invoke-Expression"),
            Shell::Posix => format!(". {path}"),
        })
    }

    fn write_script(&self, shell: Shell) -> Result<PathBuf, PlatformError> {
        let variables = self.environment()?;
        let mut script = String::new();
        for (name, value) in &variables {
            let value = quoted(value, shell);
            script += &match shell {
                Shell::PowerShell => format!("$env:{name} = {value}\n"),
                Shell::Posix => format!("export {name}={value}\n"),
            };
        }
        let note = format!("This terminal goes through PeekWire at {}.", self.proxy);
        script += &match shell {
            Shell::PowerShell => format!("Write-Host '{note}'\n"),
            Shell::Posix => format!("echo '{note}'\n"),
        };
        let name = match shell {
            // Without a mark, Windows PowerShell reads another encoding.
            Shell::PowerShell => {
                script.insert(0, '\u{feff}');
                "peekwire.ps1"
            }
            Shell::Posix => "peekwire.sh",
        };
        let path = self.dir.join("terminal").join(name);
        fs::write(&path, script)?;
        Ok(path)
    }

    #[cfg(windows)]
    fn terminal(&self) -> Result<Command, PlatformError> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let line = self.line_for(Shell::PowerShell)?;
        let shell = match super::in_path("pwsh") {
            Some(_) => "pwsh",
            None => "powershell",
        };
        // `start` opens a window with input and output of its own.
        let mut command = Command::new("cmd");
        command
            .raw_arg(format!(
                "/d /c start \"PeekWire\" {shell} -NoLogo -NoExit -Command \"{line}\""
            ))
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(home) = std::env::home_dir() {
            command.current_dir(home);
        }
        Ok(command)
    }

    /// A script that ends in the shell of the user. Terminals often belong to a
    /// process that is already open, so variables would not reach them.
    #[cfg(unix)]
    fn script_for_terminal(&self) -> Result<PathBuf, PlatformError> {
        use std::os::unix::fs::PermissionsExt;
        let line = self.line_for(Shell::Posix)?;
        let path = self.dir.join("terminal/PeekWire.command");
        let script = format!("#!/bin/sh\ncd\n{line}\nexec \"${{SHELL:-/bin/sh}}\" -i\n");
        fs::write(&path, script)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(path)
    }

    #[cfg(target_os = "macos")]
    fn terminal(&self) -> Result<Command, PlatformError> {
        let mut command = Command::new("open");
        command
            .args(["-a", "Terminal"])
            .arg(self.script_for_terminal()?);
        Ok(command)
    }

    #[cfg(target_os = "linux")]
    fn terminal(&self) -> Result<Command, PlatformError> {
        /// Terminals, and how they are told what to run.
        const TERMINALS: [(&str, &str); 11] = [
            ("x-terminal-emulator", "-e"),
            ("ptyxis", "--"),
            ("gnome-terminal", "--"),
            ("kgx", "--"),
            ("konsole", "-e"),
            ("xfce4-terminal", "-x"),
            ("kitty", "--"),
            ("alacritty", "-e"),
            ("wezterm", "-e"),
            ("foot", "--"),
            ("xterm", "-e"),
        ];
        let script = self.script_for_terminal()?;
        let chosen = std::env::var("TERMINAL").ok();
        let found = chosen
            .iter()
            .map(|name| (name.as_str(), "-e"))
            .chain(TERMINALS)
            .find_map(|(name, run)| Some((super::in_path(name)?, run)));
        let (program, run) = found.ok_or_else(|| {
            super::refused("terminal", "none was found. Copy the line for one instead")
        })?;
        let mut command = Command::new(program);
        command.arg(run).arg(script);
        Ok(command)
    }
}

fn quoted(text: &str, shell: Shell) -> String {
    match shell {
        // It takes the typographic ones for the plain one.
        Shell::PowerShell => {
            let mut quoted = String::from("'");
            for letter in text.chars() {
                quoted.push(letter);
                if matches!(letter, '\'' | '\u{2018}'..='\u{201b}') {
                    quoted.push(letter);
                }
            }
            quoted + "'"
        }
        Shell::Posix => format!("'{}'", text.replace('\'', r"'\''")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apostrophes_do_not_end_a_text() {
        let name = "it's Дем\u{2019}ян \u{2018}\u{201a}\u{201b}";
        assert_eq!(
            quoted(name, Shell::PowerShell),
            "'it''s Дем\u{2019}\u{2019}ян \u{2018}\u{2018}\u{201a}\u{201a}\u{201b}\u{201b}'"
        );
        assert_eq!(
            quoted(name, Shell::Posix),
            "'it'\\''s Дем\u{2019}ян \u{2018}\u{201a}\u{201b}'"
        );
    }
}
