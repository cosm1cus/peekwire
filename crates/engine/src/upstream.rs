use std::{
    io,
    net::IpAddr,
    sync::{Arc, PoisonError, RwLock},
};

use peekwire_core::wildcard;
use rama::{
    Layer, Service,
    extensions::{Extension, ExtensionsRef},
    http::{
        HeaderValue, Request,
        header::{PROXY_AUTHORIZATION, UPGRADE},
    },
    net::address::{ProxyAddress, ProxyProtocol},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_REPLY: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamKind {
    Http,
    Socks5,
}

/// Another proxy that everything is sent through.
#[derive(Clone, PartialEq, Eq)]
pub struct UpstreamProxy {
    pub kind: UpstreamKind,
    pub host: String,
    pub port: u16,
    /// Name and password.
    pub login: Option<(String, String)>,
    /// Host patterns that are reached without it. This computer always is.
    pub direct: Vec<String>,
}

/// The other proxy in use, if any. Can be changed while it is in use.
#[derive(Default)]
pub struct Upstream(RwLock<Option<Arc<UpstreamProxy>>>);

impl Upstream {
    /// From now on, new connections go through this proxy.
    pub fn set(&self, proxy: Option<UpstreamProxy>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = proxy.map(Arc::new);
    }

    pub(crate) fn for_host(&self, host: &str) -> Option<Arc<UpstreamProxy>> {
        let proxy = self.0.read().unwrap_or_else(PoisonError::into_inner);
        proxy.clone().filter(|proxy| !proxy.is_passed_by(host))
    }
}

/// Without the brackets around IPv6 addresses.
fn bare(host: &str) -> &str {
    host.trim_matches(['[', ']'])
}

pub(crate) fn is_this_computer(host: &str) -> bool {
    let host = bare(host).trim_end_matches('.').to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.to_canonical().is_loopback())
}

/// `host:port`, with brackets where they are needed.
fn place(host: &str, port: u16) -> String {
    let host = bare(host);
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

impl UpstreamProxy {
    /// Whether a host name always means the computer it is used on.
    pub fn is_this_computer(host: &str) -> bool {
        is_this_computer(host)
    }

    /// Its address, without the login.
    pub fn address(&self) -> String {
        place(&self.host, self.port)
    }

    fn is_passed_by(&self, host: &str) -> bool {
        let name = bare(host).trim_end_matches('.').to_ascii_lowercase();
        let mut direct = self.direct.iter().map(|p| p.trim().to_ascii_lowercase());
        is_this_computer(host) || direct.any(|p| wildcard(&p, &name).is_some())
    }

    fn authorization(&self) -> Option<String> {
        let (name, password) = self.login.as_ref()?;
        Some(format!(
            "Basic {}",
            base64(format!("{name}:{password}").as_bytes())
        ))
    }

    fn refused(&self, what: impl std::fmt::Display) -> io::Error {
        io::Error::other(format!("the proxy {} {what}", self.address()))
    }

    /// Ask it for a connection to a server. After that, `stream` leads there.
    pub(crate) async fn open<T>(&self, stream: &mut T, host: &str, port: u16) -> io::Result<()>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        match self.kind {
            UpstreamKind::Http => self.open_http(stream, host, port).await,
            UpstreamKind::Socks5 => self.open_socks5(stream, host, port).await,
        }
    }

    async fn open_http<T>(&self, stream: &mut T, host: &str, port: u16) -> io::Result<()>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let target = place(host, port);
        let login = self
            .authorization()
            .map(|value| format!("Proxy-Authorization: {value}\r\n"))
            .unwrap_or_default();
        let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{login}\r\n");
        stream.write_all(request.as_bytes()).await?;
        stream.flush().await?;
        let mut reply = Vec::new();
        // Byte by byte, because what follows comes from the server.
        while !reply.ends_with(b"\r\n\r\n") {
            if reply.len() > MAX_REPLY {
                return Err(self.refused("sent an unexpected reply"));
            }
            let byte = stream.read_u8().await;
            reply.push(byte.map_err(|_| self.refused("closed the connection"))?);
        }
        let reply = String::from_utf8_lossy(&reply);
        let line = reply.lines().next().unwrap_or_default();
        let (version, status) = line.split_once(' ').unwrap_or_default();
        if !version.starts_with("HTTP/1.") {
            return Err(self.refused("does not speak HTTP"));
        }
        if !status.starts_with('2') {
            return Err(self.refused(format_args!("answered {status}")));
        }
        Ok(())
    }

    async fn open_socks5<T>(&self, stream: &mut T, host: &str, port: u16) -> io::Result<()>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        const NO_LOGIN: u8 = 0;
        const LOGIN: u8 = 2;
        let greeting: &[u8] = match self.login {
            None => &[5, 1, NO_LOGIN],
            Some(_) => &[5, 2, NO_LOGIN, LOGIN],
        };
        stream.write_all(greeting).await?;
        stream.flush().await?;
        let mut choice = [0; 2];
        let read = stream.read_exact(&mut choice).await;
        read.map_err(|_| self.refused("closed the connection"))?;
        match (choice, &self.login) {
            ([5, NO_LOGIN], _) => {}
            ([5, LOGIN], Some((name, password))) => {
                let mut login = vec![1];
                for part in [name, password] {
                    let length = u8::try_from(part.len());
                    login.push(length.map_err(|_| self.refused("needs a shorter login"))?);
                    login.extend_from_slice(part.as_bytes());
                }
                stream.write_all(&login).await?;
                stream.flush().await?;
                let mut answer = [0; 2];
                stream.read_exact(&mut answer).await?;
                if answer[1] != 0 {
                    return Err(self.refused("did not accept the name and password"));
                }
            }
            ([5, _], _) => return Err(self.refused("wants a name and password")),
            _ => return Err(self.refused("does not speak SOCKS5")),
        }

        let mut request = vec![5, 1, 0];
        let host = bare(host);
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) => {
                request.push(1);
                request.extend(address.octets());
            }
            Ok(IpAddr::V6(address)) => {
                request.push(4);
                request.extend(address.octets());
            }
            Err(_) => {
                let length = u8::try_from(host.len()).map_err(io::Error::other)?;
                request.extend([3, length]);
                request.extend(host.as_bytes());
            }
        }
        request.extend(port.to_be_bytes());
        stream.write_all(&request).await?;
        stream.flush().await?;
        let mut head = [0; 4];
        let read = stream.read_exact(&mut head).await;
        read.map_err(|_| self.refused("closed the connection"))?;
        if head[1] != 0 {
            let reason = match head[1] {
                2 => "does not allow this connection",
                3 => "cannot reach the network of the server",
                4 => "cannot reach the server",
                5 => "reports that the server refused the connection",
                _ => "could not connect to the server",
            };
            return Err(self.refused(reason));
        }
        // The address it connects from, which nobody needs.
        let length = match head[3] {
            1 => 4,
            3 => stream.read_u8().await?.into(),
            4 => 16,
            _ => return Err(self.refused("sent an unexpected reply")),
        };
        let mut rest = vec![0; length + 2];
        stream.read_exact(&mut rest).await?;
        Ok(())
    }
}

