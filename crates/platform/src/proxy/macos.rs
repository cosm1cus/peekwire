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
    let ip = addr.ip().to_string();
    settings.0.iter().any(|service| {
        [&service.http, &service.https]
            .iter()
            .any(|e| e.enabled && e.host == ip && e.port == addr.port())
    })
}

pub(super) fn read() -> Result<Settings, PlatformError> {
    services(&run(TOOL, &["-listallnetworkservices"])?)
        .map(|name| {
            let get = |option| run(TOOL, &[option, name]);
            Ok(Service {
                name: name.to_owned(),
                http: endpoint(&get("-getwebproxy")?),
                https: endpoint(&get("-getsecurewebproxy")?),
                auto_config: field(&get("-getautoproxyurl")?, "Enabled") == "Yes",
                auto_discovery: field(&get("-getproxyautodiscovery")?, "Auto Proxy Discovery")
                    == "On",
                bypass: domains(&get("-getproxybypassdomains")?),
            })
        })
        .collect::<Result<_, _>>()
        .map(Settings)
}

pub(super) fn apply(settings: &Settings) -> Result<(), PlatformError> {
    let current = read()?;
    for service in &settings.0 {
        // A service may have been removed since the settings were saved.
        let Some(now) = current.0.iter().find(|s| s.name == service.name) else {
            continue;
        };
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
    }
    Ok(())
}

fn services(list: &str) -> impl Iterator<Item = &str> {
    // The first line explains that an asterisk marks disabled services.
    list.lines()
        .skip(1)
        .filter(|name| !name.is_empty() && !name.starts_with('*'))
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
