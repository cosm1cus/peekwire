//! Changes the real settings of the computer, so these only run when asked for:
//!
//! ```sh
//! cargo test -p peekwire-platform --test system -- --ignored --test-threads 1
//! ```
//!
//! CI does that on machines made for one run.

use std::{
    ffi::OsStr,
    net::SocketAddr,
    path::Path,
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};

use peekwire_platform::{Guard, SystemProxy, Trust, load_or_create_ca, run_guard, trust};

const HELPER_DIR: &str = "PEEKWIRE_TEST_DIR";
const HELPER_ROLE: &str = "PEEKWIRE_TEST_ROLE";

fn addr() -> SocketAddr {
    "127.0.0.1:19090".parse().unwrap()
}

#[test]
#[ignore = "changes the system proxy"]
fn the_system_proxy_is_set_and_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let proxy = SystemProxy::new(dir.path());
    let other: SocketAddr = "127.0.0.1:19091".parse().unwrap();

    proxy.enable(addr()).unwrap();
    assert!(proxy.is_enabled(addr()));
    // Switching to another port must not save our own setting as the previous one.
    proxy.enable(other).unwrap();
    assert!(proxy.is_enabled(other) && !proxy.is_enabled(addr()));
    proxy.restore().unwrap();
    assert!(!proxy.is_enabled(addr()) && !proxy.is_enabled(other));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    proxy.restore().unwrap();
}

#[test]
#[ignore = "changes the system proxy"]
fn settings_changed_by_others_are_kept() {
    let (ours, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let other: SocketAddr = "127.0.0.1:19091".parse().unwrap();
    let proxy = SystemProxy::new(ours.path());
    let another = SystemProxy::new(theirs.path());
    proxy.enable(addr()).unwrap();
    another.enable(other).unwrap();
    proxy.restore().unwrap();
    assert!(proxy.is_enabled(other));

    proxy.enable(addr()).unwrap();
    proxy.restore().unwrap();
    assert!(proxy.is_enabled(other), "a proxy set by hand comes back");
    // The other one saved our address, which must not stay behind.
    another.restore().unwrap();
    clear_proxy();
    assert!(!proxy.is_enabled(addr()));
}

/// Leave the machine without a proxy for the tests that follow.
fn clear_proxy() {
    #[cfg(windows)]
    let commands = [vec![
        "reg",
        "add",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        "/v",
        "ProxyEnable",
        "/t",
        "REG_DWORD",
        "/d",
        "0",
        "/f",
    ]];
    #[cfg(target_os = "linux")]
    let commands = [vec![
        "gsettings",
        "set",
        "org.gnome.system.proxy",
        "mode",
        "none",
    ]];
    #[cfg(target_os = "macos")]
    let commands = [vec![
        "sh",
        "-c",
        "networksetup -listallnetworkservices | sed 1d | while read -r s; do \
         networksetup -setwebproxystate \"$s\" off; \
         networksetup -setsecurewebproxystate \"$s\" off; done",
    ]];
    for command in commands {
        let status = Command::new(command[0]).args(&command[1..]).status();
        assert!(status.unwrap().success());
    }
}

/// A stand-in for the application, killed while the proxy is on.
#[test]
#[ignore = "changes the system proxy"]
fn a_killed_application_leaves_no_proxy_behind() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = helper("app", dir.path()).spawn().unwrap();
    let proxy = SystemProxy::new(dir.path());
    wait(|| proxy.is_enabled(addr()));
    app.kill().unwrap();
    app.wait().unwrap();
    wait(|| !proxy.is_enabled(addr()));
    wait(|| dir.path().read_dir().unwrap().count() == 0);
}

/// As after a power cut: neither the application nor its guard is left.
#[test]
#[ignore = "changes the system proxy and what runs at the sign-in"]
fn the_next_login_puts_the_proxy_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().join("my $data 100%");
    let proxy = SystemProxy::new(&dir);
    let args = ["--ignored", "--exact", "login_process"].map(OsStr::new);
    let args = [&args[..], &[dir.as_os_str()]].concat();

    proxy.enable(addr()).unwrap();
    proxy.restore_at_login(&args).unwrap();
    assert!(login::entry().is_some());
    proxy.restore().unwrap();
    assert_eq!(login::entry(), None, "nothing is left to do");

    proxy.enable(addr()).unwrap();
    proxy.restore_at_login(&args).unwrap();
    login::run(&login::entry().unwrap());
    wait(|| !proxy.is_enabled(addr()));
    wait(|| login::entry().is_none());
    wait(|| dir.read_dir().unwrap().count() == 0);
}

