use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use base64::{Engine, prelude::BASE64_STANDARD};
use serde::Serialize;

use super::{Launcher, refused, start};
use crate::PlatformError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Chromium,
    Firefox,
}

/// A browser on this computer.
#[derive(Debug, Clone, Serialize)]
pub struct Browser {
    pub id: &'static str,
    pub name: &'static str,
    #[serde(skip)]
    pub program: PathBuf,
    #[serde(skip)]
    kind: Kind,
}

/// A browser, and where to look for it.
struct Known {
    id: &'static str,
    name: &'static str,
    kind: Kind,
    /// Below the folders for programs.
    windows: &'static str,
    /// The name of its bundle and of the program inside.
    macos: &'static str,
    linux: &'static [&'static str],
}

const KNOWN: [Known; 5] = [
    Known {
        id: "chrome",
        name: "Chrome",
        kind: Kind::Chromium,
        windows: r"Google\Chrome\Application\chrome.exe",
        macos: "Google Chrome",
        linux: &["google-chrome", "google-chrome-stable"],
    },
    Known {
        id: "chromium",
        name: "Chromium",
        kind: Kind::Chromium,
        windows: r"Chromium\Application\chrome.exe",
        macos: "Chromium",
        linux: &["chromium", "chromium-browser"],
    },
    Known {
        id: "edge",
        name: "Edge",
        kind: Kind::Chromium,
        windows: r"Microsoft\Edge\Application\msedge.exe",
        macos: "Microsoft Edge",
        linux: &["microsoft-edge", "microsoft-edge-stable"],
    },
    Known {
        id: "brave",
        name: "Brave",
        kind: Kind::Chromium,
        windows: r"BraveSoftware\Brave-Browser\Application\brave.exe",
        macos: "Brave Browser",
        linux: &["brave-browser", "brave"],
    },
    Known {
        id: "firefox",
        name: "Firefox",
        kind: Kind::Firefox,
        windows: r"Mozilla Firefox\firefox.exe",
        macos: "Firefox",
        linux: &["firefox"],
    },
];

/// The browsers on this computer that can be started through PeekWire.
pub fn browsers() -> Vec<Browser> {
    let installed = |known: &Known| {
        Some(Browser {
            id: known.id,
            name: known.name,
            program: find(known)?,
            kind: known.kind,
        })
    };
    KNOWN.iter().filter_map(installed).collect()
}

fn find(known: &Known) -> Option<PathBuf> {
    if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(env::var_os)
            .map(|dir| Path::new(&dir).join(known.windows))
            .find(|path| path.is_file())
    } else if cfg!(target_os = "macos") {
        let name = known.macos;
        // The program of Firefox is written in small letters.
        let program = match known.kind {
            Kind::Chromium => name,
            Kind::Firefox => known.id,
        };
        let home = env::home_dir().unwrap_or_default();
        [PathBuf::from("/"), home]
            .iter()
            .map(|dir| dir.join(format!("Applications/{name}.app/Contents/MacOS/{program}")))
            .find(|path| path.is_file())
    } else {
        known.linux.iter().find_map(|name| super::in_path(name))
    }
}

/// Snaps cannot read hidden folders, only one of their own. Returns the name of
/// the snap that `program` starts.
fn snap(program: &Path) -> Option<String> {
    const SNAPS: &str = "/snap/bin/";
    let real = fs::canonicalize(program).unwrap_or_default();
    if program.starts_with(SNAPS) || real.ends_with("bin/snap") {
        return Some(program.file_name()?.to_str()?.to_owned());
    }
    // Ubuntu has scripts in place of the packages that became snaps.
    if fs::metadata(program).ok()?.len() > 10_000 {
        return None;
    }
    let script = fs::read_to_string(program).ok()?;
    let name = script.split_once(SNAPS)?.1;
    let name: String = name
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    Some(name).filter(|name| !name.is_empty())
}

impl Browser {
    /// Open a window of its own, with a profile that is only used here.
    pub fn open(&self, launcher: &Launcher, address: Option<&str>) -> Result<(), PlatformError> {
        let mut command = self.command(launcher)?;
        command.args(address);
        start(command)
    }

    /// What opens this window. Writes the settings that the browser needs.
    pub fn command(&self, launcher: &Launcher) -> Result<Command, PlatformError> {
        let profile = self.profile(launcher);
        fs::create_dir_all(&profile)?;
        let mut command = Command::new(&self.program);
        match self.kind {
            Kind::Chromium => command.args(chromium_args(launcher, &profile)),
            Kind::Firefox => {
                set_up_firefox(launcher, &profile)?;
                command.arg("-profile").arg(&profile)
            }
        };
        Ok(command)
    }

