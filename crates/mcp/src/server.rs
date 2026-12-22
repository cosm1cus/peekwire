use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};

use http::{
    HeaderValue, Request, Response, StatusCode,
    header::{AUTHORIZATION, WWW_AUTHENTICATE},
};
use http_body_util::{Either, Full};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, task::JoinSet};

use crate::tools::Access;

const PATH: &str = "/mcp";
const MAX_REQUEST: usize = 1024 * 1024;

/// A running server. Dropping it stops it and ends all calls.
pub struct Server {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    /// The address for the settings of an AI client.
    pub fn url(&self) -> String {
        format!("http://{}{PATH}", self.addr)
    }

    /// Stop, and wait until the port is free again.
    pub async fn shutdown(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Listen on loopback only. Clients must send `token` as a bearer token.
pub async fn start(port: u16, token: String, access: Arc<Access>) -> io::Result<Server> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(MAX_REQUEST)
        // Web pages have no business here.
        .enforce_origin_validation();
    let tools = StreamableHttpService::new(
        move || Ok(access.tools()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let expected = Arc::new(format!("Bearer {token}"));
    let task = tokio::spawn(async move {
        // Ends with this task.
        let mut connections = JoinSet::new();
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                // Such as too many open files. Trying again at once would spin.
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            };
            while connections.try_join_next().is_some() {}
            let (tools, expected) = (tools.clone(), expected.clone());
            let service = service_fn(move |request: Request<Incoming>| {
                let (tools, expected) = (tools.clone(), expected.clone());
                async move {
                    if let Some(refusal) = refuse(&request, &expected) {
                        return Ok::<_, std::convert::Infallible>(refusal.map(Either::Left));
                    }
                    Ok(tools.handle(request).await.map(Either::Right))
                }
            });
            connections.spawn(async move {
                let _ = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    Ok(Server { addr, task })
}

fn refuse(
    request: &Request<Incoming>,
    expected: &str,
) -> Option<Response<Full<hyper::body::Bytes>>> {
    let sent = request.headers().get(AUTHORIZATION);
    let sent = sent.map_or(&b""[..], HeaderValue::as_bytes);
    // Comparing byte by byte would tell how much of a guess is right.
    let (status, text) = if !bool::from(sent.ct_eq(expected.as_bytes())) {
        (
            StatusCode::UNAUTHORIZED,
            "Send the token shown in PeekWire under AI access as a bearer token.",
        )
    } else if request.uri().path() != PATH {
        (StatusCode::NOT_FOUND, "The MCP server is at /mcp.")
    } else {
        return None;
    };
    let mut response = Response::new(Full::from(text));
    *response.status_mut() = status;
    if status == StatusCode::UNAUTHORIZED {
        let kind = HeaderValue::from_static("Bearer realm=\"PeekWire\"");
        response.headers_mut().insert(WWW_AUTHENTICATE, kind);
    }
    Some(response)
}
