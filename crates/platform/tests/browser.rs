//! The whole path at once: a real browser, sent here by the system proxy and
//! trusting the certificate, with its traffic recorded under its name.

use std::{path::Path, process::Command, sync::Arc, time::Duration};

use peekwire_engine::{Event, ProxyConfig, Recorder, start};
use peekwire_platform::{SystemProxy, find_clients, load_or_create_ca};
use peekwire_store::{ClientInfo, Store};

/// Needs a trusted root in `PEEKWIRE_TRUSTED_CA` and a browser in `PEEKWIRE_BROWSER`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "changes the system proxy and needs a browser"]
async fn browser_traffic_is_recorded() {
    let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let ca = load_or_create_ca(Path::new(&var("PEEKWIRE_TRUSTED_CA"))).unwrap();

    let store = Arc::new(Store::default());
    let (clients, new_clients) = std::sync::mpsc::channel();
    let sink = store.clone();
    let recorder = move |event: Event| {
        if let Event::ClientConnected { client, addr } = event {
            let _ = clients.send((client, addr));
        }
        sink.record(event);
    };
    let proxy = start(ProxyConfig::new(Arc::new(ca)), Arc::new(recorder))
        .await
        .unwrap();
    let addr = proxy.addr();
    let named = store.clone();
    std::thread::spawn(move || {
        for (client, from) in new_clients {
            if let Some(process) = find_clients(&[from], addr).remove(&from) {
                let info = ClientInfo {
                    name: process.name,
                    pid: process.pid,
                    path: process.path,
                };
                named.set_client(client, info);
            }
        }
    });

    let data = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let system_proxy = SystemProxy::new(data.path());
    system_proxy.enable(addr).unwrap();
    let mut browser = Command::new(var("PEEKWIRE_BROWSER"))
        .args([
            "--headless=new",
            "--no-sandbox",
            "--no-first-run",
            "--disable-gpu",
            "--dump-dom",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg("https://example.com/")
        .spawn()
        .unwrap();

    let mut found = None;
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        found = store.changes(0, 10_000).flows.into_iter().find(|flow| {
            flow.url == "https://example.com/" && flow.duration.is_some() && flow.app.is_some()
        });
        if found.is_some() {
            break;
        }
    }
    let _ = browser.kill();
    let _ = browser.wait();
    system_proxy.restore().unwrap();

    for flow in store.changes(0, 10_000).flows {
        println!("{flow:?}");
    }
    let flow = found.expect("the page was not recorded");
    assert_eq!(flow.status, Some(200));
    let app = flow.app.unwrap().to_lowercase();
    assert!(app.contains("chrome"), "{app}");
}
