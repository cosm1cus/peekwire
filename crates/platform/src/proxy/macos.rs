//! The proxy settings of every network service, through `networksetup`.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::{PlatformError, run};

const TOOL: &str = "/usr/sbin/networksetup";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Settings(Vec<Service>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Service {
    name: String,
    /// Switched off in the system settings, but it keeps its proxy until it is
    /// switched on again.
    #[serde(skip)]
    is_inactive: bool,
    http: Endpoint,
    https: Endpoint,
    auto_config: bool,
    auto_discovery: bool,
    bypass: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct Endpoint {
    enabled: bool,
    host: String,
    port: u16,
}

pub(super) fn ours(previous: &Settings, addr: SocketAddr) -> Settings {
    let endpoint = Endpoint {
        enabled: true,
        host: addr.ip().to_string(),
        port: addr.port(),
    };
    Settings(
        previous
            .0
            .iter()
            .map(|service| Service {
                name: service.name.clone(),
                is_inactive: service.is_inactive,
                http: endpoint.clone(),
                https: endpoint.clone(),
                auto_config: false,
                auto_discovery: false,
                bypass: Vec::new(),
            })
            .collect(),
    )
}

pub(super) fn uses(settings: &Settings, addr: SocketAddr) -> bool {
    settings.0.iter().any(|service| {
        [&service.http, &service.https]
            .iter()
            .any(|endpoint| is_at(endpoint, addr))
    })
}

fn is_at(endpoint: &Endpoint, addr: SocketAddr) -> bool {
    endpoint.enabled && endpoint.host == addr.ip().to_string() && endpoint.port == addr.port()
}

/// These settings, but switched off where they lead to `addr`.
pub(super) fn without(settings: &Settings, addr: SocketAddr) -> Settings {
    let mut settings = settings.clone();
    for service in &mut settings.0 {
        for endpoint in [&mut service.http, &mut service.https] {
            if is_at(endpoint, addr) {
                endpoint.enabled = false;
            }
        }
    }
    settings
}

pub(super) fn read() -> Result<Settings, PlatformError> {
    services(&run(TOOL, &["-listallnetworkservices"])?)
        .map(|(name, is_inactive)| read_service(name, is_inactive))
        // One that is not in use must not be in the way of the others.
        .filter(|service| !matches!(service, Err((_, true))))
        .map(|service| service.map_err(|(error, _)| error))
        .collect::<Result<_, _>>()
        .map(Settings)
}

fn read_service(name: &str, is_inactive: bool) -> Result<Service, (PlatformError, bool)> {
    let get = |option| run(TOOL, &[option, name]).map_err(|error| (error, is_inactive));
    Ok(Service {
        name: name.to_owned(),
        is_inactive,
        http: endpoint(&get("-getwebproxy")?),
        https: endpoint(&get("-getsecurewebproxy")?),
        auto_config: field(&get("-getautoproxyurl")?, "Enabled") == "Yes",
        auto_discovery: field(&get("-getproxyautodiscovery")?, "Auto Proxy Discovery") == "On",
        bypass: domains(&get("-getproxybypassdomains")?),
    })
}

pub(super) fn apply(settings: &Settings) -> Result<(), PlatformError> {
    let current = read()?;
    for service in &settings.0 {
        // A service may have been removed since the settings were saved.
        let Some(now) = current.0.iter().find(|s| s.name == service.name) else {
            continue;
        };
        let applied = apply_service(now, service);
        if !now.is_inactive {
            applied?;
        }
    }
    Ok(())
}

fn apply_service(now: &Service, service: &Service) -> Result<(), PlatformError> {
    let name = service.name.as_str();
    let state = |on| if on { "on" } else { "off" };
    for (now, wanted, set, set_state) in [
        (
            &now.http,
            &service.http,
            "-setwebproxy",
            "-setwebproxystate",
        ),
        (
            &now.https,
            &service.https,
            "-setsecurewebproxy",
            "-setsecurewebproxystate",
        ),
    ] {
        if now == wanted {
            continue;
        }
        if !wanted.host.is_empty() {
            run(TOOL, &[set, name, &wanted.host, &wanted.port.to_string()])?;
        }
        run(TOOL, &[set_state, name, state(wanted.enabled)])?;
    }
    if now.auto_config != service.auto_config {
        run(
            TOOL,
            &["-setautoproxystate", name, state(service.auto_config)],
        )?;
    }
    if now.auto_discovery != service.auto_discovery {
        run(
            TOOL,
            &[
                "-setproxyautodiscovery",
                name,
                state(service.auto_discovery),
            ],
        )?;
    }
    if now.bypass != service.bypass {
        let mut args = vec!["-setproxybypassdomains", name];
        args.extend(service.bypass.iter().map(String::as_str));
        if service.bypass.is_empty() {
            // The word the tool takes for an empty list.
            args.push("Empty");
        }
        run(TOOL, &args)?;
    }
    Ok(())
}

/// The name of each service, and whether it is inactive.
fn services(list: &str) -> impl Iterator<Item = (&str, bool)> {
    // The first line explains that an asterisk marks disabled services.
    list.lines()
        .skip(1)
        .filter(|name| !name.is_empty())
        .map(|name| match name.strip_prefix('*') {
            Some(name) => (name, true),
            None => (name, false),
        })
}

fn field<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim() == name)
        .map_or("", |(_, value)| value.trim())
}

fn endpoint(text: &str) -> Endpoint {
    Endpoint {
        enabled: field(text, "Enabled") == "Yes",
        host: field(text, "Server").to_owned(),
        port: field(text, "Port").parse().unwrap_or(0),
    }
}

fn domains(text: &str) -> Vec<String> {
    // An empty list is reported as a sentence, and domains have no spaces.
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains(' '))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_services_are_listed_too() {
        let list =
            "An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Ethernet\n";
        let found: Vec<_> = services(list).collect();
        assert_eq!(found, [("Wi-Fi", false), ("Ethernet", true)]);
    }

    #[test]
    fn only_our_own_proxy_is_switched_off() {
        let addr: SocketAddr = "127.0.0.1:9090".parse().unwrap();
        let other = "127.0.0.1:8888".parse().unwrap();
        let before = Settings(vec![Service {
            name: "Wi-Fi".to_owned(),
            is_inactive: false,
            http: Endpoint::default(),
            https: Endpoint::default(),
            auto_config: true,
            auto_discovery: false,
            bypass: vec!["*.local".to_owned()],
        }]);
        let mut on = ours(&before, addr);
        on.0.extend(ours(&before, other).0);
        assert_eq!(without(&on, "127.0.0.1:1".parse().unwrap()), on);
        let off = without(&on, addr);
        assert!(!uses(&off, addr) && uses(&off, other));
    }
}
