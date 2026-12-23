//! Android emulators. Apps on a phone do not accept a certificate that the user
//! installed, but an emulator lets us add ours to those of the system.

use std::{
    collections::HashMap,
    env,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use serde::Serialize;

use super::{Launcher, leave_app_image, refused};
use crate::PlatformError;

/// Android finds a certificate by a hash of its subject, which is the same for
/// everyone's PeekWire.
const CERT_FILE: &str = "d633cd87.0";
const SCRIPT: &str = include_str!("android-trust.sh");
const LIBS_SCRIPT: &str = include_str!("android-libs.sh");
const NETWORK_SCRIPT: &str = include_str!("android-network.sh");
/// Built from `crates/android-relay` by `scripts/android-relay.mjs`.
const RELAY: &[u8] = include_bytes!("android-relay-x86_64");
const RELAY_PORT: u16 = 48899;
/// The first user id that belongs to an app. The system has the others.
const FIRST_APP: u32 = 10_000;
/// The names that people know, which the usual home screen of Android keeps.
const LABELS: &str = "sqlite3 /data/data/com.google.android.apps.nexuslauncher/databases/app_icons.db \
    \"select componentName, label from icons where componentName like '%.'\" 2>/dev/null";
/// How an emulator reaches this computer.
const HOST: &str = "10.0.2.2";
const TEMP: &str = "/data/local/tmp";

const QUICK: Duration = Duration::from_secs(20);
/// The first start of a new device takes minutes.
const BOOT: Duration = Duration::from_secs(300);
const INSTALL: Duration = Duration::from_secs(300);
const PAUSE: Duration = Duration::from_millis(500);

/// The Android SDK on this computer.
pub struct Android {
    sdk: PathBuf,
}

/// A device that was made for the emulator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AndroidDevice {
    pub name: String,
    /// Set while it runs.
    pub serial: Option<String>,
}

impl Android {
    /// Look in `chosen`, or else in the usual places.
    pub fn find(chosen: Option<&Path>) -> Option<Self> {
        let named = |name| env::var_os(name).map(PathBuf::from);
        let home = env::home_dir().unwrap_or_default();
        let usual = if cfg!(windows) {
            named("LOCALAPPDATA").map(|dir| dir.join(r"Android\Sdk"))
        } else if cfg!(target_os = "macos") {
            Some(home.join("Library/Android/sdk"))
        } else {
            Some(home.join("Android/Sdk"))
        };
        let places = [
            chosen.map(Path::to_owned),
            named("ANDROID_HOME"),
            named("ANDROID_SDK_ROOT"),
            usual,
        ];
        places.into_iter().flatten().find_map(|sdk| {
            let android = Self { sdk };
            (android.adb().is_file() && android.emulator().is_file()).then_some(android)
        })
    }

    pub fn sdk(&self) -> &Path {
        &self.sdk
    }

    fn adb(&self) -> PathBuf {
        let name = format!("adb{}", env::consts::EXE_SUFFIX);
        self.sdk.join("platform-tools").join(name)
    }

