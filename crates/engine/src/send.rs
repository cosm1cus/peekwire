use std::{
    collections::HashMap,
    fmt::Display,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use bytes::Bytes;
use rama::{
    ServiceInput,
    extensions::{Extension, ExtensionsRef},
    graceful::WeakScope,
    http::{
        Body, HeaderName, HeaderValue, Method, Request, Response,
        body::util::BodyExt,
        core::client::conn::{http1, http2},
    },
    net::{
        address::{ProxyAddress, ProxyProtocol},
        client::EstablishedProxyRoute,
    },
};
use rustls::{
    ClientConfig, RootCertStore,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
    time::timeout,
};
use tokio_rustls::TlsConnector;

use crate::{
    ca::CertAuthority,
    event::{ClientId, Header},
};

/// For everything, including the last byte of the response.
const TIME_LIMIT: Duration = Duration::from_secs(300);
const MAX_CONNECT_REPLY: usize = 16 * 1024;

/// Describe the connection, not the request. HTTP/2 forbids them, and the
/// lengths are worked out again, because the body may have been changed.
const LEFT_OUT: [&str; 7] = [
    "connection",
    "content-length",
    "keep-alive",
    "proxy-connection",
    "te",
    "transfer-encoding",
    "upgrade",
];

/// A request made by the user instead of an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingRequest {
    pub method: String,
    /// Absolute, starting with `http://` or `https://`.
    pub url: String,
    pub headers: Vec<Header>,
    pub body: Bytes,
    /// Do not offer HTTP/2, which would change the case of the headers.
    pub http1_only: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("{0}")]
    Invalid(String),
    #[error("the request was not sent: {0}")]
    Failed(String),
}

impl SendError {
    fn failed(error: impl Display) -> Self {
        Self::Failed(error.to_string())
    }
}

/// Set on connections made by a [`Sender`].
#[derive(Debug, Clone, Copy, Extension)]
pub(crate) struct Own;

/// The local addresses of our own connections, before the proxy accepts them.
#[derive(Debug, Clone, Default)]
pub(crate) struct OwnConnections(Arc<Mutex<HashMap<SocketAddr, ClientId>>>);

impl OwnConnections {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SocketAddr, ClientId>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn take(&self, addr: SocketAddr) -> Option<ClientId> {
        self.lock().remove(&addr)
    }
}

/// Sends requests through the running proxy, so that they are treated and
/// recorded like those of any application.
#[derive(Clone)]
pub struct Sender {
    pub(crate) proxy: SocketAddr,
    pub(crate) ca: Arc<CertAuthority>,
    pub(crate) own: OwnConnections,
    pub(crate) scope: WeakScope,
}

struct Url<'a> {
    secure: bool,
    /// The host, with a port if one was written.
    authority: &'a str,
    host: &'a str,
    port: u16,
    path: String,
}

impl<'a> Url<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let rest = rest.split('#').next()?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
            _ => (authority, if secure { 443 } else { 80 }),
        };
        let unusual = |c: char| c.is_whitespace() || c.is_control() || !c.is_ascii();
        if host.is_empty() || url.contains(unusual) || authority.contains('@') {
            return None;
        }
        Some(Self {
            secure,
            authority,
            host,
            port,
            path: if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/{path}")
            },
        })
    }
}

impl Sender {
    /// Check a request and prepare to send it. Nothing is sent before
    /// [`Sending::run`].
    pub fn prepare(&self, request: OutgoingRequest) -> Result<Sending, SendError> {
        let invalid = |what: &str| SendError::Invalid(what.to_owned());
        let url = Url::parse(&request.url)
            .ok_or_else(|| invalid("the address must look like https://example.com/path"))?;
        if Method::from_bytes(request.method.as_bytes()).is_err() || request.method == "CONNECT" {
            return Err(invalid("this method cannot be sent"));
        }
        ServerName::try_from(url.host.trim_matches(['[', ']']))
            .map_err(|_| invalid("this is not a valid host name"))?;
        for header in &request.headers {
            if HeaderName::from_bytes(header.name.as_bytes()).is_err()
                || HeaderValue::from_bytes(&header.value).is_err()
            {
                return Err(SendError::Invalid(format!(
                    "the header {:?} is not valid",
                    header.name
                )));
            }
        }
        Ok(Sending {
            sender: self.clone(),
            client: ClientId::next(),
            request,
        })
    }
}

