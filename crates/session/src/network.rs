//! What lies between the proxy and other machines: another proxy, ports that
//! stand in for servers, client certificates, message schemas, and phones.

use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
};

use peekwire_core::Url;
use peekwire_engine::{ClientIdentity, Device, Reverse, UpstreamProxy};
use peekwire_platform::{LanAddress, lan_addresses, load_secret, read_certificate, save_secret};
use peekwire_protocols::Schemas;

use super::Session;
use crate::settings::{CertificateSettings, Settings, UpstreamSettings};

const PASSWORD_FILE: &str = "upstream-password";
const CERTIFICATES: &str = "client-certs";

fn pem_file(id: u64) -> String {
    format!("{id}.pem")
}

impl Session {
    /// Bring the engine in line with the settings, at the start.
    pub(super) fn apply_network(&self) {
        let settings = self.settings();
        // Without the password, the other proxy tells what is wrong.
        let _ = self.apply_upstream(&settings);
        self.apply_certificates(&settings);
        self.schemas.set(Schemas::load(&settings.schemas));
    }

    pub fn has_upstream_password(&self) -> bool {
        matches!(load_secret(&self.dir, PASSWORD_FILE), Ok(Some(_)))
    }

    fn apply_upstream(&self, settings: &Settings) -> Result<(), String> {
        let wanted = &settings.upstream;
        // Never the old one: traffic would go where the user does not expect it.
        self.upstream.set(None);
        if !wanted.enabled {
            return Ok(());
        }
        check_upstream(settings)?;
        let (password, result) = match load_secret(&self.dir, PASSWORD_FILE) {
            Ok(password) => (password.unwrap_or_default(), Ok(())),
            Err(e) => {
                let error = format!("cannot read the password of the other proxy: {e}");
                (String::new(), Err(error))
            }
        };
        let login = Some(wanted.user.clone()).filter(|user| !user.is_empty());
        // Even without the password: being refused is better than going past it.
        self.upstream.set(Some(UpstreamProxy {
            kind: wanted.kind.into(),
            host: wanted.host.clone(),
            port: wanted.port,
            login: login.map(|user| (user, password)),
            direct: wanted.direct.clone(),
        }));
        result
    }

    /// Send everything through another proxy, or not. A `password` of `None`
    /// keeps the old one.
    pub fn set_upstream(
        &self,
        mut wanted: UpstreamSettings,
        password: Option<String>,
    ) -> Result<(), String> {
        for text in [&mut wanted.host, &mut wanted.user] {
            *text = text.trim().to_owned();
        }
        let mut settings = self.settings();
        settings.upstream = wanted.clone();
        if wanted.enabled {
            check_upstream(&settings)?;
        }
        if let Some(password) = password {
            self.check_saving()?;
            let password = Some(password.as_str()).filter(|password| !password.is_empty());
            save_secret(&self.dir, PASSWORD_FILE, password)
                .map_err(|e| format!("cannot save the password: {e}"))?;
        }
        self.lock().settings.upstream = wanted;
        self.apply_upstream(&settings)?;
        self.save()
    }

    /// Use other ports in place of servers.
    pub async fn set_reverse(self: &Arc<Self>, reverse: Vec<Reverse>) -> Result<(), String> {
        let own = self.settings().port;
        for (i, one) in reverse.iter().enumerate() {
            one.check().map_err(|e| format!("{}: {e}", one.port))?;
            let is_used = reverse[..i].iter().any(|other| other.port == one.port);
            if is_used || one.port == own {
                return Err(format!("the port {} is used twice", one.port));
            }
            // The engine knows only the other names of this computer.
            let target = Url::parse(one.target.trim());
            let is_ours = |port| reverse.iter().any(|other| other.port == port);
            if target.is_some_and(|to| is_ours(to.port) && is_own_address(to.host)) {
                return Err(format!(
                    "{}: the server cannot be PeekWire itself",
                    one.port
                ));
            }
        }
        self.restart(|settings| settings.reverse = reverse.iter().map(Into::into).collect())
            .await
    }

    /// For each port, why it does not work.
    pub fn reverse_errors(&self) -> Vec<Option<String>> {
        match &self.lock().proxy {
            Ok(proxy) => {
                let ports = proxy.reverse().iter();
                ports.map(|port| port.as_ref().err().cloned()).collect()
            }
            Err(_) => Vec::new(),
        }
    }

    fn identity(&self, certificate: &CertificateSettings) -> Result<ClientIdentity, String> {
        let pem = load_secret(&self.dir.join(CERTIFICATES), &pem_file(certificate.id))
            .map_err(|e| e.to_string())?
            .ok_or("its file is missing")?;
        ClientIdentity::from_pem(&certificate.hosts, &pem).map_err(|e| e.to_string())
    }