fn base64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in data.chunks(3) {
        let bits = chunk
            .iter()
            .fold(0, |bits, byte| bits << 8 | usize::from(*byte));
        let bits = bits << (8 * (3 - chunk.len()));
        for place in 0..4 {
            text.push(if place <= chunk.len() {
                DIGITS[bits >> (18 - 6 * place) & 63].into()
            } else {
                '='
            });
        }
    }
    text
}

/// Put on requests that the other proxy gets as they are, without a tunnel.
#[derive(Clone, Extension)]
pub(crate) struct Handed(pub(crate) Arc<UpstreamProxy>);

impl std::fmt::Debug for Handed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Handed({})", self.0.address())
    }
}

impl Handed {
    /// How rama has to write the request.
    pub(crate) fn address(&self) -> Option<ProxyAddress> {
        Some(ProxyAddress {
            address: self.0.address().parse().ok()?,
            credential: None,
            protocol: ProxyProtocol::HTTP,
        })
    }
}

/// Hands requests without TLS to an HTTP proxy whole. Many allow tunnels only
/// to port 443.
#[derive(Clone)]
pub(crate) struct HandOver(pub(crate) Arc<Upstream>);

impl<S> Layer<S> for HandOver {
    type Service = HandingOver<S>;

    fn layer(&self, inner: S) -> Self::Service {
        HandingOver {
            upstream: self.0.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub(crate) struct HandingOver<S> {
    upstream: Arc<Upstream>,
    inner: S,
}

impl<S: Service<Request>> Service<Request> for HandingOver<S> {
    type Output = S::Output;
    type Error = S::Error;

    async fn serve(&self, mut req: Request) -> Result<S::Output, S::Error> {
        let url = req.uri().to_string();
        let host = peekwire_core::Url::parse(&url)
            .filter(|url| !url.secure)
            .map(|url| url.host.to_owned());
        // A WebSocket needs a tunnel.
        if let Some(host) = host.filter(|_| !req.headers().contains_key(UPGRADE))
            && let Some(proxy) = self.upstream.for_host(&host)
            && proxy.kind == UpstreamKind::Http
        {
            if let Some(value) = proxy.authorization()
                && let Ok(value) = HeaderValue::from_str(&value)
            {
                req.headers_mut().insert(PROXY_AUTHORIZATION, value);
            }
            req.extensions().insert(Handed(proxy));
        }
        self.inner.serve(req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_hosts_are_reached_directly() {
        let upstream = Upstream::default();
        assert!(upstream.for_host("example.com").is_none());
        upstream.set(Some(UpstreamProxy {
            kind: UpstreamKind::Http,
            host: "proxy.example".to_owned(),
            port: 3128,
            login: None,
            direct: vec!["*.Intern.example".to_owned(), "10.*".to_owned()],
        }));
        for (host, through) in [
            ("example.com", true),
            ("intern.example", true),
            ("db.intern.example", false),
            ("10.1.2.3", false),
            ("localhost", false),
            ("app.localhost", false),
            ("127.0.0.1", false),
            ("[::1]", false),
            ("[2001:db8::1]", true),
        ] {
            assert_eq!(upstream.for_host(host).is_some(), through, "{host}");
        }
    }

    #[test]
    fn logins_are_written_as_base64() {
        for (plain, encoded) in [
            ("", ""),
            ("a", "YQ=="),
            ("ab", "YWI="),
            ("abc", "YWJj"),
            ("Aladdin:open sesame", "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded);
        }
    }
}