/// A request that is ready to go.
pub struct Sending {
    sender: Sender,
    client: ClientId,
    request: OutgoingRequest,
}

impl Sending {
    /// Everything recorded for this request carries this identity.
    pub fn client(&self) -> ClientId {
        self.client
    }

    /// Send the request and wait for the end of the response. What happened,
    /// including failures to connect, is reported to the recorder.
    pub async fn run(self) -> Result<(), SendError> {
        timeout(TIME_LIMIT, self.exchange())
            .await
            .map_err(|_| SendError::Failed("it took longer than five minutes".to_owned()))?
    }

    async fn exchange(self) -> Result<(), SendError> {
        let request = &self.request;
        let url = Url::parse(&request.url).expect("was checked before");
        let mut stream = self.connect().await?;
        if !url.secure {
            let request = build(request, &url, Form::Absolute)?;
            // Without this, only the path would be sent.
            let proxy = ProxyAddress {
                address: self.sender.proxy.into(),
                credential: None,
                protocol: ProxyProtocol::HTTP,
            };
            request
                .extensions()
                .insert(EstablishedProxyRoute::Forward(proxy));
            return self.over_http1(stream, request).await;
        }
        open_tunnel(&mut stream, &url).await?;
        let stream = self.encrypt(stream, &url).await?;
        if stream.get_ref().1.alpn_protocol() == Some(b"h2") {
            let request = build(request, &url, Form::Http2)?;
            let (mut client, connection) =
                http2::handshake(self.sender.scope.clone(), ServiceInput::new(stream))
                    .await
                    .map_err(SendError::failed)?;
            let connection = tokio::spawn(connection);
            let result = drain(client.send_request(request).await).await;
            connection.abort();
            result
        } else {
            let request = build(request, &url, Form::Origin)?;
            self.over_http1(stream, request).await
        }
    }

    async fn connect(&self) -> Result<TcpStream, SendError> {
        let socket = TcpSocket::new_v4().map_err(SendError::failed)?;
        // Knowing our address first lets the proxy recognise the connection.
        socket
            .bind((Ipv4Addr::LOCALHOST, 0).into())
            .map_err(SendError::failed)?;
        let addr = socket.local_addr().map_err(SendError::failed)?;
        self.sender.own.lock().insert(addr, self.client);
        let connected = socket.connect(self.sender.proxy).await;
        if connected.is_err() {
            self.sender.own.take(addr);
        }
        connected.map_err(SendError::failed)
    }

    async fn encrypt(
        &self,
        stream: TcpStream,
        url: &Url<'_>,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>, SendError> {
        let mut roots = RootCertStore::empty();
        let root = CertificateDer::from_pem_slice(self.sender.ca.cert_pem().as_bytes());
        roots
            .add(root.map_err(SendError::failed)?)
            .map_err(SendError::failed)?;
        let mut config =
            ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(SendError::failed)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        if !self.request.http1_only {
            config.alpn_protocols.insert(0, b"h2".to_vec());
        }
        let name = ServerName::try_from(url.host.trim_matches(['[', ']']).to_owned())
            .map_err(SendError::failed)?;
        TlsConnector::from(Arc::new(config))
            .connect(name, stream)
            .await
            .map_err(SendError::failed)
    }