    fn apply_certificates(&self, settings: &Settings) {
        let certificates = settings.certificates.iter();
        let usable = certificates.filter_map(|certificate| self.identity(certificate).ok());
        self.identities.set(usable.collect());
    }

    /// Why a client certificate cannot be used.
    pub fn certificate_error(&self, certificate: &CertificateSettings) -> Option<String> {
        self.identity(certificate).err()
    }

    /// Show this certificate to servers that ask for one.
    pub fn add_certificate(
        &self,
        path: &Path,
        password: &str,
        hosts: String,
    ) -> Result<(), String> {
        let hosts = hosts.trim().to_owned();
        if hosts.is_empty() {
            return Err("enter the host that wants this certificate".to_owned());
        }
        self.check_saving()?;
        let pem = read_certificate(path, password).map_err(|e| e.to_string())?;
        ClientIdentity::from_pem(&hosts, &pem).map_err(|e| e.to_string())?;
        let folder = self.dir.join(CERTIFICATES);
        let id = {
            let inner = self.lock();
            let ids = inner.settings.certificates.iter().map(|c| c.id);
            let mut id = ids.max().unwrap_or(0) + 1;
            // Settings that were damaged leave files that nobody knows of.
            while folder.join(pem_file(id)).exists() {
                id += 1;
            }
            id
        };
        save_secret(&folder, &pem_file(id), Some(&pem))
            .map_err(|e| format!("cannot save the certificate: {e}"))?;
        let name = path.file_name().unwrap_or_default();
        self.lock().settings.certificates.push(CertificateSettings {
            id,
            name: name.to_string_lossy().into_owned(),
            hosts,
        });
        self.apply_certificates(&self.settings());
        self.save()
    }

    pub fn remove_certificate(&self, id: u64) -> Result<(), String> {
        self.lock().settings.certificates.retain(|c| c.id != id);
        self.apply_certificates(&self.settings());
        self.save()?;
        save_secret(&self.dir.join(CERTIFICATES), &pem_file(id), None)
            .map_err(|e| format!("cannot delete the certificate: {e}"))
    }

    /// Read the messages described in these files and folders. Reads all of
    /// them again, because they may have changed.
    pub fn set_schemas(&self, paths: Vec<PathBuf>) -> Result<(), String> {
        self.schemas.set(Schemas::load(&paths));
        self.lock().settings.schemas = paths;
        self.save()
    }

    /// Let other devices on the network reach the proxy, or not.
    pub async fn set_network(self: &Arc<Self>, on: bool) -> Result<(), String> {
        self.restart(|settings| settings.network = on).await
    }

    /// Addresses for phones, with the link that lets them in.
    pub fn phone_links(&self) -> Vec<(LanAddress, String)> {
        let Ok(proxy) = self.proxy_addr() else {
            return Vec::new();
        };
        let link = |lan: LanAddress| {
            let place = SocketAddr::new(lan.address.into(), proxy.port());
            let link = format!("http://{place}/{}", self.devices.key());
            (lan, link)
        };
        lan_addresses().into_iter().map(link).collect()
    }

    pub fn devices(&self) -> Vec<Device> {
        self.devices.list()
    }

    pub fn allow_device(&self, address: IpAddr) {
        self.devices.allow(address);
    }

    pub fn forget_device(&self, address: IpAddr) {
        self.devices.forget(address);
    }

    /// The name of another device, for its requests.
    pub(super) fn device_name(&self, address: IpAddr) -> Option<String> {
        let address = address.to_canonical();
        let device = self.devices.list();
        let device = device.into_iter().find(|d| d.address == address)?;
        let name = device.name.unwrap_or_else(|| "Device".to_owned());
        Some(format!("{name} ({address})"))
    }
}

pub(super) fn check_upstream(settings: &Settings) -> Result<(), String> {
    let UpstreamSettings { host, port, .. } = &settings.upstream;
    if host.is_empty() || *port == 0 || host.contains(['/', '@', ' ']) {
        return Err("enter the host and the port of the other proxy".to_owned());
    }
    let is_here = UpstreamProxy::is_this_computer(host) || is_own_address(host);
    if is_here && *port == settings.port {
        return Err("the other proxy cannot be PeekWire itself".to_owned());
    }
    Ok(())
}

/// Whether this is the address of this computer in its network.
fn is_own_address(host: &str) -> bool {
    host.parse().is_ok_and(|host: IpAddr| {
        let mut own = lan_addresses().into_iter();
        own.any(|lan| IpAddr::from(lan.address) == host)
    })
}