/// Not a test of its own: what runs at the sign-in in the test above.
#[test]
#[ignore = "started by another test"]
fn login_process() {
    let dir = std::env::args_os().next_back().unwrap();
    if Path::new(&dir).is_absolute() {
        SystemProxy::new(dir.as_ref()).restore_from(addr()).unwrap();
    }
}

/// What the system does with the entry, as far as that works without signing in.
#[cfg(windows)]
mod login {
    use std::{os::windows::process::CommandExt, process::Command};

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\RunOnce";

    /// Its command.
    pub fn entry() -> Option<String> {
        let output = Command::new("reg").args(["query", KEY]).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let line = text
            .lines()
            .find(|line| line.contains("peekwire-restore"))?;
        Some(line.split_once("REG_SZ")?.1.trim().to_owned())
    }

    pub fn run(command: &str) {
        // Windows deletes it first, but the program copes if it is still there.
        let program = command.split('"').nth(1).unwrap();
        let args = command.split_once("\" ").unwrap().1;
        let status = Command::new(program).raw_arg(args).status();
        assert!(status.unwrap().success());
    }
}

#[cfg(unix)]
mod login {
    use std::{fs, path::PathBuf, process::Command};

    /// Its file.
    pub fn entry() -> Option<PathBuf> {
        let folder = if cfg!(target_os = "macos") {
            "Library/LaunchAgents"
        } else {
            ".config/autostart"
        };
        let folder = std::env::home_dir().unwrap().join(folder);
        let mut files = fs::read_dir(folder).ok()?.map(|file| file.unwrap().path());
        files.find(|file| file.to_string_lossy().contains("peekwire-restore"))
    }

    pub fn run(file: &std::path::Path) {
        let command = if cfg!(target_os = "macos") {
            ["launchctl", "load"]
        } else {
            ["gio", "launch"]
        };
        let status = Command::new(command[0]).arg(command[1]).arg(file).status();
        assert!(status.unwrap().success());
    }
}

fn helper(role: &str, dir: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "helper_process", "--ignored", "--nocapture"])
        .env(HELPER_ROLE, role)
        .env(HELPER_DIR, dir);
    command
}

/// Not a test of its own: the other processes of the test above.
#[test]
#[ignore = "started by another test"]
fn helper_process() {
    let Some(dir) = std::env::var_os(HELPER_DIR) else {
        return;
    };
    let dir = Path::new(&dir);
    if std::env::var(HELPER_ROLE).as_deref() == Ok("guard") {
        run_guard(dir).unwrap();
        return;
    }
    let _guard = Guard::spawn(helper("guard", dir)).unwrap();
    SystemProxy::new(dir).enable(addr()).unwrap();
    sleep(Duration::from_secs(60));
}

fn wait(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "took too long");
        sleep(Duration::from_millis(100));
    }
}

/// CI adds the certificate as an administrator first, because the usual way
/// waits for a person to confirm.
#[test]
#[ignore = "needs a certificate trusted beforehand"]
fn a_trusted_certificate_is_recognised() {
    let dir = std::env::var("PEEKWIRE_TRUSTED_CA").expect("a folder with a trusted root");
    let ca = load_or_create_ca(Path::new(&dir)).unwrap();
    assert_ne!(trust(ca.cert_pem()).unwrap(), Trust::Untrusted);
    let stranger = tempfile::tempdir().unwrap();
    let stranger = load_or_create_ca(stranger.path()).unwrap();
    assert_eq!(trust(stranger.cert_pem()).unwrap(), Trust::Untrusted);
}

/// CI replaces the password dialog with a program that just agrees.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "changes trusted certificates"]
fn trust_is_installed_and_removed() {
    use peekwire_platform::{install_trust, remove_trust};
    let dir = tempfile::tempdir().unwrap();
    let ca = load_or_create_ca(dir.path()).unwrap();
    let pem = ca.cert_pem();
    install_trust(pem).unwrap();
    assert_eq!(trust(pem).unwrap(), Trust::Trusted);
    // Installing again, as after losing the browser database, must work too.
    install_trust(pem).unwrap();
    assert_eq!(trust(pem).unwrap(), Trust::Trusted);
    remove_trust(pem).unwrap();
    assert_eq!(trust(pem).unwrap(), Trust::Untrusted);
}
