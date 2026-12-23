//! PeekWire without a window: the proxy, what it recorded, its rules, its
//! settings, and the server for AI clients. The window and the command line are
//! both built on this.

pub mod android;
pub mod captured;
pub mod copying;
mod network;
pub mod settings;
pub mod traffic;

use std::{
    collections::{HashMap, VecDeque},
    env,
    error::Error,
    fs,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use peekwire_capture::{Capture, GUEST_PREFIX};
use peekwire_core::RuleSet;
use peekwire_engine::{
    CertAuthority, ClientId, ClientIdentities, Devices, Event, HostList, ProxyConfig, ProxyHandle,
    Recorder, Rejection, Rejections, RuleBook, Rules, Sender, Upstream, start,
};
use peekwire_mcp::{Access, Action, Approvals, ProxyState, Server};
use peekwire_platform::{
    Guard, Launcher, Process, SystemProxy, Trust, load_or_create_ca, load_or_create_token,
    name_clients, replace_token, trust,
};
use peekwire_protocols::CurrentSchemas;
use peekwire_store::{ClientInfo, Store};

use crate::settings::{AiSettings, RejectedHost, ReverseSettings, Settings, SettingsProblem};

/// Starts this program as the guard described at [`Guard`].
pub const GUARD_ARG: &str = "--restore-proxy-after-exit";
/// The first argument of the application when it runs at the sign-in, only to
/// call [`restore_after_login`]. The data folder follows.
pub const LOGIN_ARG: &str = "--restore-proxy-after-login";

/// Calls of AI clients that the window can show.
const MAX_ACTIONS: usize = 500;
/// Of the file with all calls. One older file is kept beside it.
const MAX_LOG: u64 = 5 * 1024 * 1024;
const LOG_FILE: &str = "ai-log.jsonl";

/// Everything that lives as long as the window: the proxy, what it recorded,
/// and the state of the operating system around it.
pub struct Session {
    pub dir: PathBuf,
    pub ca: Arc<CertAuthority>,
    pub store: Arc<Store>,
    pub rules: Arc<RuleBook>,
    /// What AI clients want to do.
    pub approvals: Arc<Approvals>,
    bypass: Arc<HostList>,
    rejections: Arc<Rejections>,
    upstream: Arc<Upstream>,
    identities: Arc<ClientIdentities>,
    devices: Arc<Devices>,
    pub schemas: Arc<CurrentSchemas>,
    /// Hosts that AI clients may see.
    ai_hosts: Arc<HostList>,
    ai_log: Mutex<VecDeque<Action>>,
    trusted: AtomicBool,
    /// Held while the proxy stops and starts.
    restarting: tokio::sync::Mutex<()>,
    /// Held while the settings are written.
    saving: Mutex<()>,
    system_proxy: SystemProxy,
    /// Connected emulators, and the port of the proxy that each looks for.
    android: Mutex<HashMap<String, u16>>,
    /// Held while one is being connected.
    connecting_android: Mutex<()>,
    /// The apps in them by their user ids, as far as they are known.
    android_apps: Mutex<HashMap<String, HashMap<u32, String>>>,
    /// Held while a device is asked for them.
    asking_android: Mutex<()>,
    capture: Mutex<Option<Capture>>,
    /// Held while the user is asked for permission.
    starting_capture: Mutex<()>,
    /// Whether changes are kept for the next start.
    is_kept: bool,
    settings_problem: Option<SettingsProblem>,
    inner: Mutex<Inner>,
}

/// How to work beside the window, which may be open and own the files.
pub struct Headless {
    /// 0 for any that is free.
    pub port: u16,
    pub rules: RuleSet,
    /// Hosts to leave encrypted, besides those in the settings.
    pub bypass: Vec<String>,
    pub reverse: Vec<ReverseSettings>,
    pub ai: AiSettings,
}

struct Inner {
    settings: Settings,
    proxy: Result<ProxyHandle, String>,
    /// Started with the system proxy, and kept until the end.
    guard: Option<Guard>,
    ai: Option<Result<Server, String>>,
}

impl Session {
    pub fn open(dir: PathBuf) -> Result<Self, Box<dyn Error>> {
        let (settings, problem) = Settings::load(&dir);
        let last = last_addr(&settings);
        // A crash without a guard, such as a power cut, leaves work to do here.
        // Failing must not keep the window closed: it offers to switch it off.
        if let Err(error) = SystemProxy::new(&dir).restore_from(last) {
            eprintln!("cannot restore the system proxy: {error}");
        }
        let rules = RuleBook::open(&dir, Arc::new(Rules::default()));
        let mut session = Self::new(dir, settings, rules, true)?;
        session.settings_problem = problem;
        Ok(session)
    }

    /// Use the certificate and the connections that the user set up, and leave
    /// everything on the disk and in the system as it is.
    pub fn headless(dir: PathBuf, wanted: Headless) -> Result<Self, Box<dyn Error>> {
        let settings = Settings::read(&dir);
        let mut settings = settings
            .map_err(|error| format!("cannot read the settings in {}: {error}", dir.display()))?;
        settings.port = wanted.port;
        settings.bypass.extend(wanted.bypass);
        settings.reverse = wanted.reverse;
        settings.ai = wanted.ai;
        // Nobody could allow a device, or notice what is no longer decrypted.
        settings.network = false;
        settings.rejected.clear();
        let rules = RuleBook::temporary(wanted.rules, Arc::new(Rules::default()));
        Self::new(dir, settings, rules, false)
    }

    fn new(
        dir: PathBuf,
        settings: Settings,
        rules: RuleBook,
        is_kept: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let bypass = Arc::new(HostList::default());
        bypass.set(settings.bypass.clone());
        let rejections = Arc::new(Rejections::default());
        rejections.set(settings.rejected.iter().map(Into::into).collect());
        let ai_hosts = Arc::new(HostList::default());
        ai_hosts.set(settings.ai.hosts.clone());
        let session = Self {
            ca: Arc::new(load_or_create_ca(&dir)?),
            store: Arc::default(),
            rules: Arc::new(rules),
            approvals: Arc::default(),
            bypass,
            rejections,
            upstream: Arc::default(),
            identities: Arc::default(),
            devices: Arc::default(),
            schemas: Arc::default(),
            ai_hosts,
            ai_log: Mutex::default(),
            trusted: AtomicBool::new(false),
            restarting: tokio::sync::Mutex::default(),
            saving: Mutex::default(),
            system_proxy: SystemProxy::new(&dir),
            android: Mutex::default(),
            connecting_android: Mutex::default(),
            android_apps: Mutex::default(),
            asking_android: Mutex::default(),
            capture: Mutex::default(),
            starting_capture: Mutex::default(),
            is_kept,
            settings_problem: None,
            inner: Mutex::new(Inner {
                settings,
                proxy: Err("not started".to_owned()),
                guard: None,
                ai: None,
            }),
            dir,
        };
        session.apply_network();
        Ok(session)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    /// Why the defaults are in use, although there were other settings.
    pub fn settings_problem(&self) -> Option<&str> {
        let problem = self.settings_problem.as_ref()?;
        Some(&problem.reason)
    }

    /// Whether the settings can be saved. What goes into files of its own must
    /// not be written either if they cannot: it may replace what is in use.
    fn check_saving(&self) -> Result<(), String> {
        match &self.settings_problem {
            Some(problem) if problem.is_locked => {
                Err(format!("nothing can be saved: {}", problem.reason))
            }
            _ => Ok(()),
        }
    }

    /// The address of the running proxy, or why it does not run.
    pub fn proxy_addr(&self) -> Result<SocketAddr, String> {
        self.lock()
            .proxy
            .as_ref()
            .map(ProxyHandle::addr)
            .map_err(Clone::clone)
    }

    /// Makes requests through the running proxy.
    pub fn sender(&self) -> Result<Sender, String> {
        self.lock()
            .proxy
            .as_ref()
            .map(ProxyHandle::sender)
            .map_err(|error| format!("the proxy is not running: {error}"))
    }

    pub async fn start_proxy(self: &Arc<Self>) {
        let settings = self.settings();
        let ip = if settings.network {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        };
        let mut config = ProxyConfig::new(self.ca.clone());
        config.listen = SocketAddr::from((ip, settings.port));
        config.bypass = self.bypass.clone();
        config.rejections = self.rejections.clone();
        config.rules = self.rules.active().clone();
        config.upstream = self.upstream.clone();
        config.identities = self.identities.clone();
        config.devices = self.devices.clone();
        config.reverse = settings.reverse.iter().map(Into::into).collect();

        let (clients, new_clients) = mpsc::channel();
        let store = self.store.clone();
        let rejections = self.rejections.clone();
        let session = Arc::downgrade(self);
        let recorder = move |event: Event| {
            if let Event::HostRejected { .. } = event
                && let Some(session) = session.upgrade()
            {
                // Not here, where traffic would wait for the disk. Forgetting it
                // costs a few failed connections next time.
                std::thread::spawn(move || session.save_rejections());
            }
            if let Event::ClientConnected {
                client,
                addr,
                own: false,
                ref guest,
            } = event
            {
                let session = session.upgrade();
                let (store, rejections) = (store.clone(), rejections.clone());
                let found = move |process| set_process(&store, &rejections, client, process);
                let named = |name| Process {
                    pid: 0,
                    name,
                    path: None,
                };
                let name = session
                    .as_ref()
                    .and_then(|session| session.device_name(addr.ip()));
                match (name, guest.clone(), session) {
                    (Some(name), ..) => found(named(name)),
                    (_, Some(guest), _) if guest.starts_with(GUEST_PREFIX) => {
                        thread::spawn(move || captured::find_process(&guest).map(found));
                    }
                    (_, Some(guest), Some(session)) => {
                        // Asking the emulator takes a moment.
                        match session.known_android_app(&guest) {
                            Some(name) => found(named(name)),
                            None => drop(thread::spawn(move || {
                                found(named(session.find_android_app(&guest)));
                            })),
                        }
                    }
                    _ => {
                        let _ = clients.send((client, addr));
                    }
                }
            }
            store.record(event);
        };
        let proxy = start(config, Arc::new(recorder))
            .await
            .map_err(|error| error.to_string());
        if let Ok(proxy) = &proxy {
            let (addr, store) = (proxy.addr(), self.store.clone());
            let rejections = self.rejections.clone();
            // Ends when the proxy, and with it the sender, is gone.
            thread::spawn(move || {
                name_clients(&new_clients, addr, |client, process| {
                    set_process(&store, &rejections, client, process);
                });
            });
        }
        self.lock().proxy = proxy;
    }

    /// Listen on another port. The system proxy follows.
    pub async fn set_port(self: &Arc<Self>, port: u16) -> Result<(), String> {
        let mut settings = self.settings();
        settings.port = port;
        if settings.upstream.enabled {
            network::check_upstream(&settings)?;
        }
        self.restart(|settings| settings.port = port).await
    }

    /// Start the proxy again with other settings.
    async fn restart(self: &Arc<Self>, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let _restarting = self.restarting.lock().await;
        let system_proxy = self.is_system_proxy();
        let old = {
            let mut inner = self.lock();
            change(&mut inner.settings);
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
        self.update_capture()?;
        self.save()
    }

    pub fn set_bypass(&self, hosts: Vec<String>) -> Result<(), String> {
        self.bypass.set(hosts.clone());
        self.lock().settings.bypass = hosts;
        self.save()
    }

    /// Decrypt a host for an application again after it was given up.
    pub fn decrypt_again(&self, host: String, app: Option<String>) -> Result<(), String> {
        self.rejections.forget(&Rejection { host, app });
        self.save_rejections()
    }

    /// Look only into this application. The others are passed on untouched.
    /// It is not kept, so that nobody has to remember it at the next start.
    pub fn set_only_app(&self, app: Option<String>) {
        self.rejections.set_only(app);
    }

    pub fn only_app(&self) -> Option<String> {
        self.rejections.only()
    }

    fn save_rejections(&self) -> Result<(), String> {
        {
            let mut inner = self.lock();
            inner.settings.rejected = self.rejections.list().iter().map(Into::into).collect();
        }
        self.save()
    }

    /// Ask the operating system whether it trusts the certificate.
    pub fn trust(&self) -> Result<Trust, String> {
        let trust = trust(self.ca.cert_pem()).map_err(|e| e.to_string())?;
        // Unless all applications should accept it, a refusal means nothing.
        let trusted = trust == Trust::Trusted;
        self.trusted.store(trusted, Ordering::Relaxed);
        self.rejections.set_enabled(trusted);
        Ok(trust)
    }

    /// Starts browsers and terminals that go through the running proxy.
    pub fn launcher(&self) -> Result<Launcher<'_>, String> {
        let proxy = self.proxy_addr();
        Ok(Launcher {
            proxy: proxy.map_err(|error| format!("the proxy is not running: {error}"))?,
            cert_pem: self.ca.cert_pem(),
            cert_key: self.ca.key_hash(),
            is_trusted: self.trust()? == Trust::Trusted,
            dir: self.dir.clone(),
        })
    }

    /// Start, change or stop the server for AI clients.
    pub async fn set_ai(self: &Arc<Self>, ai: AiSettings) -> Result<(), String> {
        self.lock().settings.ai = ai;
        // Even if they cannot be saved: switching off must work.
        self.start_ai().await;
        self.save()?;
        match &self.lock().ai {
            Some(Err(error)) => Err(error.clone()),
            _ => Ok(()),
        }
    }

    /// Lock out every client that knows the current token.
    pub async fn replace_ai_token(self: &Arc<Self>) -> Result<(), String> {
        replace_token(&self.dir).map_err(|e| format!("cannot save a new token: {e}"))?;
        self.start_ai().await;
        Ok(())
    }

    /// Bring the server in line with the settings.
    pub async fn start_ai(self: &Arc<Self>) {
        let (settings, old) = {
            let mut inner = self.lock();
            (inner.settings.ai.clone(), inner.ai.take())
        };
        if let Some(Ok(old)) = old {
            old.shutdown().await;
        }
        self.ai_hosts.set(settings.hosts);
        // They were asked for under other settings.
        self.approvals.clear();
        if !settings.enabled {
            return;
        }
        let (state, log) = (Arc::downgrade(self), Arc::downgrade(self));
        let sender = Arc::downgrade(self);
        let access = Access {
            store: self.store.clone(),
            hosts: self.ai_hosts.clone(),
            rules: self.rules.clone(),
            sender: Box::new(move || sender.upgrade().ok_or("PeekWire is closing")?.sender()),
            approvals: self.approvals.clone(),
            schemas: self.schemas.clone(),
            state: Box::new(move || {
                let Some(session) = state.upgrade() else {
                    return ProxyState::default();
                };
                ProxyState {
                    address: session.proxy_addr().ok().map(|addr| addr.to_string()),
                    is_system_proxy: session.is_system_proxy(),
                    certificate_trusted: session.trusted.load(Ordering::Relaxed),
                }
            }),
            log: Box::new(move |action| {
                if let Some(session) = log.upgrade() {
                    session.log_ai(action);
                }
            }),
        };
        let server = match load_or_create_token(&self.dir) {
            Ok(token) => peekwire_mcp::start(settings.port, token, Arc::new(access)).await,
            Err(error) => Err(error),
        };
        let port = settings.port;
        self.lock().ai = Some(server.map_err(|e| format!("cannot listen on port {port}: {e}")));
    }

    /// The address and token for AI clients, or why there is no server.
    pub fn ai_server(&self) -> Option<Result<(String, String), String>> {
        let url = self.lock().ai.as_ref().map(|server| match server {
            Ok(server) => Ok(server.url()),
            Err(error) => Err(error.clone()),
        })?;
        Some(url.and_then(|url| {
            let token = load_or_create_token(&self.dir).map_err(|e| e.to_string())?;
            Ok((url, token))
        }))
    }

    /// Let an AI client do what it asked for, or not.
    pub fn decide(&self, id: u64, allow: bool) -> Result<(), String> {
        let approval = self.approvals.decide(id, allow)?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        self.log_ai(Action {
            time: time.unwrap_or_default().as_millis() as u64,
            client: approval.client,
            tool: if allow { "allowed" } else { "denied" }.to_owned(),
            arguments: approval.title,
            ok: allow,
            size: 0,
        });
        Ok(())
    }

    fn log_ai(&self, action: Action) {
        let mut log = self.ai_log.lock().unwrap_or_else(PoisonError::into_inner);
        // Written while locked, so that lines do not mix.
        if let Err(error) = append(&self.dir, &action) {
            eprintln!("cannot write the log of AI access: {error}");
        }
        log.push_back(action);
        if log.len() > MAX_ACTIONS {
            log.pop_front();
        }
    }

    /// What AI clients did, newest first.
    pub fn ai_log(&self) -> Vec<Action> {
        let log = self.ai_log.lock().unwrap_or_else(PoisonError::into_inner);
        log.iter().rev().cloned().collect()
    }

    fn save(&self) -> Result<(), String> {
        if !self.is_kept {
            return Ok(());
        }
        self.check_saving()?;
        // An older copy must not be written last.
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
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
            let restored = match self.proxy_addr() {
                Ok(addr) => self.system_proxy.restore_from(addr),
                Err(_) => self.system_proxy.restore(),
            };
            return restored.map_err(|e| e.to_string());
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
        let at_login = inner.settings.restore_at_login;
        drop(inner);
        self.system_proxy.enable(addr).map_err(|e| e.to_string())?;
        if at_login {
            self.restore_at_login()?;
        }
        Ok(())
    }

    /// Whether to put the system proxy back at the next sign-in after a power
    /// cut. The entry for that is only there while the proxy is on.
    pub fn set_restore_at_login(&self, on: bool) -> Result<(), String> {
        self.check_saving()?;
        if !on {
            let forgotten = self.system_proxy.forget_login();
            forgotten.map_err(|e| e.to_string())?;
        } else if self.is_system_proxy() {
            self.restore_at_login()?;
        }
        self.lock().settings.restore_at_login = on;
        self.save()
    }

    fn restore_at_login(&self) -> Result<(), String> {
        add_login(&self.system_proxy, &self.dir).map_err(|error| {
            format!("the system proxy works, but would stay on after a power cut: {error}")
        })
    }
}

/// Where the proxy was the last time.
fn last_addr(settings: &Settings) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, settings.port))
}