    async fn over_http1<T>(&self, stream: T, request: Request) -> Result<(), SendError>
    where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (mut client, connection) = http1::handshake(ServiceInput::new(stream))
            .await
            .map_err(SendError::failed)?;
        let connection = tokio::spawn(connection);
        let result = drain(client.send_request(request).await).await;
        connection.abort();
        result
    }
}

async fn open_tunnel(stream: &mut TcpStream, url: &Url<'_>) -> Result<(), SendError> {
    let target = format!("{}:{}", url.host, url.port);
    let connect = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    stream
        .write_all(connect.as_bytes())
        .await
        .map_err(SendError::failed)?;
    let mut reply = Vec::new();
    // Byte by byte, because what follows belongs to TLS.
    while !reply.ends_with(b"\r\n\r\n") {
        if reply.len() > MAX_CONNECT_REPLY {
            return Err(SendError::failed("the proxy sent an unexpected reply"));
        }
        reply.push(stream.read_u8().await.map_err(SendError::failed)?);
    }
    if reply.starts_with(b"HTTP/1.1 200") {
        Ok(())
    } else {
        Err(SendError::failed("the server could not be reached"))
    }
}

/// How the target is written.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// To a server over HTTP/1.
    Origin,
    /// To a proxy over HTTP/1.
    Absolute,
    Http2,
}

fn build(request: &OutgoingRequest, url: &Url<'_>, form: Form) -> Result<Request, SendError> {
    let target = match form {
        Form::Origin => url.path.clone(),
        Form::Absolute => format!("http://{}{}", url.authority, url.path),
        Form::Http2 => format!("https://{}{}", url.authority, url.path),
    };
    let mut builder = Request::builder()
        .method(request.method.as_str())
        .uri(target);
    let is_host = |h: &Header| h.name.eq_ignore_ascii_case("host");
    if form != Form::Http2 && !request.headers.iter().any(is_host) {
        builder = builder.header("Host", url.authority);
    }
    for header in &request.headers {
        let name = header.name.to_ascii_lowercase();
        if LEFT_OUT.contains(&name.as_str()) || (form == Form::Http2 && name == "host") {
            continue;
        }
        let name = HeaderName::from_bytes(header.name.as_bytes()).map_err(SendError::failed)?;
        let value = HeaderValue::from_bytes(&header.value).map_err(SendError::failed)?;
        builder = builder.header(name, value);
    }
    let body = if request.body.is_empty() {
        Body::empty()
    } else {
        Body::from(request.body.clone())
    };
    builder.body(body).map_err(SendError::failed)
}

/// Read the response to its end. The proxy has recorded it on the way.
async fn drain<B, E>(response: Result<Response<B>, E>) -> Result<(), SendError>
where
    B: rama::http::body::StreamingBody<Error: Display> + Unpin,
    E: Display,
{
    let mut body = response.map_err(SendError::failed)?.into_body();
    while let Some(frame) = body.frame().await {
        frame.map_err(SendError::failed)?;
    }
    Ok(())
}

/// Whether a connection was made by a [`Sender`].
pub(crate) fn is_own(stream: &impl ExtensionsRef) -> bool {
    stream.extensions().get_ref::<Own>().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let parse = |url| {
            let url: Url = Url::parse(url)?;
            Some((url.secure, url.host.to_owned(), url.port, url.path))
        };
        let expect = |secure, host: &str, port, path: &str| {
            Some((secure, host.to_owned(), port, path.to_owned()))
        };
        assert_eq!(parse("https://a.b"), expect(true, "a.b", 443, "/"));
        assert_eq!(parse("HTTP://a:8?x#y"), expect(false, "a", 8, "/?x"));
        assert_eq!(
            parse("https://[::1]:8443/p?q=a:b"),
            expect(true, "[::1]", 8443, "/p?q=a:b")
        );
        for bad in [
            "a.b/c",
            "ftp://a",
            "https://",
            "https://a:x/",
            "https://a/b c",
            "https://a/b\r\nX: y",
            "https://user:pass@a/",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