    fn emulator(&self) -> PathBuf {
        let name = format!("emulator{}", env::consts::EXE_SUFFIX);
        self.sdk.join("emulator").join(name)
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env("ANDROID_HOME", &self.sdk)
            .env("ANDROID_SDK_ROOT", &self.sdk)
            .stdin(Stdio::null());
        leave_app_image(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        command
    }

    /// Every device, running or not.
    pub fn devices(&self) -> Result<Vec<AndroidDevice>, PlatformError> {
        let mut list = self.command(&self.emulator());
        let names = finish("emulator", list.arg("-list-avds"), QUICK)?;
        let running = self.running()?;
        // It prints notes, too.
        let names = names.lines().map(str::trim).filter(|line| {
            let is_name = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
            !line.is_empty() && line.chars().all(is_name)
        });
        Ok(names
            .map(|name| {
                let found = running.iter().find(|(_, running)| running == name);
                AndroidDevice {
                    name: name.to_owned(),
                    serial: found.map(|(serial, _)| serial.clone()),
                }
            })
            .collect())
    }

    /// The serial and the name of each running emulator.
    fn running(&self) -> Result<Vec<(String, String)>, PlatformError> {
        // It leaves a server behind, which would keep our pipes open.
        let mut server = self.command(&self.adb());
        server.arg("start-server");
        server.stdout(Stdio::null()).stderr(Stdio::null());
        wait(&mut server.spawn()?, QUICK);

        let mut list = self.command(&self.adb());
        let list = finish("adb", list.arg("devices"), QUICK)?;
        let serials = list.lines().filter_map(|line| line.split('\t').next());
        let emulators = serials.filter(|serial| serial.starts_with("emulator-"));
        Ok(emulators
            .filter_map(|serial| {
                let name = self.on(serial, &["emu", "avd", "name"], QUICK).ok()?;
                Some((serial.to_owned(), name.lines().next()?.trim().to_owned()))
            })
            .collect())
    }

    fn on(&self, serial: &str, args: &[&str], limit: Duration) -> Result<String, PlatformError> {
        let mut command = self.command(&self.adb());
        finish("adb", command.args(["-s", serial]).args(args), limit)
    }

    fn shell(&self, serial: &str, line: &str) -> Result<String, PlatformError> {
        self.on(serial, &["shell", line], QUICK)
    }

    /// Start this device if it is not running, and let all its apps go through
    /// PeekWire. Returns its serial. May take minutes.
    pub fn open(&self, name: &str, launcher: &Launcher) -> Result<String, PlatformError> {
        let running = self.running()?.into_iter().find(|(_, one)| one == name);
        let serial = match running {
            Some((serial, _)) => serial,
            None => self.boot(name, &launcher.dir.join("android.log"))?,
        };
        self.wait_for_android(&serial)?;
        self.become_root(&serial)?;
        self.trust(&serial, launcher)?;
        self.redirect(name, &serial, launcher)?;
        Ok(serial)
    }

    /// Send the connections of all apps through PeekWire.
    fn redirect(&self, name: &str, serial: &str, launcher: &Launcher) -> Result<(), PlatformError> {
        let proxy = format!("{HOST}:{}", launcher.proxy.port());
        let processor = self.shell(serial, "getprop ro.product.cpu.abi")?;
        if processor.trim() != "x86_64" {
            // We have no relay for it. Most apps keep to this setting. So does
            // the device, even if it is closed before PeekWire.
            let notes = notes(&launcher.dir);
            fs::create_dir_all(&notes)?;
            fs::write(notes.join(name), &proxy)?;
            let line = format!("settings put global http_proxy {proxy}");
            return self.shell(serial, &line).map(drop);
        }
        let relay = self.push(serial, launcher, "peekwire-relay", RELAY)?;
        let script = NETWORK_SCRIPT.replace('\r', "");
        let script = self.push(serial, launcher, "peekwire-network.sh", script.as_bytes())?;
        let line = format!("sh {script} on {relay} {RELAY_PORT} {proxy} {serial}");
        match self.shell(serial, &line)?.trim() {
            // An older PeekWire may have left it on.
            "connected" => self
                .shell(serial, "settings put global http_proxy :0")
                .map(drop),
            other => Err(refused("Android", other)),
        }
    }

    /// Put a file of ours on the device. Returns where it is.
    fn push(
        &self,
        serial: &str,
        launcher: &Launcher,
        name: &str,
        content: &[u8],
    ) -> Result<String, PlatformError> {
        let dir = launcher.dir.join("android");
        fs::create_dir_all(&dir)?;
        let file = dir.join(name);
        fs::write(&file, content)?;
        let to = format!("{TEMP}/{name}");
        self.on(serial, &["push", &file.to_string_lossy(), &to], QUICK)?;
        Ok(to)
    }

    /// The apps of a device by their user ids.
    pub fn apps(&self, serial: &str) -> Result<HashMap<u32, String>, PlatformError> {
        let packages = self.shell(serial, "pm list packages -U")?;
        // Without the names, there are still those of the packages.
        let labels = self.shell(serial, LABELS).unwrap_or_default();
        Ok(name_apps(&packages, &labels))
    }

    /// Let the device reach the internet without PeekWire again.
    pub fn disconnect(&self, serial: &str) -> Result<(), PlatformError> {
        let line = format!(
            "settings put global http_proxy :0; [ ! -f {TEMP}/peekwire-network.sh ] || sh {TEMP}/peekwire-network.sh off"
        );
        self.on(serial, &["shell", &line], Duration::from_secs(5))
            .map(drop)
    }

    /// Take our proxy out of devices that still have it from an earlier time, as
    /// after a crash. This finds those that run now and are not connected, by
    /// their serials. `dir` is that of the [`Launcher`].
    pub fn clear_leftovers(
        &self,
        dir: &Path,
        is_connected: impl Fn(&str) -> bool,
    ) -> Result<(), PlatformError> {
        let notes = notes(dir);
        // Without any, there is no need to start the tools of Android.
        if !fs::read_dir(&notes).is_ok_and(|mut notes| notes.next().is_some()) {
            return Ok(());
        }
        for (serial, name) in self.running()? {
            let note = notes.join(name);
            let Ok(proxy) = fs::read_to_string(&note) else {
                continue;
            };
            let has_started = "getprop sys.boot_completed";
            if is_connected(&serial) || self.shell(&serial, has_started)?.trim() != "1" {
                continue;
            }
            // It may have another one by now.
            let now = self.shell(&serial, "settings get global http_proxy")?;
            if now.trim() == proxy {
                self.shell(&serial, "settings put global http_proxy :0")?;
            }
            fs::remove_file(note)?;
        }
        Ok(())
    }

    /// Install an app. Several files are the parts of one app, and so are those
    /// inside an archive (`.apks`, `.xapk`, `.apkm`).
    pub fn install(&self, serial: &str, files: &[PathBuf]) -> Result<(), PlatformError> {
        let dir = tempfile::tempdir()?;
        let files = &unpack(files, dir.path())?;
        let mut command = self.command(&self.adb());
        let how = if files.len() > 1 {
            "install-multiple"
        } else {
            "install"
        };
        command.args(["-s", serial, how, "-r"]).args(files);
        finish("adb", &mut command, INSTALL)?;

        let script = dir.path().join("peekwire-libs.sh");
        let to = format!("{TEMP}/peekwire-libs.sh");
        fs::write(&script, LIBS_SCRIPT.replace('\r', ""))?;
        self.on(serial, &["push", &script.to_string_lossy(), &to], QUICK)?;
        self.on(serial, &["shell", &format!("sh {to}")], INSTALL)
            .map(drop)
    }

    fn boot(&self, name: &str, log: &Path) -> Result<String, PlatformError> {
        let output = File::create(log)?;
        let mut command = self.command(&self.emulator());
        command.args(["-avd", name, "-no-metrics"]);
        command.stdout(output.try_clone()?).stderr(output);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn()?;
        let deadline = Instant::now() + BOOT;
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait()? {
                let said = fs::read_to_string(log).unwrap_or_default();
                let is_reason = |line: &&str| {
                    ["ERROR", "FATAL", "PANIC"]
                        .iter()
                        .any(|word| line.contains(word))
                };
                let reason = said.lines().rfind(is_reason).map(str::to_owned);
                let reason = reason.unwrap_or_else(|| status.to_string());
                return Err(refused("the Android emulator", reason));
            }
            if let Some((serial, _)) = self.running()?.into_iter().find(|(_, one)| one == name) {
                // Somebody has to take note of its end.
                thread::spawn(move || child.wait());
                return Ok(serial);
            }
            thread::sleep(PAUSE);
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(refused("the Android emulator", "it did not start in time"))
    }

    fn wait_for_android(&self, serial: &str) -> Result<(), PlatformError> {
        self.wait_until(serial, "getprop sys.boot_completed", "1", BOOT)
            .map_err(|_| refused("Android", "it did not start in time"))
    }

    fn wait_until(
        &self,
        serial: &str,
        line: &str,
        wanted: &str,
        limit: Duration,
    ) -> Result<(), PlatformError> {
        let deadline = Instant::now() + limit;
        loop {
            let answer = self.shell(serial, line);
            if answer.as_ref().is_ok_and(|answer| answer.trim() == wanted) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(answer
                    .err()
                    .unwrap_or_else(|| refused("Android", "no answer in time")));
            }
            thread::sleep(PAUSE);
        }
    }

