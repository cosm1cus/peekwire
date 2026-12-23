use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    env,
    ffi::OsStr,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
    thread,
    time::Instant,
};

use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, iterate_sockets_info};
use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// Readable, such as `Google Chrome` or `curl`.
    pub name: String,
    pub path: Option<PathBuf>,
}

/// Name the applications behind new connections until their sender is gone.
///
/// The owner can only be found while the connection is open, so there is no
/// queue: whatever arrived during one look is part of the next. Browsers open
/// connections in bursts, and each look lists every connection of the computer.
pub fn name_clients<T>(
    new_clients: &Receiver<(T, SocketAddr)>,
    proxy: SocketAddr,
    mut found: impl FnMut(T, Process),
) {
    while let Ok(first) = new_clients.recv() {
        let start = Instant::now();
        let batch: Vec<_> = [first].into_iter().chain(new_clients.try_iter()).collect();
        let addrs: Vec<_> = batch.iter().map(|(_, addr)| *addr).collect();
        let mut processes = find_clients(&addrs, proxy);
        for (client, addr) in batch {
            if let Some(process) = processes.remove(&addr) {
                found(client, process);
            }
        }
        // Never more than half the time of one processor.
        thread::sleep(start.elapsed());
    }
}

/// An IPv4 address that a socket for both kinds writes as one of IPv6. Linux has
/// `::ffff:1.2.3.4` for it, and macOS `::1.2.3.4`.
fn plain(address: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = address else {
        return address;
    };
    // `::` and `::1` look like that, too.
    let v4 = v6.to_ipv4().filter(|v4| v4.octets()[0] != 0);
    v4.map_or(address, IpAddr::V4)
}

/// Find the local processes that own the client ends of these connections to
/// `proxy`. Connections from other devices, or already closed, are left out.
fn find_clients(clients: &[SocketAddr], proxy: SocketAddr) -> HashMap<SocketAddr, Process> {
    // Programs may use one socket for both, as those in Java and .NET do. It is
    // in the list of IPv6, whatever it is connected to.
    let families = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
    let Ok(sockets) = iterate_sockets_info(families, ProtocolFlags::TCP) else {
        return HashMap::new();
    };
    let mut owners = HashMap::new();
    for socket in sockets.flatten() {
        let ProtocolSocketInfo::Tcp(tcp) = &socket.protocol_socket_info else {
            continue;
        };
        if tcp.remote_port != proxy.port() {
            continue;
        }
        let local = plain(tcp.local_addr);
        let is_local =
            |addr: &&SocketAddr| addr.port() == tcp.local_port && plain(addr.ip()) == local;
        // Of processes sharing a socket, the first is the one that made it.
        if let Some(client) = clients.iter().find(is_local)
            && let Some(pid) = socket.associated_pids.iter().min()
        {
            owners.insert(*client, *pid);
        }
    }

    let pids: Vec<u32> = owners.values().copied().collect();
    let processes = find_processes(&pids);
    owners
        .into_iter()
        .filter_map(|(addr, pid)| Some((addr, processes.get(&pid)?.clone())))
        .collect()
}

/// Those of these processes that still run, by their ids.
pub fn find_processes(pids: &[u32]) -> HashMap<u32, Process> {
    let Ok(mut system) = System::new() else {
        return HashMap::new();
    };
    let pids: Vec<Pid> = pids.iter().copied().map(Pid::from_u32).collect();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let owners: HashMap<Pid, Pid> = pids
        .iter()
        .filter_map(|pid| Some((*pid, responsible(*pid, system.process(*pid)?.exe()?)?)))
        .collect();
    if !owners.is_empty() {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&owners.values().copied().collect::<Vec<_>>()),
            false,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
        );
    }
    pids.into_iter()
        .filter_map(|pid| {
            let owner = owners.get(&pid).and_then(|owner| system.process(*owner));
            let process = owner.or_else(|| system.process(pid))?;
            let path = process.exe().map(Path::to_owned);
            let name = path
                .as_deref()
                .and_then(app_name)
                .or_else(|| app_name(Path::new(process.name())))
                .unwrap_or_else(|| process.name().to_string_lossy().into_owned());
            let pid = pid.as_u32();
            Some((pid, Process { pid, name, path }))
        })
        .collect()
}

