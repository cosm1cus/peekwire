//! The copy of PeekWire that has the rights of an administrator.

mod adapter;
mod network;
mod owner;
mod relay;
mod udp;

use std::{
    env,
    error::Error,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    process::{self, ExitCode},
    ptr,
    sync::{Arc, PoisonError, RwLock},
    thread,
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::ERROR_CANCELLED,
    Storage::FileSystem::GetFinalPathNameByHandleW,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_HIDE},
};
use wintun::Wintun;

use self::{adapter::Adapter, network::Network, relay::Relay};
use crate::{HELPER_ARG, READY, WINTUN, Wanted};

/// Others may read a file, but not change, rename or delete it.
const FILE_SHARE_READ: u32 = 1;
/// After the network changed, it may take a while until Windows is ready.
const TRIES: usize = 10;

/// Ask the user for the rights and start the helper with them.
pub fn launch(port: u16, token: &str, library: &Path) -> Result<(), String> {
    let program = env::current_exe().map_err(|e| e.to_string())?;
    let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
    let args = format!("{HELPER_ARG} {port} {token} \"{}\"", library.display());
    let (verb, program, args) = (
        wide("runas".as_ref()),
        wide(program.as_os_str()),
        wide(args.as_ref()),
    );
    // SAFETY: all texts end with a zero and outlive the call.
    #[allow(unsafe_code)]
    let code = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            program.as_ptr(),
            args.as_ptr(),
            ptr::null(),
            SW_HIDE,
        )
    } as usize;
    // That is how Windows tells success since the times of 16 bits.
    if code > 32 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
        return Err("Windows did not get your permission".to_owned());
    }
    Err(format!("cannot start the helper: {error}"))
}

pub fn run(args: &[String]) -> ExitCode {
    let [port, token, library] = args else {
        return ExitCode::FAILURE;
    };
    let connected = port
        .parse()
        .map_err(io::Error::other)
        .and_then(|port: u16| TcpStream::connect((Ipv4Addr::LOCALHOST, port)));
    let Ok(mut app) = connected else {
        return ExitCode::FAILURE;
    };
    let ended = app
        .write_all(token.as_bytes())
        .map_err(Into::into)
        .and_then(|()| capture(&app, library.as_ref()));
    if let Err(error) = ended {
        let reason = error.to_string().replace(['\r', '\n'], " ");
        let _ = writeln!(app, "{reason}");
    }
    ExitCode::FAILURE
}

