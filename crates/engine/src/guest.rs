//! Connections that were redirected to us. They come with the IP address of
//! their server, but people and rules know servers by name.

use std::{io, time::Duration};

use rama::net::client::ConnectorTarget;
use rustls::server::Acceptor;
use tokio::{
    net::TcpStream,
    time::{Instant, sleep, timeout},
};

/// A longer start does not come before the name.
const MAX_START: usize = 16 * 1024;
/// For the rest of a start that arrives in parts.
const REST_WAIT: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(5);
/// With some protocols, the server speaks first.
const SILENCE: Duration = Duration::from_millis(300);
/// Browsers connect long before they need it.
const LONG_SILENCE: Duration = Duration::from_secs(300);

#[derive(Debug, PartialEq, Eq)]
enum Start {
    Named(String),
    Nameless,
    Incomplete,
}

/// The same target with the name of the server, if the application tells it.
/// Leaves what it sent in place.
pub(crate) async fn name_target(
    stream: &TcpStream,
    target: &ConnectorTarget,
) -> io::Result<Option<ConnectorTarget>> {
    let port = target.port();
    let silence = if matches!(port, 80 | 443) {
        LONG_SILENCE
    } else {
        SILENCE
    };
    let mut start = vec![0; MAX_START];
    let Ok(first) = timeout(silence, stream.peek(&mut start)).await else {
        return Ok(None);
    };
    let mut length = first?;
    if length == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let deadline = Instant::now() + REST_WAIT;
    loop {
        match read_start(&start[..length]) {
            Start::Named(name) => return Ok(format!("{name}:{port}").parse().ok()),
            Start::Nameless => return Ok(None),
            Start::Incomplete if length == MAX_START || Instant::now() > deadline => {
                return Ok(None);
            }
            // It would return at once with what we have seen.
            Start::Incomplete => sleep(PAUSE).await,
        }
        length = stream.peek(&mut start).await?;
    }
}

fn read_start(start: &[u8]) -> Start {
    match start.first() {
        Some(0x16) => read_hello(start),
        // Other protocols may start with a letter, too.
        Some(_) if start.iter().take(4).all(u8::is_ascii_uppercase) || is_get(start) => {
            read_head(start)
        }
        _ => Start::Nameless,
    }
}

fn is_get(start: &[u8]) -> bool {
    let length = start.len().min(4);
    ["GET ", "PUT "]
        .iter()
        .any(|get| get.as_bytes()[..length] == start[..length])
}

fn read_hello(mut start: &[u8]) -> Start {
    let mut acceptor = Acceptor::default();
    while !start.is_empty() {
        if !matches!(acceptor.read_tls(&mut start), Ok(1..)) {
            return Start::Nameless;
        }
        match acceptor.accept() {
            Ok(None) => {}
            Ok(Some(accepted)) => {
                let name = accepted.client_hello().server_name().map(str::to_owned);
                return name.map_or(Start::Nameless, Start::Named);
            }
            Err(_) => return Start::Nameless,
        }
    }
    Start::Incomplete
}

fn read_head(start: &[u8]) -> Start {
    let mut lines = start.split_inclusive(|byte| *byte == b'\n');
    let is_http = |line: &[u8]| {
        line.trim_ascii_end()
            .windows(7)
            .any(|part| part == b" HTTP/1")
    };
    match lines.next() {
        Some(first) if first.ends_with(b"\n") && !is_http(first) => return Start::Nameless,
        _ => {}
    }
    for line in lines {
        if !line.ends_with(b"\n") {
            break;
        }
        let line = line.trim_ascii();
        if line.is_empty() {
            return Start::Nameless;
        }
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        if line[..colon].eq_ignore_ascii_case(b"host") {
            let host = String::from_utf8_lossy(line[colon + 1..].trim_ascii());
            // The port is the one that it connected to.
            let name = match host.rsplit_once(':') {
                Some((name, port)) if port.parse::<u16>().is_ok() => name,
                _ => &host,
            };
            return if name.is_empty() {
                Start::Nameless
            } else {
                Start::Named(name.to_owned())
            };
        }
    }
    Start::Incomplete
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_in_requests() {
        let named = |name: &str| Start::Named(name.to_owned());
        for (start, found) in [
            ("GET / HTTP/1.1\r\nA: b\r\nhost: a.b\r\n", named("a.b")),
            ("GET / HTTP/1.1\r\nHost:a.b:8080\r\n\r\n", named("a.b")),
            ("GET / HTTP/1.1\r\nHost: [::1]\r\n", named("[::1]")),
            ("GET / HTTP/1.1\r\nHost: a.", Start::Incomplete),
            ("GET /", Start::Incomplete),
            ("GET / HTTP/1.0\r\n\r\n", Start::Nameless),
            ("PRI * HTTP/2.0\r\n\r\n", Start::Nameless),
            ("EHLO me\r\n", Start::Nameless),
            ("\u{1}\u{2}", Start::Nameless),
            ("WA\u{6}\u{3}", Start::Nameless),
            ("\u{16}\u{3}\u{1}", Start::Incomplete),
            ("", Start::Nameless),
        ] {
            assert_eq!(read_start(start.as_bytes()), found, "{start:?}");
        }
    }
}
