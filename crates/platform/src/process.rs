use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
    thread,
    time::Instant,
};

use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, iterate_sockets_info};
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

/// Find the local processes that own the client ends of these connections to
/// `proxy`. Connections from other devices, or already closed, are left out.
fn find_clients(clients: &[SocketAddr], proxy: SocketAddr) -> HashMap<SocketAddr, Process> {
    let families = if proxy.is_ipv4() {
        AddressFamilyFlags::IPV4
    } else {
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6
    };
    let Ok(sockets) = iterate_sockets_info(families, ProtocolFlags::TCP) else {
        return HashMap::new();
    };
    let mut owners = HashMap::new();
    for socket in sockets.flatten() {
        let ProtocolSocketInfo::Tcp(tcp) = &socket.protocol_socket_info else {
            continue;
        };
        let local = SocketAddr::new(tcp.local_addr, tcp.local_port);
        if tcp.remote_port == proxy.port() && clients.contains(&local) {
            // Of processes sharing a socket, the first is the one that made it.
            if let Some(pid) = socket.associated_pids.iter().min() {
                owners.insert(local, *pid);
            }
        }
    }

    let pids: Vec<Pid> = owners.values().map(|pid| Pid::from_u32(*pid)).collect();
    let Ok(mut system) = System::new() else {
        return HashMap::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    owners
        .into_iter()
        .filter_map(|(addr, pid)| {
            let process = system.process(Pid::from_u32(pid))?;
            let path = process.exe().map(Path::to_owned);
            let name = path
                .as_deref()
                .and_then(app_name)
                .or_else(|| app_name(Path::new(process.name())))
                .unwrap_or_else(|| process.name().to_string_lossy().into_owned());
            Some((addr, Process { pid, name, path }))
        })
        .collect()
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

        let (sender, new_clients) = mpsc::channel();
        sender.send((7, addr)).unwrap();
        drop(sender);
        let mut named = vec![];
        name_clients(&new_clients, proxy, |id, process| {
            named.push((id, process));
        });
        assert_eq!(named, [(7, process.clone())]);
    }
}