/// Goes on until something fails or the app is gone.
fn capture(mut app: &TcpStream, library: &Path) -> Result<(), Box<dyn Error>> {
    let mut lines = BufReader::new(app.try_clone()?).lines();
    let first = lines.next().ok_or("nothing to do")??;
    let first = Wanted::from_line(&first).ok_or("unknown orders")?;
    let wanted = Arc::new(RwLock::new(first));
    let current = wanted.clone();
    thread::spawn(move || {
        while let Some(Ok(line)) = lines.next() {
            if let Some(new) = Wanted::from_line(&line) {
                *current.write().unwrap_or_else(PoisonError::into_inner) = new;
            }
        }
        // Windows cleans up, as it also does after a crash.
        process::exit(0);
    });

    let (_unchanged, library) = load(library)?;
    let mut is_ready = false;
    let mut tries = 0;
    loop {
        // Has to be known before our adapter takes all connections.
        let network = Network::look();
        if network.is_none() {
            if !is_ready {
                return Err("this computer is not connected to a network".into());
            }
            thread::sleep(Duration::from_secs(1));
            continue;
        }
        let round = round(&library, network, &wanted, || {
            if !is_ready {
                writeln!(app, "{READY}")?;
                is_ready = true;
            }
            tries = 0;
            Ok(())
        });
        if let Err(error) = round {
            tries += 1;
            if !is_ready || tries == TRIES {
                return Err(error);
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Capture until the network changes. Everything is set up anew after that.
fn round(
    library: &Wintun,
    network: Network,
    wanted: &Arc<RwLock<Wanted>>,
    ready: impl FnOnce() -> io::Result<()>,
) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (adapter, device) = Adapter::open(library, network.ipv6.is_some())?;
    let result = runtime.block_on(async {
        adapter::wait_until_ready(&network).await?;
        ready()?;
        let relay = Relay::new(&network, wanted.clone());
        tokio::select! {
            () = relay.run(device) => {}
            () = network.wait_for_change() => {}
        }
        Ok(())
    });
    // Drops the connections, and with them their hold on the adapter.
    runtime.shutdown_timeout(Duration::from_secs(3));
    adapter.close();
    result
}

/// The file is in a folder that any program of the user can write to, and it
/// gets the rights of an administrator here. So it has to be the one that we
/// know, and to stay that while it is open.
fn load(path: &Path) -> Result<(File, Wintun), Box<dyn Error>> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let mut content = Vec::new();
    file.read_to_end(&mut content)?;
    if content != WINTUN {
        return Err(format!("{} was changed", path.display()).into());
    }
    // The given path may lead through a link, and to another file by now.
    let path = real_path(&file)?;
    // SAFETY: the library is that of WireGuard, whose functions `wintun`
    // describes.
    #[allow(unsafe_code)]
    let library = unsafe { wintun::load_from_path(path)? };
    Ok((file, library))
}

/// Where an open file is, without any links. While it is open, neither it nor
/// the folders around it can be replaced.
fn real_path(file: &File) -> io::Result<PathBuf> {
    // Longer than any path of Windows.
    let mut path = vec![0; 32 * 1024 + 1];
    // SAFETY: the handle is valid, and the length is that of the buffer.
    #[allow(unsafe_code)]
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        )
    } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let path = path.get(..length).ok_or(io::ErrorKind::InvalidFilename)?;
    Ok(OsString::from_wide(path).into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn only_the_known_library_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wintun.dll");
        fs::write(&path, b"MZ something else").unwrap();
        assert!(load(&path).is_err());

        fs::write(&path, WINTUN).unwrap();
        let loaded = load(&path).unwrap();
        assert!(fs::write(&path, b"MZ something else").is_err());
        assert!(fs::rename(&path, dir.path().join("other.dll")).is_err());
        // Windows keeps the file of a loaded library.
        drop(loaded);
        let _ = dir.close();
    }

    #[test]
    fn a_link_does_not_hide_where_a_file_is() {
        let dir = tempfile::tempdir().unwrap();
        let [real, other, link] = ["real", "other", "link"].map(|name| dir.path().join(name));
        for folder in [&real, &other] {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("wintun.dll"), WINTUN).unwrap();
        }
        let point_to = |folder: &Path| {
            let _ = fs::remove_dir(&link);
            let made = process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .args([&link, folder])
                .output();
            assert!(made.unwrap().status.success());
        };
        point_to(&real);
        let file = File::open(link.join("wintun.dll")).unwrap();
        point_to(&other);
        let expected = fs::canonicalize(real.join("wintun.dll")).unwrap();
        assert_eq!(real_path(&file).unwrap(), expected);
    }

    /// Needs the rights of an administrator and changes the network for some
    /// seconds.
    #[test]
    #[ignore = "changes the network"]
    fn everything_is_set_up_anew_after_a_change() {
        let connect = || {
            let stream = TcpStream::connect("example.com:80").unwrap();
            stream.local_addr().unwrap().ip()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wintun.dll");
        fs::write(&path, WINTUN).unwrap();
        let (_file, library) = load(&path).unwrap();
        let wanted = Arc::default();
        let usual = connect();
        for _ in 0..3 {
            // Looks as if the VPN had just ended.
            let network = Network::look().with_way("VPN");
            let mut address = None;
            round(&library, network, &wanted, || {
                address = Some(thread::spawn(connect));
                Ok(())
            })
            .unwrap();
            assert!(adapter::is_ours(address.unwrap().join().unwrap()));
            assert_eq!(connect(), usual);
        }
    }
}
