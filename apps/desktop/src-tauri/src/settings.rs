use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

const FILE: &str = "settings.json";
const DEFAULT_PORT: u16 = 9090;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub format_version: u32,
    pub port: u16,
    /// Hosts whose TLS is not intercepted.
    pub bypass: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format_version: 1,
            port: DEFAULT_PORT,
            bypass: Vec::new(),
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
        fs::write(&new, serde_json::to_vec_pretty(self)?)?;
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
