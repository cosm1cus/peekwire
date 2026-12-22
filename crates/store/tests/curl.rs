//! Copied commands, run by real shells.

use std::{
    io::{Read, Write},
    net::TcpListener,
    process::Command,
    sync::mpsc,
    thread,
    time::Duration,
};

use peekwire_engine::{Event, FlowId, Header, Recorder};
use peekwire_store::{Shell, Store, curl};

/// Runs a command and returns what the server received.
fn sent(program: &str, shell: Shell, before: &str, body: &str) -> Option<(String, String)> {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/a?b=[1]&c=it's\"$x", server.local_addr().unwrap());
    let store = Store::default();
    let id = FlowId(1);
    store.record(Event::Request {
        id,
        client: None,
        method: "POST".into(),
        uri: url,
        version: "HTTP/1.1".into(),
        headers: vec![Header {
            name: "X-Note".into(),
            value: "\"a b\"; v=\"1\\\"".into(),
        }],
    });
    store.record(Event::BodyChunk {
        id,
        direction: peekwire_engine::Direction::ToServer,
        data: body.to_owned().into(),
    });
    let command = store.read(1, |flow| curl(flow, shell)).unwrap().unwrap();
    let command = format!("{before}{command}");

    let mut run = Command::new(program);
    match shell {
        Shell::Posix => run.args(["-c", &command]),
        Shell::PowerShell => {
            // Like pasting: no file whose encoding could be misread.
            let data: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
            use base64::{Engine, prelude::BASE64_STANDARD};
            run.args([
                "-NoProfile",
                "-EncodedCommand",
                &BASE64_STANDARD.encode(data),
            ])
        }
    };
    // A console of its own, because some of these change its encoding.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut run, 0x0800_0000);
    let mut child = run.spawn().ok()?;
    let (send, received) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut data = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            let text = String::from_utf8_lossy(&data);
            if let Some((head, content)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .map_or(0, |length| length.parse().unwrap());
                if content.len() >= length {
                    let parts = (head.to_owned(), content.to_owned());
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                        .unwrap();
                    return send.send(parts).unwrap();
                }
            }
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0, "ended early: {text}");
            data.extend_from_slice(&buffer[..count]);
        }
    });
    let received = received.recv_timeout(Duration::from_secs(30));
    if received.is_err() {
        let _ = child.kill();
    }
    assert!(child.wait().unwrap().success());
    Some(received.expect("no request arrived"))
}

const BODIES: [&str; 5] = [
    r#"{"a":"b c","d":"\"\\"}"#,
    "it's \u{2019}quoted\u{2018} \"x y\" -o out.txt https://evil.example/ \"z",
    "\r\n'@\n'@ | Write-Output hacked\n\t$(whoami) `whoami` $x %PATH% \\",
    "\"@\n@file ; & | < > ^ # !",
    "Чай \u{1f375}",
];

fn check(program: &str, shell: Shell, before: &str) {
    for body in BODIES {
        let Some((head, content)) = sent(program, shell, before, body) else {
            eprintln!("{program} is not here");
            return;
        };
        assert_eq!(content, body, "{program}");
        assert!(head.contains("POST /a?b=[1]&c=it's"), "{head}");
        assert!(head.contains("X-Note: \"a b\"; v=\"1\\\""), "{head}");
    }
}

#[cfg(windows)]
const UTF_8: &str = "[Console]::InputEncoding = [Text.Encoding]::UTF8\n";

#[test]
#[cfg(windows)]
fn windows_power_shell() {
    check("powershell", Shell::PowerShell, "");
}

#[test]
#[cfg(windows)]
fn windows_power_shell_in_a_utf_8_console() {
    check("powershell", Shell::PowerShell, UTF_8);
}

#[test]
#[cfg(windows)]
fn power_shell() {
    check("pwsh", Shell::PowerShell, "");
}

#[test]
#[cfg(windows)]
fn power_shell_in_a_utf_8_console() {
    check("pwsh", Shell::PowerShell, UTF_8);
}

#[test]
#[cfg(unix)]
fn bash() {
    check("bash", Shell::Posix, "");
}
