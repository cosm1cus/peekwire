//! Hands the connections of chosen programs to PeekWire, even if they ignore a
//! proxy. Only for Windows.
//!
//! While this is on, all connections of the computer go through a network
//! adapter of ours. Those of other programs go on to their servers. This needs
//! the rights of an administrator, so a second copy of PeekWire does it, the
//! helper. It ends as soon as its connection to the first one does, no matter
//! how. Then Windows removes the adapter, and the network is as before.

#[cfg(all(windows, target_arch = "x86_64"))]
mod helper;

use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    path::Path,
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

/// Starts this program as the helper. More arguments follow.
pub const HELPER_ARG: &str = "--capture-programs";
pub const IS_SUPPORTED: bool = cfg!(all(windows, target_arch = "x86_64"));

/// Before the process id of a program, where PeekWire is told whose connection
/// it gets.
pub const GUEST_PREFIX: &str = "program/";

/// What the helper says when everything is set up.
const READY: &str = "ready";
/// For the helper to connect after the user agreed.
const START_LIMIT: Duration = Duration::from_secs(20);
/// Windows installs a driver at the first time.
const SETUP_LIMIT: Duration = Duration::from_secs(60);
const WINTUN: &[u8] = include_bytes!("../wintun/wintun-x86_64.dll");
const WINTUN_LICENSE: &[u8] = include_bytes!("../wintun/LICENSE.txt");

/// What to capture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// Where PeekWire listens on this computer.
    pub port: u16,
    /// File names, such as `Discord.exe`.
    pub programs: Vec<String>,
}

impl Wanted {
    /// One line. File names have no tabs or line breaks.
    fn to_line(&self) -> String {
        let mut line = self.port.to_string();
        for program in &self.programs {
            line.push('\t');
            line.extend(program.chars().filter(|c| !c.is_control()));
        }
        line.push('\n');
        line
    }

    #[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
    fn from_line(line: &str) -> Option<Self> {
        let mut parts = line.trim_end_matches(['\r', '\n']).split('\t');
        Some(Self {
            port: parts.next()?.parse().ok()?,
            programs: parts.map(str::to_owned).collect(),
        })
    }
}

/// The running helper. Dropping it ends the capture.
#[derive(Debug)]
pub struct Capture {
    helper: TcpStream,
    /// Why it ended, once it did.
    ended: Arc<Mutex<Option<String>>>,
}

impl Capture {
    /// Windows asks the user for permission, so this may take minutes. `dir` is
    /// for a file that the helper needs.
    pub fn start(dir: &Path, wanted: &Wanted) -> Result<Self, String> {
        if !IS_SUPPORTED {
            return Err("this works only on Windows for now".to_owned());
        }
        let dir = dir.join("wintun");
        let library = dir.join("wintun.dll");
        let saved = fs::create_dir_all(&dir).and_then(|()| {
            save(&dir.join("LICENSE.txt"), WINTUN_LICENSE)?;
            save(&library, WINTUN)
        });
        saved.map_err(|e| format!("cannot write {}: {e}", library.display()))?;
        Self::start_with(wanted, |port, token| launch(port, token, &library))
    }

    fn start_with(
        wanted: &Wanted,
        launch: impl FnOnce(u16, &str) -> Result<(), String>,
    ) -> Result<Self, String> {
        let failed = |error: io::Error| format!("cannot talk to the helper: {error}");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let token = token()?;
        launch(port, &token)?;

        let mut helper = accept(&listener, &token).map_err(failed)?;
        helper
            .write_all(wanted.to_line().as_bytes())
            .map_err(failed)?;
        helper.set_read_timeout(Some(SETUP_LIMIT)).map_err(failed)?;
        let mut lines = BufReader::new(helper.try_clone().map_err(failed)?).lines();
        match lines.next() {
            Some(Ok(line)) if line == READY => {}
            Some(Ok(problem)) => return Err(problem),
            Some(Err(error)) => return Err(failed(error)),
            None => return Err("the helper ended too early".to_owned()),
        }
        helper.set_read_timeout(None).map_err(failed)?;
        let ended = Arc::<Mutex<Option<String>>>::default();
        let end = ended.clone();
        thread::spawn(move || {
            // It has nothing more to say, unless something goes wrong.
            let problem = lines.next().and_then(Result::ok);
            let problem = problem.unwrap_or_else(|| "the helper was ended".to_owned());
            *end.lock().unwrap_or_else(PoisonError::into_inner) = Some(problem);
        });
        Ok(Self { helper, ended })
    }

