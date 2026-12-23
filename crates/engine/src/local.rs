use std::{net::SocketAddr, sync::Arc};

use peekwire_core::Url;
use rama::{
    Layer, Service,
    extensions::{Extensions, ExtensionsRef},
    http::{
        Body, HeaderMap, HeaderValue, Request, Response, StatusCode,
        header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, USER_AGENT},
    },
    net::stream::SocketInfo,
};

use crate::{
    ca::CertAuthority,
    capture::Intercepted,
    devices::{Devices, Peer, name_of},
};

/// Leads to our own pages from every device that uses the proxy. The ending
/// is reserved for private use, so nobody else can have this name.
pub(crate) const OUR_HOST: &str = "peekwire.internal";

/// Where iPhones and computers get the certificate.
const CERT_PATH: &str = "/peekwire-ca.pem";
/// The same as a file to save. Android installs it only from its settings.
const CERT_FILE_PATH: &str = "/peekwire-ca.crt";

/// Where the application reached us.
pub(crate) fn local_addr(extensions: &Extensions) -> Option<SocketAddr> {
    let addr = SocketInfo::ingress(extensions)?.local_addr()?;
    let addr: SocketAddr = addr.into();
    Some(SocketAddr::new(addr.ip().to_canonical(), addr.port()))
}

/// Whether a request that arrived outside of tunnels wants our own pages.
/// Passing it on would send it back here without end.
pub(crate) fn is_for_proxy(req: &Request) -> bool {
    let uri = req.uri().to_string();
    // Requests to be passed on carry a full URL.
    if uri.starts_with('/') {
        return true;
    }
    let Some(url) = Url::parse(&uri).filter(|url| !url.secure) else {
        return false;
    };
    let host = url.host.trim_matches(['[', ']']);
    host.eq_ignore_ascii_case(OUR_HOST)
        || local_addr(req.extensions()).is_some_and(|own| {
            url.port == own.port()
                && (host.eq_ignore_ascii_case("localhost")
                    || host.parse() == Ok(own.ip())
                    || own.ip().is_loopback() && host == "127.0.0.1")
        })
}