    /// An open browser keeps its proxy, so each port gets another profile.
    fn profile(&self, launcher: &Launcher) -> PathBuf {
        let name = format!("{}-{}", self.id, launcher.proxy.port());
        match snap(&self.program).zip(env::home_dir()) {
            Some((snap, home)) => home
                .join("snap")
                .join(snap)
                .join("common/peekwire")
                .join(name),
            None => launcher.dir.join("browsers").join(name),
        }
    }
}

fn chromium_args(launcher: &Launcher, profile: &Path) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", profile.display()),
        format!("--proxy-server=http://{}", launcher.proxy),
        // Otherwise it leaves out this computer.
        "--proxy-bypass-list=<-loopback>".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        // Requests that no page made.
        "--disable-background-networking".to_owned(),
        "--disable-component-update".to_owned(),
    ];
    if !launcher.is_trusted {
        // Only for this certificate, and only in this window. The browser says so.
        let key = BASE64_STANDARD.encode(launcher.cert_key);
        args.push(format!("--ignore-certificate-errors-spki-list={key}"));
    }
    args
}

fn set_up_firefox(launcher: &Launcher, profile: &Path) -> Result<(), PlatformError> {
    fs::write(profile.join("user.js"), firefox_settings(launcher))?;
    trust_in_firefox(launcher, profile)
}

fn firefox_settings(launcher: &Launcher) -> String {
    let (host, port) = (launcher.proxy.ip(), launcher.proxy.port());
    let settings = [
        ("network.proxy.type", "1".to_owned()),
        ("network.proxy.http", format!("\"{host}\"")),
        ("network.proxy.http_port", port.to_string()),
        ("network.proxy.ssl", format!("\"{host}\"")),
        ("network.proxy.ssl_port", port.to_string()),
        ("network.proxy.no_proxies_on", "\"\"".to_owned()),
        ("network.proxy.allow_hijacking_localhost", "true".to_owned()),
        // Accept what the system trusts.
        ("security.enterprise_roots.enabled", "true".to_owned()),
        // First steps, and requests that no page made.
        ("browser.aboutwelcome.enabled", "false".to_owned()),
        ("browser.shell.checkDefaultBrowser", "false".to_owned()),
        (
            "datareporting.policy.dataSubmissionEnabled",
            "false".to_owned(),
        ),
        ("network.captive-portal-service.enabled", "false".to_owned()),
        ("network.connectivity-service.enabled", "false".to_owned()),
    ];
    settings
        .iter()
        .map(|(name, value)| format!("user_pref(\"{name}\", {value});\n"))
        .collect()
}

#[cfg(target_os = "linux")]
fn trust_in_firefox(launcher: &Launcher, profile: &Path) -> Result<(), PlatformError> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(launcher.cert_pem.as_bytes())?;
    let database = format!("sql:{}", profile.display());
    let source = file.path().to_string_lossy();
    let name = "PeekWire Local CA";
    let add = [
        "-A", "-d", &database, "-t", "C,,", "-n", name, "-i", &source,
    ];
    crate::run("certutil", &add).map(drop).map_err(|_| {
        refused(
            "Firefox",
            "it needs certutil to accept the certificate. Install the package libnss3-tools or nss-tools",
        )
    })
}

#[cfg(not(target_os = "linux"))]
fn trust_in_firefox(launcher: &Launcher, _: &Path) -> Result<(), PlatformError> {
    if launcher.is_trusted {
        return Ok(());
    }
    Err(refused("Firefox", "trust the certificate first"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launcher(is_trusted: bool) -> Launcher<'static> {
        Launcher {
            proxy: "127.0.0.1:9090".parse().unwrap(),
            cert_pem: "",
            cert_key: [0; 32],
            is_trusted,
            dir: PathBuf::from("data"),
        }
    }

    #[test]
    fn only_an_unknown_certificate_needs_an_exception() {
        let exception =
            "--ignore-certificate-errors-spki-list=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        for trusted in [true, false] {
            let args = chromium_args(&launcher(trusted), Path::new("p"));
            assert!(args.contains(&"--proxy-server=http://127.0.0.1:9090".to_owned()));
            assert_eq!(args.iter().any(|arg| arg == exception), !trusted);
        }
        let settings = firefox_settings(&launcher(true));
        assert!(settings.contains("user_pref(\"network.proxy.ssl_port\", 9090);\n"));
    }

    #[test]
    fn snaps_are_recognised() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("firefox");
        fs::write(&file, "#!/bin/sh\nexec /snap/bin/firefox \"$@\"\n").unwrap();
        assert_eq!(snap(&file).as_deref(), Some("firefox"));
        fs::write(&file, "#!/bin/sh\nexec /usr/lib/firefox \"$@\"\n").unwrap();
        assert_eq!(snap(&file), None);
        assert_eq!(
            snap(Path::new("/snap/bin/chromium")).as_deref(),
            Some("chromium")
        );
    }
}