/// A program that runs, maybe as several processes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Program {
    /// Of its file, such as `Discord.exe`.
    pub name: String,
    /// It is connected to other computers.
    pub online: bool,
}

/// Programs that the user may want to look into, those that are online first.
/// Without PeekWire and the parts of Windows.
pub fn running_programs() -> Vec<Program> {
    let Ok(mut system) = System::new() else {
        return vec![];
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let online = online_processes();
    // Such as `c:\windows\`. Windows itself writes it in different ways.
    let lower = |path: &OsStr| path.to_string_lossy().to_lowercase();
    let windows = env::var_os("SystemRoot").map(|dir| lower(&dir) + "\\");
    let me = env::current_exe().ok();
    let mut programs: BTreeMap<String, Program> = BTreeMap::new();
    for (pid, process) in system.processes() {
        // Others belong to the system or to another user.
        let Some(path) = process.exe() else { continue };
        let path_text = lower(path.as_os_str());
        let is_system = |dir: &str| path_text.starts_with(dir);
        if windows.as_deref().is_some_and(is_system) || me.as_deref() == Some(path) {
            continue;
        }
        let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
            continue;
        };
        let program = programs.entry(name.to_lowercase()).or_insert(Program {
            name: name.into_owned(),
            online: false,
        });
        program.online |= online.contains(&pid.as_u32());
    }
    let mut programs: Vec<_> = programs.into_values().collect();
    programs.sort_by_key(|program| !program.online);
    programs
}

