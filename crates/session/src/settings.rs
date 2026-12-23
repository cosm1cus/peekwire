use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use peekwire_engine::{Reverse, UpstreamKind};
use serde::{Deserialize, Serialize};

const FILE: &str = "settings.json";
/// Of the file. Grows when an older version could no longer read it.
const FORMAT_VERSION: u32 = 1;
const DEFAULT_PORT: u16 = 9090;
const DEFAULT_AI_PORT: u16 = 9091;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub format_version: u32,
    pub port: u16,
    /// Hosts whose TLS is not intercepted.
    pub bypass: Vec<String>,
    /// Hosts that an application does not accept our certificate for.
    pub rejected: Vec<RejectedHost>,
    pub ai: AiSettings,
    /// Whether other devices can reach the proxy. They still have to be allowed.
    pub network: bool,
    pub upstream: UpstreamSettings,
    pub reverse: Vec<ReverseSettings>,
    /// For servers that ask for one.
    pub certificates: Vec<CertificateSettings>,
    /// `.proto` files and folders of them.
    pub schemas: Vec<PathBuf>,
    /// Where the Android SDK is, if not in one of the usual places.
    pub android_sdk: Option<PathBuf>,
    /// Whether the system proxy is also put back at the next sign-in, if
    /// PeekWire could not do it before.
    pub restore_at_login: bool,
    /// Programs to capture, by the names of their files.
    pub captured: Vec<String>,
}

/// Another proxy to go through. Its password is kept in a file of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpstreamSettings {
    pub enabled: bool,
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// Empty if it wants no login.
    pub user: String,
    /// Hosts that are reached without it.
    pub direct: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProxyKind {
    #[default]
    Http,
    Socks5,
}

impl From<ProxyKind> for UpstreamKind {
    fn from(kind: ProxyKind) -> Self {
        match kind {
            ProxyKind::Http => Self::Http,
            ProxyKind::Socks5 => Self::Socks5,
        }
    }
}

/// A port that stands in for a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReverseSettings {
    pub port: u16,
    pub target: String,
}

impl From<&ReverseSettings> for Reverse {
    fn from(settings: &ReverseSettings) -> Self {
        Self {
            port: settings.port,
            target: settings.target.clone(),
        }
    }
}

impl From<&Reverse> for ReverseSettings {
    fn from(reverse: &Reverse) -> Self {
        Self {
            port: reverse.port,
            target: reverse.target.trim().to_owned(),
        }
    }
}

/// A client certificate. It is kept in a file named after the id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificateSettings {
    pub id: u64,
    /// The file it came from.
    pub name: String,
    /// The hosts that get it, such as `*.example.com`.
    pub hosts: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedHost {
    pub host: String,
    pub app: Option<String>,
}

/// The MCP server. Its token is kept in a file of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    pub port: u16,
    /// The hosts that AI clients may see. None until the user chooses some.
    pub hosts: Vec<String>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_AI_PORT,
            hosts: Vec::new(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            port: DEFAULT_PORT,
            bypass: Vec::new(),
            rejected: Vec::new(),
            ai: AiSettings::default(),
            network: false,
            upstream: UpstreamSettings::default(),
            reverse: Vec::new(),
            certificates: Vec::new(),
            schemas: Vec::new(),
            android_sdk: None,
            restore_at_login: false,
            captured: Vec::new(),
        }
    }
}

/// Why the defaults are used although there is a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsProblem {
    pub reason: String,
    /// The file may be fine and must stay as it is.
    pub is_locked: bool,
}

impl Settings {
    /// A damaged file is set aside rather than overwritten or fatal.
    pub fn load(dir: &Path) -> (Self, Option<SettingsProblem>) {
        let path = dir.join(FILE);
        match Self::read(dir) {
            Ok(settings) => (settings, None),
            Err(error) => {
                let is_damaged = error.kind() == io::ErrorKind::InvalidData;
                if is_damaged {
                    let _ = fs::rename(&path, path.with_extension("json.damaged"));
                }
                let problem = SettingsProblem {
                    reason: format!("the settings cannot be read: {error}"),
                    // The next change must not wipe out what is there.
                    is_locked: !is_damaged,
                };
                (Self::default(), Some(problem))
            }
        }
    }

    /// Without a file, these are the defaults. A damaged one is left alone.
    pub fn read(dir: &Path) -> io::Result<Self> {
        match fs::read(dir.join(FILE)) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn parse(text: &[u8]) -> io::Result<Self> {
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Head {
            format_version: u32,
        }
        let damaged = |error| io::Error::new(io::ErrorKind::InvalidData, error);
        // Before the rest, which a newer version may write in another way.
        let head: Head = serde_json::from_slice(text).map_err(damaged)?;
        if head.format_version > FORMAT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "they were made by a newer PeekWire. Update PeekWire to use them",
            ));
        }
        serde_json::from_slice(text).map_err(damaged)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let new = dir.join("settings.new");
        let mut file = fs::File::create(&new)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        // Or a power cut could leave an empty file under the new name.
        file.sync_all()?;
        drop(file);
        fs::rename(new, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart_and_damage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), (Settings::default(), None));
        let settings = Settings {
            port: 8888,
            bypass: vec!["*.bank.example".into()],
            network: true,
            upstream: UpstreamSettings {
                kind: ProxyKind::Socks5,
                host: "proxy.example".into(),
                ..UpstreamSettings::default()
            },
            reverse: vec![ReverseSettings {
                port: 8000,
                target: "https://api.example".into(),
            }],
            certificates: vec![CertificateSettings {
                id: 1,
                name: "me.p12".into(),
                hosts: "*".into(),
            }],
            schemas: vec!["protos".into()],
            android_sdk: Some("sdk".into()),
            captured: vec!["Discord.exe".into()],
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), (settings, None));
        // As written by an earlier version.
        fs::write(dir.path().join(FILE), r#"{"port":8888}"#).unwrap();
        assert_eq!(Settings::load(dir.path()).0.port, 8888);
        fs::write(dir.path().join(FILE), "{").unwrap();
        let (settings, problem) = Settings::load(dir.path());
        assert_eq!(settings, Settings::default());
        assert!(!problem.unwrap().is_locked);
        assert!(dir.path().join("settings.json.damaged").exists());
    }
}