    /// Only new connections are affected.
    pub fn change(&self, wanted: &Wanted) -> Result<(), String> {
        (&self.helper)
            .write_all(wanted.to_line().as_bytes())
            .map_err(|e| format!("cannot talk to the helper: {e}"))
    }

    /// Why it ended by itself. `None` while it works.
    pub fn problem(&self) -> Option<String> {
        let ended = self.ended.lock();
        ended.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.helper.shutdown(Shutdown::Both);
    }
}

/// Be the helper. `args` are those after [`HELPER_ARG`].
pub fn run_helper(args: &[String]) -> ExitCode {
    #[cfg(all(windows, target_arch = "x86_64"))]
    return helper::run(args);
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = args;
        ExitCode::FAILURE
    }
}

fn launch(port: u16, token: &str, library: &Path) -> Result<(), String> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    return helper::launch(port, token, library);
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = (port, token, library);
        Err("not supported".to_owned())
    }
}

/// Writes only if needed: a helper that still ends has the file open.
fn save(path: &Path, content: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    fs::write(path, content)
}

/// Any program of this computer can connect. Only the helper knows this.
fn token() -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn accept(listener: &TcpListener, token: &str) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    while start.elapsed() < START_LIMIT {
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(error) => return Err(error),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut said = vec![0; token.len()];
        if io::Read::read_exact(&mut stream, &mut said).is_ok() && said == token.as_bytes() {
            return Ok(stream);
        }
    }
    Err(io::Error::other("it did not start in time"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(port: u16, programs: &[&str]) -> Wanted {
        Wanted {
            port,
            programs: programs.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    /// Does what the helper does, without changing the network.
    fn helper(port: u16, token: &str) -> (TcpStream, BufReader<TcpStream>) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(token.as_bytes()).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        (stream, reader)
    }

    fn read(reader: &mut BufReader<TcpStream>) -> Option<Wanted> {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        Wanted::from_line(&line)
    }

    #[test]
    fn a_line_says_what_to_capture() {
        for wanted in [
            wanted(9090, &[]),
            wanted(1, &["Discord.exe", "My App.exe", "Їжак.exe"]),
        ] {
            assert_eq!(Wanted::from_line(&wanted.to_line()), Some(wanted));
        }
        assert_eq!(Wanted::from_line(""), None);
    }

    #[test]
    fn the_helper_follows_changes_and_the_end() {
        let first = wanted(9090, &["a.exe"]);
        let (sender, heard) = std::sync::mpsc::channel();
        let capture = Capture::start_with(&first, |port, token| {
            let token = token.to_owned();
            thread::spawn(move || {
                // Somebody else is not taken for the helper.
                let _stranger = helper(port, &"0".repeat(token.len()));
                let (mut stream, mut reader) = helper(port, &token);
                sender.send(read(&mut reader)).unwrap();
                writeln!(stream, "{READY}").unwrap();
                sender.send(read(&mut reader)).unwrap();
                sender.send(read(&mut reader)).unwrap();
            });
            Ok(())
        })
        .unwrap();
        assert_eq!(heard.recv().unwrap(), Some(first));
        let second = wanted(9091, &["a.exe", "b.exe"]);
        capture.change(&second).unwrap();
        assert_eq!(heard.recv().unwrap(), Some(second));
        assert_eq!(capture.problem(), None);
        drop(capture);
        assert_eq!(heard.recv().unwrap(), None);
    }

    #[test]
    fn problems_are_told() {
        let refused = Capture::start_with(&Wanted::default(), |_, _| Err("no".to_owned()));
        assert_eq!(refused.unwrap_err(), "no");

        let failed = Capture::start_with(&Wanted::default(), |port, token| {
            let token = token.to_owned();
            thread::spawn(move || {
                let (mut stream, mut reader) = helper(port, &token);
                read(&mut reader);
                writeln!(stream, "no driver").unwrap();
            });
            Ok(())
        });
        assert_eq!(failed.unwrap_err(), "no driver");

        let capture = Capture::start_with(&Wanted::default(), |port, token| {
            let token = token.to_owned();
            thread::spawn(move || {
                let (mut stream, mut reader) = helper(port, &token);
                read(&mut reader);
                writeln!(stream, "{READY}").unwrap();
            });
            Ok(())
        })
        .unwrap();
        let start = Instant::now();
        while capture.problem().is_none() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(capture.problem().unwrap(), "the helper was ended");
    }
}
