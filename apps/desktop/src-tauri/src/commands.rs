use std::sync::Arc;

use peekwire_platform::{SystemProxy, Trust, install_trust, remove_trust, trust};
use peekwire_store::{Changes, DecodeError, decode};
use serde::Serialize;
use tauri::{State, async_runtime::spawn_blocking, ipc::Response};

use crate::{
    dto::{FlowDetail, MessageDto},
    session::Session,
};

type App<'a> = State<'a, Arc<Session>>;

/// Rows sent at once, so that a long list arrives in pieces.
const MAX_CHANGES: usize = 5_000;
const MAX_MESSAGES: usize = 1_000;

#[tauri::command]
pub fn changes(app: App, revision: u64) -> Changes {
    app.store.changes(revision, MAX_CHANGES)
}

#[tauri::command]
pub fn flow(app: App, id: u64) -> Option<FlowDetail> {
    app.store.read(id, |flow| FlowDetail::from(flow))
}

/// What the first byte of a body reply says about the rest.
#[repr(u8)]
enum BodyNote {
    Whole = 0,
    /// Cut at the limit that was asked for.
    Cut = 1,
    /// Decoded up to a damaged place.
    Damaged = 2,
    /// Not decoded, because the encoding is unknown.
    Encoded = 3,
}

/// The decoded body, after one byte of [`BodyNote`].
#[tauri::command]
pub async fn body(app: App<'_>, id: u64, request: bool, limit: usize) -> Result<Response, String> {
    let app = app.inner().clone();
    let reply = spawn_blocking(move || {
        let (data, encoding) = app.store.read(id, |flow| {
            let (body, headers) = if request {
                (&flow.request_body, &flow.request_headers)
            } else {
                (&flow.response_body, &flow.response_headers)
            };
            let encoding: Vec<_> = headers
                .iter()
                .filter(|h| h.name.eq_ignore_ascii_case("content-encoding"))
                .map(|h| String::from_utf8_lossy(&h.value))
                .collect();
            (body.data().to_vec(), encoding.join(","))
        })?;
        let (note, mut content) = match decode(&data, &encoding, limit) {
            Ok(decoded) if decoded.truncated => (BodyNote::Cut, decoded.data),
            Ok(decoded) => (BodyNote::Whole, decoded.data),
            Err(DecodeError::Damaged(partial)) => (BodyNote::Damaged, partial),
            Err(DecodeError::UnknownEncoding(_)) => (BodyNote::Encoded, data),
        };
        content.truncate(limit);
        content.insert(0, note as u8);
        Some(content)
    })
    .await
    .map_err(|e| e.to_string())?;
    reply
        .map(Response::new)
        .ok_or_else(|| "this request is no longer kept".to_owned())
}

/// Messages after the first `skip`, counting from the start of the socket.
#[tauri::command]
pub fn messages(app: App, id: u64, skip: u64) -> Vec<MessageDto> {
    app.store
        .read(id, |flow| {
            let skip = skip.saturating_sub(flow.messages_evicted) as usize;
            let rest = flow.messages.iter().skip(skip);
            rest.take(MAX_MESSAGES).map(MessageDto::from).collect()
        })
        .unwrap_or_default()
}

#[tauri::command]
pub fn clear(app: App) {
    app.store.clear();
}

#[tauri::command]
pub fn set_paused(app: App, paused: bool) {
    app.store.set_paused(paused);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    version: &'static str,
    address: Option<String>,
    /// Why the proxy does not run.
    error: Option<String>,
    port: u16,
    paused: bool,
    bypass: Vec<String>,
    system_proxy: bool,
    system_proxy_supported: bool,
    certificate_path: String,
}

#[tauri::command]
pub async fn status(app: App<'_>) -> Result<Status, String> {
    blocking(&app, |app| {
        let settings = app.settings();
        let addr = app.proxy_addr();
        Ok(Status {
            version: env!("CARGO_PKG_VERSION"),
            address: addr.as_ref().ok().map(ToString::to_string),
            error: addr.err(),
            port: settings.port,
            paused: app.store.is_paused(),
            bypass: settings.bypass,
            system_proxy: app.is_system_proxy(),
            system_proxy_supported: SystemProxy::is_supported(),
            certificate_path: app.dir.join("ca.pem").display().to_string(),
        })
    })
    .await
}

#[tauri::command]
pub async fn certificate_trust(app: App<'_>) -> Result<Trust, String> {
    blocking(&app, |app| {
        trust(app.ca.cert_pem()).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn install_certificate(app: App<'_>) -> Result<(), String> {
    blocking(&app, |app| {
        install_trust(app.ca.cert_pem()).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn remove_certificate(app: App<'_>) -> Result<(), String> {
    blocking(&app, |app| {
        remove_trust(app.ca.cert_pem()).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn set_system_proxy(app: App<'_>, on: bool) -> Result<(), String> {
    blocking(&app, move |app| app.set_system_proxy(on)).await
}

#[tauri::command]
pub async fn set_bypass(app: App<'_>, hosts: Vec<String>) -> Result<(), String> {
    blocking(&app, move |app| app.set_bypass(hosts)).await
}

#[tauri::command]
pub async fn set_port(app: App<'_>, port: u16) -> Result<(), String> {
    app.set_port(port).await
}

/// Run work that waits for the operating system without stopping the window.
async fn blocking<T: Send + 'static>(
    app: &App<'_>,
    work: impl FnOnce(&Session) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let app = app.inner().clone();
    spawn_blocking(move || work(&app))
        .await
        .map_err(|e| e.to_string())?
}
