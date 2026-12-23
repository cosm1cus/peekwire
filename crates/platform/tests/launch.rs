//! Real programs, told to go through PeekWire with nothing but what
//! [`Launcher`] gives them. The certificate is new, so the system does not know
//! it. A rule answers in place of a server, so no network is needed.

use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use peekwire_core::{Action, Answer, LocalBody, Matcher, Rule, RuleSet};
use peekwire_engine::{CertAuthority, ProxyConfig, ProxyHandle, Recorder, start};
use peekwire_platform::{Browser, Launcher, Shell, browsers};
use peekwire_store::Store;

const ANSWER: &str = "came through PeekWire";

struct Around {
    ca: Arc<CertAuthority>,
    proxy: ProxyHandle,
    store: Arc<Store>,
    dir: tempfile::TempDir,
}

impl Around {
    async fn new() -> Self {
        let ca = Arc::new(CertAuthority::generate().unwrap());
        let config = ProxyConfig::new(ca.clone());
        let answer = Action::MapLocal(Answer {
            status: 200,
            headers: vec![("Content-Type".into(), "text/html".into())],
            body: LocalBody::Text(ANSWER.into()),
        });
        config.rules.set(&RuleSet {
            rules: vec![Rule {
                id: 1,
                name: String::new(),
                enabled: true,
                matcher: Matcher {
                    url: "*.peekwire.test".into(),
                    ..Matcher::default()
                },
                by_ai: false,
                action: answer,
            }],
            ..RuleSet::default()
        });
        let store = Arc::new(Store::default());
        let recorder = store.clone();
        let proxy = start(config, Arc::new(move |event| recorder.record(event)));
        Self {
            ca,
            proxy: proxy.await.unwrap(),
            store,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn launcher(&self) -> Launcher<'_> {
        Launcher {
            proxy: self.proxy.addr(),
            cert_pem: self.ca.cert_pem(),
            cert_key: self.ca.key_hash(),
            is_trusted: false,
            // Spaces and quotes are allowed in names of users.
            dir: self.dir.path().join("it's here"),
        }
    }
}

/// Run a program, unless this computer does not have it.
async fn run(mut command: Command) -> Option<Output> {
    tokio::task::spawn_blocking(move || command.stdin(Stdio::null()).output().ok())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn command_line_tools_accept_the_variables() {
    let around = Around::new().await;
    let variables = around.launcher().environment().unwrap();
    let python =
        "import urllib.request as r; print(r.urlopen('https://python.peekwire.test/').read())";
    let node = "require('https').get('https://node.peekwire.test/', r => r.pipe(process.stdout))";
    let tools: [(&str, &[&str]); 4] = [
        ("curl", &["-sS", "https://curl.peekwire.test/"]),
        ("python3", &["-c", python]),
        ("python", &["-c", python]),
        ("node", &["-e", node]),
    ];
    let mut tried = 0;
    for (tool, args) in tools {
        let mut command = Command::new(tool);
        command.args(args).envs(variables.iter().cloned());
        let Some(output) = run(command).await else {
            continue;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        // Windows has a program in place of Python that only opens the shop.
        // The Python of Apple has a LibreSSL that does not read any variables.
        // Node learned to read these variables in version 24.
        if tool.starts_with("python")
            && !output.status.success()
            && text.is_empty()
            && !errors.contains("Traceback")
            || tool.starts_with("python") && uses_libressl(tool).await
            || tool == "node" && errors.contains("ENOTFOUND")
        {
            continue;
        }
        assert!(text.contains(ANSWER), "{tool}: {text}{errors}");
        tried += 1;
    }
    assert!(tried > 0);
}

async fn uses_libressl(python: &str) -> bool {
    let mut command = Command::new(python);
    command.args(["-c", "import ssl; print(ssl.OPENSSL_VERSION)"]);
    let output = run(command).await.unwrap();
    String::from_utf8_lossy(&output.stdout).starts_with("LibreSSL")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_terminal_accepts_the_line() {
    let around = Around::new().await;
    let (name, shell, option) = if cfg!(windows) {
        ("powershell", Shell::PowerShell, "-Command")
    } else {
        ("sh", Shell::Posix, "-c")
    };
    let line = around.launcher().line_for(shell).unwrap();
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut command = Command::new(name);
    command.args([
        option,
        &format!("{line}; {curl} -sS https://line.peekwire.test/"),
    ]);
    let output = run(command).await.unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("goes through PeekWire at 127.0.0.1"),
        "{errors}"
    );
    assert!(text.contains(ANSWER), "{text}{errors}");
}

/// PowerShell also ends a text at the apostrophe that many names are written with,
/// and curl does not find its files if Windows has another alphabet.
#[tokio::test(flavor = "multi_thread")]
async fn names_in_other_alphabets_are_no_problem() {
    let around = Around::new().await;
    let mut launcher = around.launcher();
    launcher.dir = around.dir.path().join("Дем\u{2019}ян");
    let (name, shell, option) = if cfg!(windows) {
        ("powershell", Shell::PowerShell, "-Command")
    } else {
        ("sh", Shell::Posix, "-c")
    };
    let mut command = Command::new(name);
    let line = launcher.line_for(shell).unwrap();
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let line = format!("{line}; {curl} -sS https://name.peekwire.test/");
    command.args([option, &line]);
    let output = run(command).await.unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("goes through PeekWire at"), "{errors}");
    assert!(text.contains(ANSWER), "{text}{errors}");
}

/// Every browser on this computer, without a window.
#[tokio::test(flavor = "multi_thread")]
async fn browsers_accept_the_certificate() {
    let around = Around::new().await;
    for browser in browsers() {
        if browser.id == "firefox" && !can_prepare_firefox() {
            continue;
        }
        let address = format!("https://{}.peekwire.test/", browser.id);
        let log = around.dir.path().join(browser.id);
        let started = Instant::now();
        let mut status = None;
        // The first time Edge runs on a new Linux computer, it sometimes goes
        // through the proxy but leaves out the address.
        for _ in 0..2 {
            status = visit(&around, &browser, &address, &log).await;
            if status.is_some() {
                break;
            }
            println!("{} did not open the address", browser.name);
        }
        if status != Some(200) {
            let flows = around.store.changes(0, 10_000).flows;
            let seen: Vec<_> = flows.iter().map(|flow| (&flow.url, flow.status)).collect();
            let said = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
            panic!("{}: {status:?}\n{seen:#?}\n{said}", browser.name);
        }
        println!("{} works after {:?}", browser.name, started.elapsed());
    }
}

/// Opens `address` without a window. Returns the status of the answer.
async fn visit(around: &Around, browser: &Browser, address: &str, log: &Path) -> Option<u16> {
    let mut command = browser.command(&around.launcher()).unwrap();
    command.args(match browser.id {
        "firefox" => vec!["--headless"],
        _ => vec!["--headless=new", "--no-sandbox", "--disable-gpu"],
    });
    let mut child = command
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(log).unwrap())
        .spawn()
        .unwrap();
    let mut status = None;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let flows = around.store.changes(0, 10_000).flows;
        let page = flows.into_iter().find(|flow| flow.url == address);
        status = page.and_then(|flow| flow.status);
        if status.is_some() {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    status
}

/// Elsewhere it takes what the system trusts, which a test must not change.
fn can_prepare_firefox() -> bool {
    let certutil = PathBuf::from("/usr/bin/certutil");
    cfg!(target_os = "linux") && certutil.exists()
}