    fn become_root(&self, serial: &str) -> Result<(), PlatformError> {
        // How it ends says nothing: the connection breaks when it works.
        let answer = match self.on(serial, &["root"], QUICK) {
            Ok(answer) => answer,
            Err(error) => error.to_string(),
        };
        if answer.contains("cannot run as root") {
            return Err(refused(
                "Android",
                "this device keeps its certificates to itself. Make one from an image named “Google APIs”, not “Google Play”",
            ));
        }
        self.wait_until(serial, "id -u", "0", QUICK)
    }

    fn trust(&self, serial: &str, launcher: &Launcher) -> Result<(), PlatformError> {
        // A shell of Android does not like the line ends of Windows.
        let [cert, script] = [launcher.cert_pem, SCRIPT].map(|text| text.replace('\r', ""));
        let cert = self.push(serial, launcher, "peekwire.pem", cert.as_bytes())?;
        let script = self.push(serial, launcher, "peekwire-trust.sh", script.as_bytes())?;
        let key = BASE64_STANDARD.encode(launcher.cert_key);
        let line = format!("sh {script} {cert} {CERT_FILE} '{key}'");
        match self.shell(serial, &line)?.trim() {
            "trusted" => Ok(()),
            other => Err(refused("Android", other)),
        }
    }
}

