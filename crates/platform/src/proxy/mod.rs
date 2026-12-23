use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
};

use serde::{Deserialize, Serialize};

use crate::{PlatformError, at_login::AtLogin};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod os;

const SAVED_FILE: &str = "system-proxy.json";

/// What must be undone, written before anything is changed.
#[derive(Serialize, Deserialize)]
struct Saved {
    addr: SocketAddr,
    previous: os::Settings,
}

/// Switches the system proxy to PeekWire and back.
///
/// The settings found before are kept in a file, so they can be put back even
/// if PeekWire was killed.
pub struct SystemProxy {
    saved: PathBuf,
    at_login: AtLogin,
}

impl SystemProxy {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            saved: data_dir.join(SAVED_FILE),
            at_login: AtLogin::new(data_dir),
        }
    }

    /// Have the system run this program with `args` when the user signs in the
    /// next time, unless the settings are put back before. It should call
    /// [`restore_from`](Self::restore_from).
    ///
    /// After a power cut nothing else would do that.
    pub fn restore_at_login(&self, args: &[&OsStr]) -> io::Result<()> {
        self.at_login.set(args)
    }

    pub fn forget_login(&self) -> io::Result<()> {
        self.at_login.clear()
    }

    pub fn enable(&self, addr: SocketAddr) -> Result<(), PlatformError> {
        self.restore_from(addr)?;
        // If it points to us already, nobody knows what was there before.
        let previous = os::without(&os::read()?, addr);
        let ours = os::ours(&previous, addr);
        if let Some(dir) = self.saved.parent() {
            fs::create_dir_all(dir)?;
        }
        // Renaming makes sure that the file is either whole or not there.
        let new = self.unfinished();
        let mut file = fs::File::create(&new)?;
        file.write_all(&serde_json::to_vec_pretty(&Saved { addr, previous })?)?;
        // Or a power cut could leave an empty file under the new name.
        file.sync_all()?;
        drop(file);
        fs::rename(&new, &self.saved)?;
        os::apply(&ours).inspect_err(|_| {
            let _ = self.restore();
        })
    }

    /// Put back the settings from before [`enable`](Self::enable), also after a
    /// crash. Settings changed by someone else in the meantime are left alone.
    ///
    /// Fails if the saved settings are damaged, and leaves them for
    /// [`restore_from`](Self::restore_from).
    pub fn restore(&self) -> Result<(), PlatformError> {
        self.put_back(None)
    }

    /// Like [`restore`](Self::restore), but if the saved settings are damaged,
    /// set them aside and switch the system proxy off if it points to `addr`,
    /// where PeekWire listens or did last. Any other proxy stays.
    pub fn restore_from(&self, addr: SocketAddr) -> Result<(), PlatformError> {
        self.put_back(Some(addr))
    }

    fn put_back(&self, last: Option<SocketAddr>) -> Result<(), PlatformError> {
        self.put_back_settings(last)?;
        // If it stays, it finds nothing to do and is gone after that.
        let _ = self.at_login.clear();
        Ok(())
    }

    fn put_back_settings(&self, last: Option<SocketAddr>) -> Result<(), PlatformError> {
        let Some(text) = read(&self.saved)? else {
            return self.finish();
        };
        match (serde_json::from_slice(&text), last) {
            (Ok(saved), _) => {
                undo(&saved)?;
                fs::remove_file(&self.saved)?;
            }
            (Err(_), Some(addr)) => {
                let now = os::read()?;
                if os::uses(&now, addr) {
                    os::apply(&os::without(&now, addr))?;
                }
                fs::rename(&self.saved, self.saved.with_extension("json.damaged"))?;
            }
            (Err(error), None) => return Err(error.into()),
        }
        Ok(())
    }

    /// A power cut can undo the renaming but not the change after it. A file
    /// that is not whole is from before any change.
    fn finish(&self) -> Result<(), PlatformError> {
        let new = self.unfinished();
        let Some(text) = read(&new)? else {
            return Ok(());
        };
        if let Ok(saved) = serde_json::from_slice(&text) {
            undo(&saved)?;
        }
        Ok(fs::remove_file(new)?)
    }

    fn unfinished(&self) -> PathBuf {
        self.saved.with_extension("new")
    }

    /// Whether the system proxy points to `addr` right now.
    pub fn is_enabled(&self, addr: SocketAddr) -> bool {
        os::read().is_ok_and(|settings| os::uses(&settings, addr))
    }

    pub fn is_supported() -> bool {
        os::read().is_ok()
    }
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn undo(saved: &Saved) -> Result<(), PlatformError> {
    if os::uses(&os::read()?, saved.addr) {
        os::apply(&saved.previous)?;
    }
    Ok(())
}

/// A process that outlives this one and restores the system proxy after it,
/// however it ends. Without that, a crash would cut off every application.
///
/// Whoever ends this process may also end everything that it started, or that
/// was started from the same terminal. So the guard is started by a process in
/// between, which ends at once: that makes it nobody's child.
pub struct Guard {
    /// Closed by the system when this process ends.
    _pipe: Option<ChildStdin>,
}

/// Tells the guard from the process in between.
const DETACHED: &str = "PEEKWIRE_GUARD_DETACHED";

impl Guard {
    /// Run `command`, which must call [`run_guard`].
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
        }
        // Ctrl+C in a terminal must not reach it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut between = command.env_remove(DETACHED).spawn()?;
        // Taken first, because waiting would close it.
        let pipe = between.stdin.take();
        let status = between.wait()?;
        if !status.success() {
            return Err(io::Error::other(format!("it ended with {status}")));
        }
        Ok(Self { _pipe: pipe })
    }
}

