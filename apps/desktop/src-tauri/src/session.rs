use std::{
    env,
    error::Error,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Duration,
};

use peekwire_engine::{
    BypassList, CertAuthority, ClientId, Event, ProxyConfig, ProxyHandle, Recorder, start,
};
use peekwire_platform::{Guard, SystemProxy, find_clients, load_or_create_ca};
use peekwire_store::{ClientInfo, Store};

use crate::{GUARD_ARG, settings::Settings};

/// Everything that lives as long as the window: the proxy, what it recorded,
/// and the state of the operating system around it.
pub struct Session {
    pub dir: PathBuf,
    pub ca: Arc<CertAuthority>,
    pub store: Arc<Store>,
    bypass: Arc<BypassList>,
    system_proxy: SystemProxy,
    inner: Mutex<Inner>,
}

struct Inner {
    settings: Settings,
    proxy: Result<ProxyHandle, String>,
    /// Started with the system proxy, and kept until the end.
    guard: Option<Guard>,
}

impl Session {
    pub fn open(dir: PathBuf) -> Result<Self, Box<dyn Error>> {
        let system_proxy = SystemProxy::new(&dir);
        // A crash without a guard, such as a power cut, leaves work to do here.
        // Failing must not keep the window closed: it offers to switch it off.
        if let Err(error) = system_proxy.restore() {
            eprintln!("cannot restore the system proxy: {error}");
        }
        let settings = Settings::load(&dir);
        let bypass = Arc::new(BypassList::default());
        bypass.set(settings.bypass.clone());
        Ok(Self {
            ca: Arc::new(load_or_create_ca(&dir)?),
            store: Arc::default(),
            bypass,
            system_proxy,
            inner: Mutex::new(Inner {
                settings,
                proxy: Err("not started".to_owned()),
                guard: None,
            }),
            dir,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    /// The address of the running proxy, or why it does not run.
    pub fn proxy_addr(&self) -> Result<SocketAddr, String> {
        self.lock()
            .proxy
            .as_ref()
            .map(ProxyHandle::addr)
            .map_err(Clone::clone)
    }

    pub async fn start_proxy(&self) {
        let port = self.lock().settings.port;
        let mut config = ProxyConfig::new(self.ca.clone());
        config.listen = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        config.bypass = self.bypass.clone();

        let (clients, new_clients) = mpsc::channel();
        let store = self.store.clone();
        let recorder = move |event: Event| {
            if let Event::ClientConnected { client, addr } = event {
                let _ = clients.send((client, addr));
            }
            store.record(event);
        };
        let proxy = start(config, Arc::new(recorder))
            .await
            .map_err(|error| error.to_string());
        if let Ok(proxy) = &proxy {
            let (addr, store) = (proxy.addr(), self.store.clone());
            // Ends when the proxy, and with it the sender, is gone.
            thread::spawn(move || name_clients(&new_clients, addr, &store));
        }
        self.lock().proxy = proxy;
    }

    /// Listen on another port. The system proxy follows.
    pub async fn set_port(&self, port: u16) -> Result<(), String> {
        let system_proxy = self.is_system_proxy();
        let old = {
            let mut inner = self.lock();
            inner.settings.port = port;
            std::mem::replace(&mut inner.proxy, Err("restarting".to_owned()))
        };
        if let Ok(old) = old {
            old.shutdown().await;
        }
        self.start_proxy().await;
        let started = self.proxy_addr();
        if system_proxy {
            // Without a running proxy, this puts the old settings back.
            self.set_system_proxy(started.is_ok())?;
        }
        started?;
        self.save()
    }

    pub fn set_bypass(&self, hosts: Vec<String>) -> Result<(), String> {
        self.bypass.set(hosts.clone());
        self.lock().settings.bypass = hosts;
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        self.settings()
            .save(&self.dir)
            .map_err(|error| format!("cannot save the settings: {error}"))
    }

    pub fn is_system_proxy(&self) -> bool {
        self.proxy_addr()
            .is_ok_and(|addr| self.system_proxy.is_enabled(addr))
    }

    pub fn set_system_proxy(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.system_proxy.restore().map_err(|e| e.to_string());
        }
        let addr = self.proxy_addr()?;
        let mut inner = self.lock();
        if inner.guard.is_none() {
            let guard = env::current_exe().and_then(|program| {
                let mut command = Command::new(program);
                command.arg(GUARD_ARG).arg(&self.dir);
                Guard::spawn(command)
            });
            inner.guard = Some(guard.map_err(|e| format!("cannot start the guard: {e}"))?);
        }
        drop(inner);
        self.system_proxy.enable(addr).map_err(|e| e.to_string())
    }
}

/// Looks up many connections at once, because browsers open them in bursts and
/// each look lists every connection of the computer.
fn name_clients(
    new_clients: &mpsc::Receiver<(ClientId, SocketAddr)>,
    proxy: SocketAddr,
    store: &Store,
) {
    while let Ok(first) = new_clients.recv() {
        let batch: Vec<_> = [first].into_iter().chain(new_clients.try_iter()).collect();
        let addrs: Vec<_> = batch.iter().map(|(_, addr)| *addr).collect();
        let found = find_clients(&addrs, proxy);
        for (client, addr) in batch {
            if let Some(process) = found.get(&addr) {
                let info = ClientInfo {
                    name: process.name.clone(),
                    pid: process.pid,
                    path: process.path.clone(),
                };
                store.set_client(client, info);
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
}