/// Has a file for each device that got our proxy as a setting, with the proxy
/// in it.
fn notes(dir: &Path) -> PathBuf {
    dir.join("android").join("proxied")
}

/// `packages` has lines like `package:com.a.b uid:10143`, and `labels` like
/// `com.a.b/com.a.b.|Name`.
fn name_apps(packages: &str, labels: &str) -> HashMap<u32, String> {
    let labels: HashMap<&str, &str> = labels
        .lines()
        .filter_map(|line| {
            let (component, label) = line.trim().split_once('|')?;
            Some((component.split_once('/')?.0, label))
        })
        .filter(|(_, label)| !label.is_empty())
        .collect();
    let mut apps: HashMap<u32, (bool, &str)> = HashMap::new();
    for line in packages.lines() {
        let line = line.trim().strip_prefix("package:");
        let Some((package, uid)) = line.and_then(|line| line.split_once(" uid:")) else {
            continue;
        };
        // One for each user of the device, but there is only one.
        let Some(uid) = uid.split(',').next().and_then(|uid| uid.parse().ok()) else {
            continue;
        };
        if uid < FIRST_APP {
            continue;
        }
        let label = labels.get(package);
        let found = (label.is_some(), label.copied().unwrap_or(package));
        // Packages may share an id. The one that people see stands for all.
        let known = apps.entry(uid).or_insert(found);
        if !known.0 && found.0 {
            *known = found;
        }
    }
    apps.into_iter()
        .map(|(uid, (_, name))| (uid, name.to_owned()))
        .collect()
}

/// The `.apk` files among these and inside the archives among these.
fn unpack(files: &[PathBuf], dir: &Path) -> Result<Vec<PathBuf>, PlatformError> {
    let is = |name: &str, kind: &str| name.to_ascii_lowercase().ends_with(kind);
    let mut found = Vec::new();
    for file in files {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        if is(&name, ".apk") {
            found.push(file.clone());
            continue;
        }
        let failed = |error: zip::result::ZipError| refused(&name, error);
        let mut archive = zip::ZipArchive::new(File::open(file)?).map_err(failed)?;
        let before = found.len();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(failed)?;
            let path = entry.name().map_err(failed)?.into_owned();
            if is(&path, ".obb") {
                return Err(refused(
                    &name,
                    "it has more data in .obb files, which PeekWire cannot install yet",
                ));
            }
            // The parts lie at the top. Their names are not to be trusted.
            if is(&path, ".apk") && !path.contains(['/', '\\']) {
                let to = dir.join(format!("{}.apk", found.len()));
                io::copy(&mut entry, &mut File::create(&to)?)?;
                found.push(to);
            }
        }
        if found.len() == before {
            return Err(refused(&name, "there are no .apk files in it"));
        }
    }
    Ok(found)
}

/// Whether it ended in time. Otherwise it is ended.
fn wait(child: &mut Child, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Run a command that prints little, and return that.
fn finish(name: &str, command: &mut Command, limit: Duration) -> Result<String, PlatformError> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| refused(name, error))?;
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.map(|mut pipe| pipe.read_to_end(&mut bytes));
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let output = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let errors = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    if !wait(&mut child, limit) {
        return Err(refused(name, "no answer in time"));
    }
    let status = child.wait()?;
    let output = output.join().unwrap_or_default();
    if status.success() {
        return Ok(output);
    }
    let errors = errors.join().unwrap_or_default();
    Err(refused(
        name,
        match (errors.trim(), output.trim()) {
            ("", "") => status.to_string(),
            ("", text) | (text, _) => text.to_owned(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_sdk_needs_both_programs() {
        let dir = tempfile::tempdir().unwrap();
        let here =
            |android: Option<Android>| android.is_some_and(|android| android.sdk() == dir.path());
        assert!(!here(Android::find(Some(dir.path()))));
        let android = Android {
            sdk: dir.path().to_owned(),
        };
        for program in [android.adb(), android.emulator()] {
            fs::create_dir_all(program.parent().unwrap()).unwrap();
            fs::write(program, "").unwrap();
        }
        assert!(here(Android::find(Some(dir.path()))));
    }

    /// With a script in place of `adb`.
    #[cfg(unix)]
    #[test]
    fn a_device_does_not_keep_our_proxy() {
        use std::os::unix::fs::PermissionsExt;
        let sdk = tempfile::tempdir().unwrap();
        let android = Android {
            sdk: sdk.path().to_owned(),
        };
        let setting = sdk.path().join("setting");
        let script = r#"#!/bin/sh
case "$*" in
  devices) printf 'List of devices attached\nemulator-5554\tdevice\n' ;;
  *'avd name') printf 'Pixel\r\nOK\r\n' ;;
  *boot_completed) echo 1 ;;
  *'get global http_proxy') cat "$ANDROID_HOME/setting" ;;
  *'put global http_proxy :0') echo :0 > "$ANDROID_HOME/setting" ;;
