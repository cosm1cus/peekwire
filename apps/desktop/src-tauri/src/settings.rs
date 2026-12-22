use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use serde::{Deserialize, Serialize};

const FILE: &str = "settings.json";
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
            format_version: 1,
            port: DEFAULT_PORT,
            bypass: Vec::new(),
            rejected: Vec::new(),
            ai: AiSettings::default(),
        }
    }
}

impl Settings {
    /// A damaged file is set aside rather than overwritten or fatal.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let Ok(text) = fs::read(&path) else {
            return Self::default();
        };
        serde_json::from_slice(&text).unwrap_or_else(|_| {
            let _ = fs::rename(&path, path.with_extension("json.damaged"));
            Self::default()
        })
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
        assert_eq!(Settings::load(dir.path()), Settings::default());
        let settings = Settings {
            port: 8888,
            bypass: vec!["*.bank.example".into()],
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        fs::write(dir.path().join(FILE), "{").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
        assert!(dir.path().join("settings.json.damaged").exists());
    }
}
