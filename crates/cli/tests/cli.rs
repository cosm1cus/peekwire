//! The program itself, with `curl` as the one whose traffic it sees. A rule
//! answers in place of a server, so no network is needed.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
};

use peekwire_core::{Action, Answer, LocalBody, Matcher, Rule, RuleSet};
use serde_json::{Value, json};

const CURL: &str = if cfg!(windows) { "curl.exe" } else { "curl" };

struct Place(tempfile::TempDir);

impl Place {
    /// With rules for the app: `ok.peekwire.test` works, `bad.peekwire.test`
    /// answers with an error.
    fn new() -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        let rule = |id, host: &str, status| Rule {
            id,
            name: String::new(),
            enabled: true,
            matcher: Matcher {
                url: host.into(),
                ..Matcher::default()
            },
            by_ai: false,
            action: Action::MapLocal(Answer {
                status,
                headers: vec![],
                body: LocalBody::Text(format!("answer {status}")),
            }),
        };
        let set = RuleSet {
            rules: vec![
                rule(1, "ok.peekwire.test", 200),
                rule(2, "bad.peekwire.test", 500),
            ],
            ..RuleSet::default()
        };
        fs::create_dir(place.path("data")).unwrap();
        set.save(&place.path("data/rules.json")).unwrap();
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_peekwire-cli"));
        command
            .current_dir(self.0.path())
            .env("PEEKWIRE_DATA_DIR", self.path("data"))
            .stdin(Stdio::null())
            .args(args);
        command
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = self.command(args).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (status.code().unwrap(), text(stdout), text(stderr))
    }
}

#[test]
fn a_command_goes_through_the_rules() {
    let place = Place::new();
    let ok = "https://ok.peekwire.test/a?token=s3cr3tvalue";
    let (code, out, err) = place.run(&["run", "--save", "all.har", "--", CURL, "-sS", ok]);
    assert_eq!((code, out.as_str()), (0, "answer 200"), "{err}");
    assert!(err.contains("200 GET"), "{err}");
    assert!(err.contains("[rule]"), "{err}");
    let saved = fs::read_to_string(place.path("all.har")).unwrap();
    assert!(saved.contains("answer 200"), "{saved}");
    for text in [&err, &saved] {
        assert!(!text.contains("s3cr3tvalue"), "{text}");
    }

    // Nothing that belongs to the app has changed.
    let mut files: Vec<_> = fs::read_dir(place.path("data"))
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["ca-key.pem", "ca.pem", "rules.json", "terminal"]);

    let (code, out, _) = place.run(&["show", "--json", "all.har"]);
    let row: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!((code, &row["status"]), (0, &json!(200)));
    let (code, ..) = place.run(&["convert", "all.har", "all.peekwire"]);
    assert_eq!(code, 0);
    let (_, out, _) = place.run(&["show", "all.peekwire"]);
    assert!(out.contains("ok.peekwire.test/a"), "{out}");
    let (_, out, _) = place.run(&["show", "--failed", "all.peekwire"]);
    assert_eq!(out, "");
}

#[test]
fn failures_can_fail_a_build() {
    let place = Place::new();
    let bad = "https://bad.peekwire.test/";
    let (code, ..) = place.run(&["run", "--", CURL, "-sS", bad]);
    assert_eq!(code, 0);
    let (code, _, err) = place.run(&["run", "--fail-on-error", "-q", "--", CURL, "-sS", bad]);
    assert_eq!((code, err.trim()), (1, "peekwire-cli: failed requests: 1"));
    // The code of the command itself comes first.
    let (code, ..) = place.run(&["run", "--fail-on-error", "--", CURL, "-sSf", bad]);
    // Some versions of curl, such as the one of macOS, say 56 here.
    assert!([22, 56].contains(&code), "{code}");
}

