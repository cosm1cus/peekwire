//! Runs as root in an Android emulator. A rule of its network sends the new
//! connections of apps here. Each is handed to PeekWire as SOCKS5, with the
//! server it was meant for and the app it is from. Without PeekWire, it goes
//! to its server as if nothing had happened.
//!
//! `scripts/android-relay.mjs` builds it into `crates/platform/src/launch`.

use std::{
    env, fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    process::ExitCode,
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(3);
/// Windows takes seconds to tell that nobody listens. Not every connection
/// should wait for that.
const ABSENCE: Duration = Duration::from_secs(5);
/// For servers that do not answer at once.
const DIRECT_PATIENCE: Duration = Duration::from_secs(30);
/// The number of our own way to connect, which names the app.
const GUEST: u8 = 0x80;
const STACK: usize = 128 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let parsed = match &args[..] {
        [port, proxy, device] => port
            .parse::<u16>()
            .ok()
            .zip(proxy.parse().ok())
            .zip(Some(device)),
        _ => None,
    };
    let Some(((port, proxy), device)) = parsed else {
        eprintln!("usage: peekwire-relay <port> <address of PeekWire> <name of this device>");
        return ExitCode::FAILURE;
    };
    let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("cannot listen: {error}");
            return ExitCode::FAILURE;
        }
    };
    for app in listener.incoming() {
        let Ok(app) = app else {
            // Too many open files, for example.
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        // Refused if there is no memory. Then the app tries again.
        let device = device.clone();
        let _ = thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || relay(app, port, proxy, &device));
    }
    ExitCode::SUCCESS
}

fn relay(app: TcpStream, port: u16, proxy: SocketAddr, device: &str) -> io::Result<()> {
    let server = original_server(&app)?;
    if server.port() == port {
        // Somebody connected to us, not to a server.
        return Ok(());
    }
    let uid = app.peer_addr().ok().and_then(|addr| owner(addr.port()));
    let user = format!("{device}/{}", uid.unwrap_or(0));
    let other = match through(proxy, server, &user) {
        Ok(other) => other,
        Err(_) => TcpStream::connect_timeout(&server.into(), DIRECT_PATIENCE)?,
    };
    let _ = app.set_nodelay(true);
    let _ = other.set_nodelay(true);
    let (from_app, to_server) = (app.try_clone()?, other.try_clone()?);
    let up = thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || pass(&from_app, &to_server))?;
    pass(&other, &app);
    let _ = up.join();
    Ok(())
}

/// Copy until the end, and pass the end on.
fn pass(mut from: &TcpStream, mut to: &TcpStream) {
    if io::copy(&mut from, &mut to).is_ok() {
        let _ = to.shutdown(Shutdown::Write);
    } else {
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    }
}

/// Where the app wanted to connect to before the rule changed it.
#[cfg(target_os = "linux")]
fn original_server(app: &TcpStream) -> io::Result<SocketAddrV4> {
    let address = socket2::SockRef::from(app).original_dst_v4()?;
    address
        .as_socket_ipv4()
        .ok_or_else(|| io::Error::other("not an IPv4 address"))
}

#[cfg(not(target_os = "linux"))]
fn original_server(_: &TcpStream) -> io::Result<SocketAddrV4> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The user id of the app with this end of a connection. Every app has its own.
fn owner(port: u16) -> Option<u32> {
    ["/proc/net/tcp6", "/proc/net/tcp"]
        .iter()
        .find_map(|table| find_owner(&fs::read_to_string(table).ok()?, port))
}

fn find_owner(table: &str, port: u16) -> Option<u32> {
    let end = format!(":{port:04X}");
    table.lines().skip(1).find_map(|line| {
        let mut columns = line.split_ascii_whitespace();
        let is_it = columns.nth(1)?.ends_with(&end);
        // Closed connections belong to nobody.
        let state = columns.nth(1)?;
        let uid = columns.nth(3)?;
        (is_it && state != "06").then(|| uid.parse().ok())?
    })
}

/// Connect to PeekWire, unless it was gone a moment ago.
fn reach(proxy: SocketAddr) -> io::Result<TcpStream> {
    static MISSED: Mutex<Option<Instant>> = Mutex::new(None);
    let missed = || MISSED.lock().unwrap_or_else(PoisonError::into_inner);
    if missed().is_some_and(|missed| missed.elapsed() < ABSENCE) {
        return Err(io::ErrorKind::NotConnected.into());
    }
    let result = TcpStream::connect_timeout(&proxy, PATIENCE);
    *missed() = result.is_err().then(Instant::now);
    result
}

/// Ask PeekWire for a connection to this server. `user` tells the device and
/// the app.
fn through(proxy: SocketAddr, server: SocketAddrV4, user: &str) -> io::Result<TcpStream> {
    let mut stream = reach(proxy)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.write_all(&[5, 1, GUEST])?;
    expect(&mut stream, &[5, GUEST])?;
    let mut request = vec![u8::try_from(user.len()).map_err(io::Error::other)?];
    request.extend(user.as_bytes());
    request.extend([5, 1, 0, 1]);
    request.extend(server.ip().octets());
    request.extend(server.port().to_be_bytes());
    stream.write_all(&request)?;
    expect(&mut stream, &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    stream.set_read_timeout(None)?;
    Ok(stream)
}

fn expect(stream: &mut TcpStream, wanted: &[u8]) -> io::Result<()> {
    let mut answer = vec![0; wanted.len()];
    stream.read_exact(&mut answer)?;
    if answer == wanted {
        Ok(())
    } else {
        Err(io::Error::other("PeekWire refused"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_is_in_the_table_of_android() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0F02000A:E78A 0474D9AC:01BB 06 00000000:00000000 00:00000000 00000000     0        0 0 1 0
   1: 0F02000A:E78A 0474D9AC:01BB 01 00000000:00000000 00:00000000 00000000 10143        0 18273 1 0";
        assert_eq!(find_owner(table, 0xE78A), Some(10143));
        assert_eq!(find_owner(table, 0x01BB), None);
    }

    #[test]
    fn peekwire_learns_the_server_and_the_app() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = listener.local_addr().unwrap();
        let peekwire = thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let mut turn = |count: usize, answer: &[u8]| {
                let mut bytes = vec![0; count];
                stream.read_exact(&mut bytes).unwrap();
                stream.write_all(answer).unwrap();
                bytes
            };
            let hello = turn(3, &[5, 0x80]);
            let request = turn(30, &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
            (hello, request)
        });
        let server = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 443);
        through(proxy, server, "emulator-5554/10143").unwrap();
        let (hello, request) = peekwire.join().unwrap();
        assert_eq!(hello, [5, 1, 0x80]);
        let (app, server) = request.split_at(20);
        assert_eq!(app, b"\x13emulator-5554/10143");
        assert_eq!(server, [5, 1, 0, 1, 192, 0, 2, 1, 1, 187]);
    }
}