/// Names of the applications that the user may want to look into, as they are
/// shown beside their requests. Those of the system are left out.
pub fn running_apps() -> Vec<String> {
    let Ok(mut system) = System::new() else {
        return vec![];
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let online = online_processes();
    let me = env::current_exe().ok();
    let apps: BTreeSet<_> = system
        .processes()
        .iter()
        .filter_map(|(pid, process)| {
            let path = process.exe().filter(|path| me.as_deref() != Some(path))?;
            let is_app = if cfg!(target_os = "macos") {
                is_mac_app(path)
            } else {
                online.contains(&pid.as_u32())
            };
            is_app.then(|| app_name(path)).flatten()
        })
        .collect();
    apps.into_iter().collect()
}

/// It has a bundle, and is not one of the many helpers of macOS. Widgets run
/// even if their application is closed.
fn is_mac_app(path: &Path) -> bool {
    let has = |extension| {
        path.iter()
            .any(|part| Path::new(part).extension() == Some(OsStr::new(extension)))
    };
    let is_helper = ["/System/Library", "/Library", "/usr"]
        .iter()
        .any(|dir| path.starts_with(dir));
    has("app") && !has("appex") && !is_helper
}

/// Safari and many other applications on a Mac leave their connections to a
/// process of the system. This is the application it works for.
#[cfg(target_os = "macos")]
fn responsible(pid: Pid, path: &Path) -> Option<Pid> {
    #[allow(unsafe_code)]
    unsafe extern "C" {
        /// Part of libSystem since macOS 10.14, without a header.
        safe fn responsibility_get_pid_responsible_for_pid(pid: i32) -> i32;
    }
    let name = path.file_name()?.to_str()?;
    if !name.starts_with("com.apple.WebKit.") {
        return None;
    }
    let found = responsibility_get_pid_responsible_for_pid(i32::try_from(pid.as_u32()).ok()?);
    let found = Pid::from_u32(u32::try_from(found).ok()?);
    (found != pid && found.as_u32() > 1).then_some(found)
}

#[cfg(not(target_os = "macos"))]
fn responsible(_: Pid, _: &Path) -> Option<Pid> {
    None
}

fn online_processes() -> HashSet<u32> {
    let families = AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6;
    let Ok(sockets) = iterate_sockets_info(families, ProtocolFlags::TCP) else {
        return HashSet::new();
    };
    let sockets = sockets.flatten().filter(|socket| {
        let ProtocolSocketInfo::Tcp(tcp) = &socket.protocol_socket_info else {
            return false;
        };
        let remote = tcp.remote_addr.to_canonical();
        !remote.is_loopback() && !remote.is_unspecified()
    });
    sockets.flat_map(|socket| socket.associated_pids).collect()
}

/// The name people know: that of the outermost macOS bundle, else of the file.
fn app_name(path: &Path) -> Option<String> {
    let bundle = path
        .iter()
        .filter_map(|part| part.to_str())
        .find_map(|part| part.strip_suffix(".app"));
    if let Some(name) = bundle {
        return Some(name.to_owned());
    }
    let file = path.file_name()?.to_string_lossy();
    // The parts of the emulator that connect for the apps in it.
    if file.starts_with("netsimd") || file.starts_with("qemu-system-") {
        return Some("Android emulator".to_owned());
    }
    let name = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"));
    Some(name.unwrap_or(&file).to_owned())
}

#[cfg(test)]
mod tests {
    use std::{
        net::{TcpListener, TcpStream},
        sync::mpsc,
    };

    use super::*;

    #[test]
    fn names() {
        for (path, name) in [
            (
                "/Applications/Google Chrome.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper",
                "Google Chrome",
            ),
            ("/usr/bin/curl", "curl"),
            ("/opt/app/msedge.exe", "msedge"),
        ] {
            assert_eq!(app_name(Path::new(path)).as_deref(), Some(name));
        }
    }

    #[test]
    fn helpers_of_macos_are_no_apps() {
        for (path, is_app) in [
            ("/Applications/Spotify.app/Contents/MacOS/Spotify", true),
            ("/System/Applications/Mail.app/Contents/MacOS/Mail", true),
            (
                "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock",
                false,
            ),
            (
                "/Library/Apple/System/Library/CoreServices/XProtect.app/Contents/MacOS/XProtect",
                false,
            ),
            (
                "/System/Applications/Stocks.app/Contents/PlugIns/StocksWidget.appex/Contents/MacOS/StocksWidget",
                false,
            ),
            ("/usr/bin/curl", false),
        ] {
            assert_eq!(is_mac_app(Path::new(path)), is_app, "{path}");
        }
    }

    #[test]
    fn a_connection_leads_to_this_process() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = listener.local_addr().unwrap();
        let client = TcpStream::connect(proxy).unwrap();
        let addr = client.local_addr().unwrap();
        let _accepted = listener.accept().unwrap();
        let found = find_clients(&[addr], proxy);
        let process = &found[&addr];
        assert_eq!(process.pid, std::process::id());
        assert_eq!(process.path, std::env::current_exe().ok());
        assert_eq!(find_processes(&[process.pid])[&process.pid], *process);

        let (sender, new_clients) = mpsc::channel();
        sender.send((7, addr)).unwrap();
        drop(sender);
        let mut named = vec![];
        name_clients(&new_clients, proxy, |id, process| {
            named.push((id, process));
        });
        assert_eq!(named, [(7, process.clone())]);
    }

    #[test]
    fn addresses_of_sockets_for_both_kinds() {
        for (address, expected) in [
            ("::ffff:127.0.0.1", "127.0.0.1"),
            ("::192.168.0.7", "192.168.0.7"),
            ("10.0.0.1", "10.0.0.1"),
            ("::1", "::1"),
            ("::", "::"),
            ("fe80::7f00:1", "fe80::7f00:1"),
        ] {
            let address: IpAddr = address.parse().unwrap();
            assert_eq!(plain(address).to_string(), expected);
        }
    }

    /// Windows only allows this for sockets that were prepared for it.
    #[cfg(unix)]
    #[test]
    fn a_socket_for_both_kinds_of_addresses_leads_to_this_process() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = listener.local_addr().unwrap();
        let _client = TcpStream::connect(("::ffff:127.0.0.1", proxy.port())).unwrap();
        let (_accepted, addr) = listener.accept().unwrap();
        assert!(addr.is_ipv4());
        assert_eq!(find_clients(&[addr], proxy)[&addr].pid, std::process::id());
    }

    #[test]
    fn running_programs_are_listed_once() {
        let programs = running_programs();
        let names: HashSet<_> = programs.iter().map(|one| one.name.to_lowercase()).collect();
        assert_eq!(names.len(), programs.len());
        assert!(programs.is_sorted_by_key(|program| !program.online));
        let me = env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(!names.contains(&me));
        assert!(!names.contains("explorer.exe") && !names.contains("svchost.exe"));
    }
}
