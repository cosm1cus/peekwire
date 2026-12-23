//! The proxy settings of GNOME (which most other desktops and browsers read
//! too) and of KDE.

use std::{collections::BTreeMap, env, net::SocketAddr};

use serde::{Deserialize, Serialize};

use crate::{PlatformError, run};

const GNOME: &str = "org.gnome.system.proxy";
const GNOME_KEYS: [(&str, &str); 6] = [
    ("", "mode"),
    ("", "ignore-hosts"),
    (".http", "host"),
    (".http", "port"),
    (".https", "host"),
    (".https", "port"),
];
const KDE_KEYS: [&str; 4] = ["ProxyType", "httpProxy", "httpsProxy", "NoProxyFor"];

/// Values as the tools print and accept them. Empty if not in use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Settings {
    gnome: BTreeMap<String, String>,
    kde: BTreeMap<String, String>,
}

pub(super) fn ours(previous: &Settings, addr: SocketAddr) -> Settings {
    let (ip, port) = (addr.ip().to_string(), addr.port().to_string());
    let gnome = |key: &str| match key {
        " mode" => "'manual'".to_owned(),
        " ignore-hosts" => "@as []".to_owned(),
        key if key.ends_with("host") => format!("'{ip}'"),
        _ => port.clone(),
    };
    let kde = |key: &str| match key {
        "ProxyType" => "1".to_owned(),
        "NoProxyFor" => String::new(),
        _ => format!("http://{ip} {port}"),
    };
    let fill = |keys: &BTreeMap<String, String>, value: &dyn Fn(&str) -> String| {
        keys.keys().map(|key| (key.clone(), value(key))).collect()
    };
    Settings {
        gnome: fill(&previous.gnome, &gnome),
        kde: fill(&previous.kde, &kde),
    }
}

pub(super) fn uses(settings: &Settings, addr: SocketAddr) -> bool {
    uses_gnome(settings, addr) || uses_kde(settings, addr)
}

fn uses_gnome(settings: &Settings, addr: SocketAddr) -> bool {
    let keys = [" mode", ".http host", ".http port"];
    same(&settings.gnome, &ours(settings, addr).gnome, &keys)
}

fn uses_kde(settings: &Settings, addr: SocketAddr) -> bool {
    let keys = ["ProxyType", "httpProxy"];
    same(&settings.kde, &ours(settings, addr).kde, &keys)
}

fn same(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>, keys: &[&str]) -> bool {
    !a.is_empty() && keys.iter().all(|key| a.get(*key) == b.get(*key))
}

/// These settings, but switched off where they lead to `addr`.
pub(super) fn without(settings: &Settings, addr: SocketAddr) -> Settings {
    let mut settings = settings.clone();
    if uses_gnome(&settings, addr) {
        settings.gnome.insert(" mode".into(), "'none'".into());
    }
    if uses_kde(&settings, addr) {
        settings.kde.insert("ProxyType".into(), "0".into());
    }
    settings
}

pub(super) fn read() -> Result<Settings, PlatformError> {
    let settings = Settings {
        gnome: read_gnome(),
        kde: read_kde(),
    };
    if settings.gnome.is_empty() && settings.kde.is_empty() {
        return Err(PlatformError::NoSystemProxy);
    }
    Ok(settings)
}

fn read_gnome() -> BTreeMap<String, String> {
    // Fails if the tool or the setting does not exist.
    let read = |(schema, key): (&str, &str)| {
        let value = run("gsettings", &["get", &format!("{GNOME}{schema}"), key]).ok()?;
        Some((format!("{schema} {key}"), value.trim().to_owned()))
    };
    GNOME_KEYS
        .into_iter()
        .map(read)
        .collect::<Option<_>>()
        .unwrap_or_default()
}

fn read_kde() -> BTreeMap<String, String> {
    let Some(version) = kde_version() else {
        return BTreeMap::new();
    };
    let read = |key: &str| {
        let value = kde_config(&format!("kreadconfig{version}"), &["--key", key]).ok()?;
        Some((key.to_owned(), value.trim().to_owned()))
    };
    KDE_KEYS
        .into_iter()
        .map(read)
        .collect::<Option<_>>()
        .unwrap_or_default()
}

pub(super) fn apply(settings: &Settings) -> Result<(), PlatformError> {
    for (name, value) in &settings.gnome {
        if let Some((schema, key)) = name.split_once(' ') {
            run(
                "gsettings",
                &["set", &format!("{GNOME}{schema}"), key, value],
            )?;
        }
    }
    if settings.kde.is_empty() {
        return Ok(());
    }
    let version = kde_version().ok_or(PlatformError::NoSystemProxy)?;
    for (key, value) in &settings.kde {
        let tool = format!("kwriteconfig{version}");
        if value.is_empty() {
            kde_config(&tool, &["--key", key, "--delete"])?;
        } else {
            kde_config(&tool, &["--key", key, value])?;
        }
    }
    // Running applications look again. If nobody listens, nothing is lost.
    let _ = run(
        "dbus-send",
        &[
            "--type=signal",
            "/KIO/Scheduler",
            "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
            "string:",
        ],
    );
    Ok(())
}

/// The major version of a running KDE desktop.
fn kde_version() -> Option<&'static str> {
    let desktop = env::var("XDG_CURRENT_DESKTOP").ok()?;
    if !desktop.split(':').any(|name| name == "KDE") {
        return None;
    }
    match env::var("KDE_SESSION_VERSION").as_deref() {
        Ok("5") => Some("5"),
        _ => Some("6"),
    }
}

fn kde_config(tool: &str, args: &[&str]) -> Result<String, PlatformError> {
    let mut all = vec!["--file", "kioslaverc", "--group", "Proxy Settings"];
    all.extend(args);
    run(tool, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_proxy_is_switched_off() {
        let addr: SocketAddr = "127.0.0.1:9090".parse().unwrap();
        let other = "127.0.0.1:8888".parse().unwrap();
        let gnome = GNOME_KEYS.map(|(schema, key)| (format!("{schema} {key}"), String::new()));
        let kde = KDE_KEYS.map(|key| (key.to_owned(), String::new()));
        let before = Settings {
            gnome: gnome.into(),
            kde: kde.into(),
        };
        let on = ours(&before, addr);
        assert!(uses(&on, addr) && !uses(&on, other));
        assert_eq!(without(&on, other), on);
        let off = without(&on, addr);
        assert!(!uses(&off, addr));
        assert_eq!(off.gnome[" mode"], "'none'");
        assert_eq!(off.kde["ProxyType"], "0");
        // One of the two may lead elsewhere.
        let mixed = Settings {
            kde: ours(&before, other).kde,
            ..on
        };
        assert_eq!(without(&mixed, addr).kde, mixed.kde);
    }
}