#[test]
fn mistakes_are_found_before_the_command_starts() {
    let place = Place::new();
    let wrong = r#"{"formatVersion": 1, "enabled": true, "rules": "x"}"#;
    fs::write(place.path("wrong.json"), wrong).unwrap();
    let run = |options: &[&str]| {
        let command = ["--", CURL, "-o", "started", "https://ok.peekwire.test/"];
        place.run(&[&["run"], options, &command].concat())
    };
    for options in [
        &["--rules", "missing.json"],
        &["--rules", "wrong.json"],
        &["--save", "all.txt"],
    ] {
        let (code, _, err) = run(options);
        assert_eq!(code, 125, "{err}");
    }
    assert!(!place.path("started").exists());

    // A damaged file of the app stays for the app to deal with.
    fs::write(place.path("data/settings.json"), "{").unwrap();
    let (code, _, err) = run(&[]);
    assert!(code == 125 && err.contains("settings"), "{err}");
    assert!(place.path("data/settings.json").exists());
}

/// Ends with the test, even if that fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn it_serves_programs_and_ai_clients() {
    let place = Place::new();
    let rules = place.path("data/rules.json");
    let mut set = RuleSet::load(&rules).unwrap();
    set.rules.push(Rule {
        id: 3,
        action: Action::Breakpoint {
            request: false,
            response: true,
        },
        ..set.rules[0].clone()
    });
    set.save(&rules).unwrap();
    let mut command = place.command(&["serve", "--port", "0", "--save", "all.har"]);
    command.args(["--ai-host", "ok.peekwire.test", "--ai-port", "0"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut running = Running(command.spawn().unwrap());
    let mut errors = BufReader::new(running.0.stderr.take().unwrap());
    let mut next = |after: &str| {
        let mut line = String::new();
        errors.read_line(&mut line).unwrap();
        let (_, rest) = line.split_once(after).expect(&line);
        rest.split(' ').next().unwrap().trim().to_owned()
    };
    // Nobody is at this terminal, so no request may wait for somebody.
    next("breakpoints are left out");
    let proxy = next("listens on ").trim_end_matches('.').to_owned();
    let ai = next("clients use http://");
    next("Ctrl+C");

    let request = "GET http://ok.peekwire.test/b HTTP/1.1\r\nHost: ok.peekwire.test\r\nConnection: close\r\n\r\n";
    assert!(send(&proxy, request).ends_with("answer 200"));
    let mut lines = BufReader::new(running.0.stdout.take().unwrap()).lines();
    let line = lines.next().unwrap().unwrap();
    assert!(line.contains("http://ok.peekwire.test/b"), "{line}");

    // Some programs do not encode their addresses.
    let raw = request.replace("/b ", "/шлях ");
    assert!(send(&proxy, &raw).ends_with("answer 200"));

    let token = fs::read_to_string(place.path("data/ai-token")).unwrap();
    let ai = ai.strip_suffix("/mcp").unwrap();
    let call = |name: &str, arguments: Value| {
        let params = json!({"name": name, "arguments": arguments});
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let body = body.to_string();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {ai}\r\nConnection: close\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\nAuthorization: Bearer {}\r\n\
             Content-Length: {}\r\n\r\n{body}",
            token.trim(),
            body.len()
        );
        send(ai, &request)
    };
    let found = call("find_requests", json!({}));
    assert!(found.contains("ok.peekwire.test/b"), "{found}");
    // Nobody could allow it.
    let refused = call(
        "send_request",
        json!({"method": "GET", "url": "http://ok.peekwire.test/c"}),
    );
    assert!(refused.contains("did not allow"), "{refused}");

    #[cfg(unix)]
    {
        let id = running.0.id().to_string();
        assert!(Command::new("kill").arg(id).status().unwrap().success());
        assert!(running.0.wait().unwrap().success());
        let saved = fs::read_to_string(place.path("all.har")).unwrap();
        assert!(saved.contains("answer 200"), "{saved}");
    }
}

fn send(addr: &str, request: &str) -> String {
    let mut io = TcpStream::connect(addr).unwrap();
    io.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    io.read_to_string(&mut reply).unwrap();
    reply
}