fn add_login(proxy: &SystemProxy, dir: &Path) -> std::io::Result<()> {
    // It runs in another folder.
    let dir = std::path::absolute(dir)?;
    proxy.restore_at_login(&[LOGIN_ARG.as_ref(), dir.as_os_str()])
}

/// Put the system proxy back after a power cut. The settings of the system may
/// not be ready at once.
pub fn restore_after_login(dir: &Path) -> Result<(), Box<dyn Error>> {
    const TRIES: usize = 10;
    let proxy = SystemProxy::new(dir);
    let last = last_addr(&Settings::read(dir).unwrap_or_default());
    let mut tries = 1;
    loop {
        match proxy.restore_from(last) {
            Ok(()) => return Ok(()),
            Err(_) if tries < TRIES => tries += 1,
            Err(error) => {
                // Windows has forgotten it by now.
                add_login(&proxy, dir)?;
                return Err(error.into());
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn set_process(store: &Store, rejections: &Rejections, client: ClientId, process: Process) {
    rejections.name_client(client, process.name.clone());
    let info = ClientInfo {
        name: process.name,
        pid: process.pid,
        path: process.path,
    };
    store.set_client(client, info);
}

fn append(dir: &Path, action: &Action) -> std::io::Result<()> {
    let path = dir.join(LOG_FILE);
    if fs::metadata(&path).is_ok_and(|file| file.len() > MAX_LOG) {
        fs::rename(&path, dir.join("ai-log.old.jsonl"))?;
    }
    let mut line = serde_json::to_vec(action)?;
    line.push(b'\n');
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(&line)
}

impl From<&RejectedHost> for Rejection {
    fn from(rejected: &RejectedHost) -> Self {
        Self {
            host: rejected.host.clone(),
            app: rejected.app.clone(),
        }
    }
}

impl From<&Rejection> for RejectedHost {
    fn from(rejection: &Rejection) -> Self {
        Self {
            host: rejection.host.clone(),
            app: rejection.app.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_that_cannot_be_read_are_not_overwritten() {
        // One that cannot be opened, and one of a newer version.
        for is_newer in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("settings.json");
            let newer = r#"{"formatVersion":2,"port":"any"}"#;
            if is_newer {
                fs::write(&file, newer).unwrap();
            } else {
                fs::create_dir(&file).unwrap();
            }
            fs::create_dir(dir.path().join("client-certs")).unwrap();
            let certificate = dir.path().join("client-certs/1.pem");
            fs::write(&certificate, "old").unwrap();

            let session = Session::open(dir.path().to_owned()).unwrap();
            assert!(session.settings_problem().is_some());
            if !is_newer {
                // It can be written again later, when it is too late to read it.
                fs::remove_dir(&file).unwrap();
                fs::write(&file, newer).unwrap();
            }
            let hosts = vec!["a.example".to_owned()];
            assert!(session.set_bypass(hosts).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), newer);

            let pem = dir.path().join("me.pem");
            fs::write(
                &pem,
                format!("{}{}", session.ca.cert_pem(), session.ca.key_pem()),
            )
            .unwrap();
            let added = session.add_certificate(&pem, "", "*".to_owned());
            assert!(added.unwrap_err().contains("nothing can be saved"));
            assert_eq!(fs::read_to_string(&certificate).unwrap(), "old");
        }
    }

    /// As after a power cut.
    #[test]
    fn damaged_files_are_in_nobodys_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        // A port that no system proxy has, so that nothing is changed.
        let settings = Settings {
            port: 1,
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        fs::write(path("system-proxy.json"), [0; 300]).unwrap();
        fs::create_dir(path("client-certs")).unwrap();
        fs::write(path("client-certs/1.pem"), "from settings that are gone").unwrap();

        let session = Session::open(dir.path().to_owned()).unwrap();
        assert!(path("system-proxy.json.damaged").exists());
        session.set_system_proxy(false).unwrap();

        let pem = format!("{}{}", session.ca.cert_pem(), session.ca.key_pem());
        fs::write(path("me.pem"), pem).unwrap();
        let added = session.add_certificate(&path("me.pem"), "", "*".to_owned());
        added.unwrap();
        assert_eq!(session.settings().certificates[0].id, 2);
        let old = fs::read_to_string(path("client-certs/1.pem")).unwrap();
        assert_eq!(old, "from settings that are gone");
    }

    #[test]
    fn the_next_login_is_only_used_if_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let session = Session::open(dir.path().to_owned()).unwrap();
        assert!(!session.settings().restore_at_login);
        // The system proxy is off, so this changes nothing in the system.
        for on in [true, false] {
            session.set_restore_at_login(on).unwrap();
            assert_eq!(Settings::load(dir.path()).0.restore_at_login, on);
        }
        restore_after_login(dir.path()).unwrap();
    }

    #[tokio::test]
    async fn reverse_ports_do_not_lead_to_this_computer_by_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let session = Arc::new(Session::open(dir.path().to_owned()).unwrap());
        for lan in peekwire_platform::lan_addresses() {
            let target = format!("http://{}:4567", lan.address);
            let reverse = vec![peekwire_engine::Reverse { port: 4567, target }];
            let error = session.set_reverse(reverse).await.unwrap_err();
            assert!(error.contains("PeekWire itself"), "{error}");
        }
    }

    #[tokio::test]
    async fn without_its_password_the_other_proxy_is_still_used() {
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.upstream.enabled = true;
        settings.upstream.host = "127.0.0.1".to_owned();
        settings.upstream.port = other.local_addr().unwrap().port();
        settings.upstream.user = "me".to_owned();
        settings.save(dir.path()).unwrap();
        // Neither missing nor readable.
        fs::create_dir(dir.path().join("upstream-password")).unwrap();
        let wanted = Headless {
            port: 0,
            rules: RuleSet::default(),
            bypass: Vec::new(),
            reverse: Vec::new(),
            ai: AiSettings::default(),
        };
        let session = Arc::new(Session::headless(dir.path().to_owned(), wanted).unwrap());
        session.start_proxy().await;

        let mut client = std::net::TcpStream::connect(session.proxy_addr().unwrap()).unwrap();
        let request = "GET http://peekwire.test/x HTTP/1.1\r\nHost: peekwire.test\r\n\r\n";
        client.write_all(request.as_bytes()).unwrap();
        let asked = tokio::task::spawn_blocking(move || {
            other.set_nonblocking(true).unwrap();
            let since = std::time::Instant::now();
            while since.elapsed().as_secs() < 20 {
                if let Ok((asked, _)) = other.accept() {
                    asked.set_nonblocking(false).unwrap();
                    let mut line = String::new();
                    std::io::BufRead::read_line(&mut std::io::BufReader::new(asked), &mut line)
                        .unwrap();
                    return line;
                }
                thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("the other proxy was passed by");
        });
        assert!(asked.await.unwrap().contains("peekwire.test"));
    }
}