/// Whether a request inside a tunnel wants our own pages.
fn is_for_our_host(req: &Request) -> bool {
    let uri = req.uri().to_string();
    let host = match Url::parse(&uri) {
        Some(url) => Some(url.host.to_owned()),
        None => text(req.headers(), "host").map(str::to_owned),
    };
    host.is_some_and(|host| {
        let name = host.split(':').next().unwrap_or_default();
        name.eq_ignore_ascii_case(OUR_HOST)
    })
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// Answers requests meant for the proxy itself.
#[derive(Clone)]
pub(crate) struct LocalPageLayer {
    pub(crate) ca: Arc<CertAuthority>,
    pub(crate) devices: Arc<Devices>,
    /// Only requests for [`OUR_HOST`] are ours.
    pub(crate) in_tunnel: bool,
}

impl<S> Layer<S> for LocalPageLayer {
    type Service = LocalPage<S>;

    fn layer(&self, inner: S) -> Self::Service {
        LocalPage {
            shared: self.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub(crate) struct LocalPage<S> {
    shared: LocalPageLayer,
    inner: S,
}

impl<S: Service<Request, Output = Response>> Service<Request> for LocalPage<S> {
    type Output = Response;
    type Error = S::Error;

    async fn serve(&self, req: Request) -> Result<Response, S::Error> {
        let is_ours = if self.shared.in_tunnel {
            is_for_our_host(&req)
        } else {
            is_for_proxy(&req)
        };
        if is_ours {
            Ok(self.shared.answer(&req))
        } else {
            self.inner.serve(req).await
        }
    }
}

impl LocalPageLayer {
    fn answer(&self, req: &Request) -> Response {
        let uri = req.uri().to_string();
        let path = Url::parse(&uri).map_or(uri.clone(), |url| url.path);
        let path = path.split('?').next().unwrap_or_default();
        let (status, kind, body) = match path {
            CERT_PATH | CERT_FILE_PATH => (
                StatusCode::OK,
                "application/x-x509-ca-cert",
                self.ca.cert_pem().to_owned(),
            ),
            _ if path == "/" || path.strip_prefix('/') == Some(&self.devices.key()) => (
                StatusCode::OK,
                "text/html; charset=utf-8",
                self.page(req, &path[1..]),
            ),
            _ => (StatusCode::NOT_FOUND, "text/plain", "Not found".to_owned()),
        };
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = status;
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if path == CERT_FILE_PATH {
            let file = HeaderValue::from_static("attachment; filename=\"peekwire-ca.crt\"");
            headers.insert(CONTENT_DISPOSITION, file);
        }
        response
    }

    fn page(&self, req: &Request, key: &str) -> String {
        let peer = Peer::from(req.extensions());
        let secure = req.extensions().get_ref::<Intercepted>().is_some();
        let agent = req.headers().get(USER_AGENT);
        let agent = agent.and_then(|a| a.to_str().ok()).unwrap_or_default();
        self.devices.visited(peer, key, agent, secure);
        let content = if secure {
            WORKS.to_owned()
        } else if peer.local {
            COMPUTER.to_owned()
        } else {
            let (server, port) = match local_addr(req.extensions()) {
                Some(addr) => (addr.ip().to_string(), addr.port().to_string()),
                None => ("?".to_owned(), "?".to_owned()),
            };
            let state = if self.devices.is_allowed(peer) {
                ALLOWED
            } else {
                STRANGER
            };
            let steps = match name_of(agent) {
                Some("iPhone" | "iPad") => IPHONE.to_owned(),
                Some("Android") => ANDROID.to_owned(),
                _ => format!("<h2>iPhone and iPad</h2>{IPHONE}<h2>Android</h2>{ANDROID}"),
            };
            let steps = steps.replace("{server}", &server).replace("{port}", &port);
            format!("{state}{steps}{AFTER}")
        };
        format!("{HEAD}{content}")
    }
}

const HEAD: &str = "<!doctype html><html lang=en><meta charset=utf-8>\
<meta name=viewport content='width=device-width'><title>PeekWire</title><style>\
:root{color-scheme:light dark;font:17px/1.5 system-ui,sans-serif}\
body{max-width:34em;margin:auto;padding:1em}h1{font-size:1.4em}h2{font-size:1.15em;margin-top:2em}\
li{margin:.6em 0}.state{padding:.7em 1em;border-radius:.6em}\
.good{background:#1a7f3726}.bad{background:#bf870033}\
code{font-size:1.1em;font-weight:600;user-select:all;-webkit-user-select:all}\
.button{display:inline-block;padding:.6em 1.1em;border-radius:.6em;background:#0a66c2;color:#fff;text-decoration:none}\
</style>";

const COMPUTER: &str = "<h1>PeekWire is running</h1>\
<p><a href=/peekwire-ca.pem>Download the root certificate</a></p>";

const WORKS: &str = "<h1>Everything works</h1>\
<p class='state good'>This device uses PeekWire and accepts its certificate. \
Its traffic appears in the PeekWire window.</p>\
<p>When you are done, turn the proxy off in the Wi-Fi settings of this device. \
Otherwise it has no internet while PeekWire is closed.</p>";

const ALLOWED: &str = "<h1>Connect to PeekWire</h1>\
<p class='state good'>This device may use PeekWire. Three steps are left.</p>";

const STRANGER: &str = "<h1>Connect to PeekWire</h1>\
<p class='state bad'>This device may not use PeekWire yet. Open Phones in PeekWire on the computer, \
and allow it there or scan the code.</p>";

const IPHONE: &str = "<ol>\
<li><b>Proxy.</b> Open Settings, Wi-Fi, and tap ⓘ next to your network. Tap Configure Proxy, Manual. \
Server <code>{server}</code>, port <code>{port}</code>. Tap Save.\
<li><b>Certificate.</b> In Safari, tap <a class=button href=/peekwire-ca.pem>Get the certificate</a> and Allow. \
Then open Settings, tap Profile Downloaded, and Install.\
<li><b>Trust it.</b> Open Settings, General, About, Certificate Trust Settings, \
and turn on PeekWire Local CA.</ol>";

const ANDROID: &str = "<ol>\
<li><b>Proxy.</b> It belongs to your Wi-Fi network, and is not under VPN.<br>\
Samsung: Settings, Connections, Wi-Fi, ⚙ next to your network, View more (or Advanced), Proxy, Manual.<br>\
Other phones: Settings, Network &amp; internet, Internet, ⚙ next to your network, ✎, Advanced options, Proxy, Manual.<br>\
Hostname <code>{server}</code>, port <code>{port}</code>. Tap Save.\
<li><b>Certificate.</b> Tap <a class=button href=/peekwire-ca.crt>Get the certificate</a> to save the file.\
<li><b>Install it.</b> Android calls it a CA certificate, not a VPN or Wi-Fi certificate.<br>\
Samsung: Settings, Security and privacy, More security settings, Install from phone storage, CA certificate.<br>\
Other phones: search for “CA certificate” in Settings.<br>\
Tap Install anyway and choose <b>peekwire-ca.crt</b>.</ol>\
<p>The names differ a little between phones. If the phone says that this Wi-Fi has no internet, \
turn mobile data off for now. Otherwise its traffic takes that way.</p>\
<p>Browsers accept it at once. Other apps do so only if their developer allows certificates that you installed.</p>";

const AFTER: &str =
    "<p><a class=button href=https://peekwire.internal/>Check the connection</a></p>";
