//! Command line tools trust the system's certificates. Chromium-based browsers
//! have a database of their own. Firefox has another one in every profile and
//! must import the certificate by hand.

use std::{env, fs, io::Write, path::Path};

use super::Trust;
use crate::{PlatformError, run};

/// The name in the browser database.
const NAME: &str = "PeekWire Local CA";

/// Where distributions look for added certificates, and what makes them do it.
const SYSTEMS: [(&str, &str); 3] = [
    ("/usr/local/share/ca-certificates", "update-ca-certificates"),
    ("/etc/pki/ca-trust/source/anchors", "update-ca-trust"),
    (
        "/etc/ca-certificates/trust-source/anchors",
        "update-ca-trust",
    ),
];

fn system() -> Result<(String, &'static str), PlatformError> {
    SYSTEMS
        .iter()
        .find(|(dir, _)| Path::new(dir).is_dir())
        .map(|(dir, update)| (format!("{dir}/peekwire.crt"), *update))
        .ok_or_else(|| PlatformError::Command {
            command: "trust".into(),
            message: "this distribution keeps its certificates in an unknown place".into(),
        })
}

pub(super) fn trust(pem: &str, _der: &[u8]) -> Result<Trust, PlatformError> {
    let (path, _) = system()?;
    if fs::read_to_string(path).is_ok_and(|installed| installed == pem) {
        let in_browsers =
            certutil(&["-L", "-n", NAME, "-a"]).is_ok_and(|shown| same_pem(&shown, pem));
        return Ok(if in_browsers {
            Trust::Trusted
        } else {
            Trust::NotInBrowsers
        });
    }
    Ok(Trust::Untrusted)
}

pub(super) fn install(pem: &str, _der: &[u8]) -> Result<(), PlatformError> {
    let (path, update) = system()?;
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(pem.as_bytes())?;
    let source = file.path().to_string_lossy();
    // The paths are passed as arguments, so nothing in them is run as a command.
    let script = r#"install -m 644 "$1" "$2" && "$3""#;
    as_root(&["sh", "-c", script, "sh", &source, &path, update])?;

    if let Some(home) = env::var_os("HOME") {
        fs::create_dir_all(Path::new(&home).join(".pki/nssdb"))?;
    }
    // Without the tool, the state shows that browsers are left out.
    let _ = certutil(&["-D", "-n", NAME]);
    let _ = certutil(&["-A", "-t", "C,,", "-n", NAME, "-i", &source]);
    Ok(())
}

pub(super) fn remove(_pem: &str, _der: &[u8]) -> Result<(), PlatformError> {
    let _ = certutil(&["-D", "-n", NAME]);
    let (path, update) = system()?;
    if Path::new(&path).exists() {
        as_root(&["sh", "-c", r#"rm "$1" && "$2""#, "sh", &path, update])?;
    }
    Ok(())
}

/// Shows the desktop's own password dialog.
fn as_root(command: &[&str]) -> Result<(), PlatformError> {
    run("pkexec", command).map(drop)
}

fn certutil(args: &[&str]) -> Result<String, PlatformError> {
    let home = env::var("HOME").unwrap_or_default();
    let database = format!("sql:{home}/.pki/nssdb");
    let mut all = vec!["-d", database.as_str()];
    all.extend(args);
    run("certutil", &all)
}

fn same_pem(a: &str, b: &str) -> bool {
    let compact = |text: &str| text.split_whitespace().collect::<String>();
    compact(a) == compact(b)
}