/// Start this program again with the same arguments, on its own.
fn detach() -> io::Result<()> {
    let command = || -> io::Result<Command> {
        let mut command = Command::new(env::current_exe()?);
        command
            .args(env::args_os().skip(1))
            .env(DETACHED, "1")
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(command)
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
        // Terminals and editors put what they start into a job and end it as a
        // whole. Not every job may be left.
        let mut free = command()?;
        free.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
        if free.spawn().is_ok() {
            return Ok(());
        }
        command()?.creation_flags(CREATE_NO_WINDOW).spawn()?;
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command()?, 0).spawn()?;
    Ok(())
}

/// Wait until the process that called [`Guard::spawn`] is gone, then restore
/// the system proxy.
pub fn run_guard(data_dir: &Path) -> Result<(), PlatformError> {
    if env::var_os(DETACHED).is_none() {
        return Ok(detach()?);
    }
    // It never writes. Its end closes the pipe, whatever the reason.
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
    SystemProxy::new(data_dir).restore()
}

#[cfg(all(test, windows))]
#[allow(unsafe_code)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        os::windows::io::AsRawHandle,
        ptr,
        thread::sleep,
        time::{Duration, Instant},
    };

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    use super::*;

    const DIR: &str = "PEEKWIRE_TEST_GUARD_DIR";
    const ROLE: &str = "PEEKWIRE_TEST_GUARD_ROLE";

    fn helper(role: &str, dir: &Path) -> Command {
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "proxy::tests::other_process",
                "--ignored",
                "--nocapture",
            ])
            .env(ROLE, role)
            .env(DIR, dir);
        command
    }

    /// Not a test. Plays the application or its guard for the test below.
    #[test]
    #[ignore = "a part of another test"]
    fn other_process() {
        let Some(dir) = env::var_os(DIR) else { return };
        let dir = Path::new(&dir);
        if env::var_os(ROLE).unwrap() == "guard" {
            return run_guard(dir).unwrap();
        }
        // Until it is in the job.
        io::stdin().read_line(&mut String::new()).unwrap();
        let _guard = Guard::spawn(helper("guard", dir)).unwrap();
        println!("\nready");
        sleep(Duration::from_secs(60));
    }

    /// As after a power cut. An address that no proxy setting has, so that
    /// nothing is changed.
    #[test]
    fn a_damaged_file_does_not_block_the_proxy() {
        let addr = "127.0.0.1:1".parse().unwrap();
        let before = os::read().unwrap();
        for damaged in [&b""[..], &[0; 300], b"{\"addr\":"] {
            let dir = tempfile::tempdir().unwrap();
            let proxy = SystemProxy::new(dir.path());
            let file = dir.path().join(SAVED_FILE);
            fs::write(&file, damaged).unwrap();
            // It cannot know where the proxy pointed.
            assert!(matches!(proxy.restore(), Err(PlatformError::Saved(_))));
            assert!(file.exists());
            proxy.restore_from(addr).unwrap();
            proxy.restore().unwrap();
            let aside = dir.path().join("system-proxy.json.damaged");
            assert_eq!(fs::read(aside).unwrap(), damaged);
        }
        assert_eq!(os::read().unwrap(), before);
    }

    #[test]
    fn a_file_that_was_not_renamed_counts() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = SystemProxy::new(dir.path());
        let saved = Saved {
            addr: "127.0.0.1:1".parse().unwrap(),
            previous: os::read().unwrap(),
        };
        for text in [serde_json::to_vec(&saved).unwrap(), b"{".to_vec()] {
            fs::write(proxy.unfinished(), text).unwrap();
            proxy.restore().unwrap();
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
    }

    /// As when a terminal closes, or the program that it belongs to is updated.
    #[test]
    fn the_guard_survives_the_end_of_everything_around_it() {
        let dir = tempfile::tempdir().unwrap();
        // An address that no proxy setting has, so that nothing is changed.
        let saved = Saved {
            addr: "127.0.0.1:1".parse().unwrap(),
            previous: os::read().unwrap(),
        };
        let file = dir.path().join(SAVED_FILE);
        fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();

        let mut app = helper("app", dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // SAFETY: the structure and the handles are valid during the calls.
        let job = unsafe {
            let job = CreateJobObjectW(ptr::null(), ptr::null());
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            let size = size_of_val(&limits) as u32;
            let limits = ptr::from_ref(&limits).cast();
            assert_ne!(
                SetInformationJobObject(job, JobObjectExtendedLimitInformation, limits, size),
                0
            );
            assert_ne!(AssignProcessToJobObject(job, app.as_raw_handle()), 0);
            job
        };
        app.stdin.take().unwrap().write_all(b"go\n").unwrap();
        let mut lines = BufReader::new(app.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap() == "ready"));
        sleep(Duration::from_millis(300));
        assert!(file.exists(), "it waits for the end of the application");

        // First everything that it started, then everything started with it.
        let id = app.id().to_string();
        let tree = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &id])
            .output();
        assert!(tree.unwrap().status.success());
        // SAFETY: the handle is valid. The system closes it with this process.
        assert_ne!(unsafe { TerminateJobObject(job, 1) }, 0);
        app.wait().unwrap();
        let start = Instant::now();
        while file.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no guard is left"
            );
            sleep(Duration::from_millis(50));
        }
    }
}