esac
"#;
        fs::create_dir_all(android.adb().parent().unwrap()).unwrap();
        fs::write(android.adb(), script).unwrap();
        fs::set_permissions(android.adb(), fs::Permissions::from_mode(0o700)).unwrap();

        let ours = "10.0.2.2:9090";
        let note = notes(sdk.path()).join("Pixel");
        fs::create_dir_all(notes(sdk.path())).unwrap();
        let clear = |now: &str, is_connected: bool| {
            fs::write(&note, ours).unwrap();
            fs::write(&setting, now).unwrap();
            let is_connected = |serial: &str| serial == "emulator-5554" && is_connected;
            android.clear_leftovers(sdk.path(), is_connected).unwrap();
            let left = fs::read_to_string(&setting).unwrap();
            (left.trim().to_owned(), note.exists())
        };
        assert_eq!(clear(ours, true), (ours.to_owned(), true));
        assert_eq!(clear(ours, false), (":0".to_owned(), false));
        // Somebody chose another one since.
        assert_eq!(clear("proxy:1", false), ("proxy:1".to_owned(), false));
    }

    #[test]
    fn without_leftovers_no_tools_are_needed() {
        let dir = tempfile::tempdir().unwrap();
        let android = Android {
            sdk: dir.path().join("missing"),
        };
        android.clear_leftovers(dir.path(), |_| false).unwrap();
        let note = notes(dir.path()).join("Pixel");
        fs::create_dir_all(notes(dir.path())).unwrap();
        fs::write(&note, "10.0.2.2:9090").unwrap();
        assert!(android.clear_leftovers(dir.path(), |_| false).is_err());
        assert!(note.exists(), "it is tried again the next time");
    }

    #[test]
    fn apps_get_the_names_that_people_know() {
        let packages = "package:com.a uid:10001\r
package:com.b.helper uid:10002\r
package:com.b uid:10002\r
package:android uid:1000\r
";
        let apps = name_apps(packages, "com.b/com.b.|Bee | Co\r\ncom.a/com.a.|\r\n");
        let name = |uid| apps.get(&uid).map(String::as_str);
        assert_eq!(name(10001), Some("com.a"));
        assert_eq!(name(10002), Some("Bee | Co"));
        assert_eq!(apps.len(), 2);
    }

    #[test]
    fn an_archive_gives_the_parts_of_the_app() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let archive = |name: &str, entries: &[&str]| {
            let path = dir.path().join(name);
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            for entry in entries {
                zip.start_file(*entry, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(entry.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
            path
        };
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let single = dir.path().join("Single.APK");
        let names = ["info.json", "base.apk", "../up.apk", "split_config.uk.apk"];
        let files = [single.clone(), archive("app.apks", &names)];
        let found = unpack(&files, &out).unwrap();
        assert_eq!(found[0], single);
        let texts = found[1..].iter().map(|file| {
            assert_eq!(file.parent(), Some(out.as_path()));
            fs::read_to_string(file).unwrap()
        });
        assert_eq!(
            texts.collect::<Vec<_>>(),
            ["base.apk", "split_config.uk.apk"]
        );

        let error = |file| unpack(&[file], &out).unwrap_err().to_string();
        assert!(error(archive("no.apks", &["info.json"])).contains("no .apk files"));
        let game = archive("game.xapk", &["a.apk", "Android/obb/a/main.obb"]);
        assert!(error(game).contains(".obb"));
    }

    #[test]
    fn a_silent_program_is_ended() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("ping");
            command.args(["-n", "30", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg("30");
            command
        };
        let start = Instant::now();
        let error = finish("it", &mut command, Duration::from_millis(200)).unwrap_err();
        assert!(error.to_string().contains("no answer"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
