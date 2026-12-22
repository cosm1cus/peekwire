use std::{sync::Arc, time::Duration};

use peekwire_core::Rule;
use peekwire_engine::{Decision, Direction, OutgoingRequest, Paused};
use peekwire_mcp::Action;
use peekwire_platform::{SystemProxy, Trust, install_trust, remove_trust};
use peekwire_store::{Changes, ContentNote, Shell, curl};
use serde::Serialize;
use tauri::{
    AppHandle, State, UserAttentionType, WebviewWindow, async_runtime::spawn_blocking,
    ipc::Response,
};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::{
    dto::{DraftDto, Edits, FlowDetail, MessageDto, PausedMessage, RulesDto, SendDto, WaitingDto},
    files::{self, Opened, Saving},
    session::Session,
    settings::{AiSettings, RejectedHost},
};

type App<'a> = State<'a, Arc<Session>>;

/// Rows sent at once, so that a long list arrives in pieces.
const MAX_CHANGES: usize = 5_000;
const MAX_MESSAGES: usize = 1_000;
const GONE: &str = "this request is no longer kept";

#[tauri::command]
pub fn changes(app: App, revision: u64) -> Changes {
    app.store.changes(revision, MAX_CHANGES)
}

#[tauri::command]
pub fn flow(app: App, id: u64) -> Option<FlowDetail> {
    app.store.read(id, |flow| FlowDetail::from(flow))
}

/// The decoded body, after one byte that says how it ends.
#[tauri::command]
pub async fn body(app: App<'_>, id: u64, request: bool, limit: usize) -> Result<Response, String> {
    let direction = if request {
        Direction::ToServer
    } else {
        Direction::ToClient
    };
    blocking(&app, move |app| {
        let raw = app.store.read(id, |flow| flow.raw_content(direction));
        let mut content = raw.ok_or(GONE)?.decode(limit);
        content.data.insert(
            0,
            match content.note {
                ContentNote::Whole => 0,
                ContentNote::Cut => 1,
                ContentNote::Damaged => 2,
                ContentNote::Encoded => 3,
            },
        );
        Ok(Response::new(content.data))
    })
    .await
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
    rejected: Vec<RejectedHost>,
    ai: AiStatus,
    system_proxy: bool,
    system_proxy_supported: bool,
    certificate_path: String,
}

/// The server for AI clients.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AiStatus {
    #[serde(flatten)]
    settings: AiSettings,
    url: Option<String>,
    token: Option<String>,
    error: Option<String>,
}

#[tauri::command]
pub async fn status(app: App<'_>) -> Result<Status, String> {
    blocking(&app, |app| {
        let settings = app.settings();
        let addr = app.proxy_addr();
        let (url, token, error) = match app.ai_server() {
            Some(Ok((url, token))) => (Some(url), Some(token), None),
            Some(Err(error)) => (None, None, Some(error)),
            None => (None, None, None),
        };
        Ok(Status {
            version: env!("CARGO_PKG_VERSION"),
            address: addr.as_ref().ok().map(ToString::to_string),
            error: addr.err(),
            port: settings.port,
            paused: app.store.is_paused(),
            bypass: settings.bypass,
            rejected: settings.rejected,
            ai: AiStatus {
                settings: settings.ai,
                url,
                token,
                error,
            },
            system_proxy: app.is_system_proxy(),
            system_proxy_supported: SystemProxy::is_supported(),
            certificate_path: app.dir.join("ca.pem").display().to_string(),
        })
    })
    .await
}

#[tauri::command]
pub async fn certificate_trust(app: App<'_>) -> Result<Trust, String> {
    blocking(&app, |app| app.trust()).await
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

#[tauri::command]
pub async fn decrypt_again(
    app: App<'_>,
    host: String,
    app_name: Option<String>,
) -> Result<(), String> {
    blocking(&app, move |app| app.decrypt_again(host, app_name)).await
}

#[tauri::command]
pub async fn set_ai(app: App<'_>, settings: AiSettings) -> Result<(), String> {
    app.set_ai(settings).await
}

#[tauri::command]
pub async fn replace_ai_token(app: App<'_>) -> Result<(), String> {
    app.replace_ai_token().await
}

#[tauri::command]
pub fn ai_log(app: App) -> Vec<Action> {
    app.ai_log()
}

/// Send the same request again. Returns the id of the new one.
#[tauri::command]
pub async fn repeat(app: App<'_>, id: u64) -> Result<u64, String> {
    let request = app.store.read(id, |flow| flow.to_request()).ok_or(GONE)??;
    send_through(&app, request).await
}

/// A request to start editing from.
#[tauri::command]
pub async fn draft(app: App<'_>, id: u64) -> Result<DraftDto, String> {
    blocking(&app, move |app| {
        let flow = app.store.read(id, |flow| flow.clone()).ok_or(GONE)?;
        let (request, body) = flow.to_draft()?;
        Ok(DraftDto::new(request, body))
    })
    .await
}

/// Send an edited request. Returns the id of the new one.
#[tauri::command]
pub async fn send(app: App<'_>, request: SendDto) -> Result<u64, String> {
    let original = match request.body_of {
        Some(id) => Some(app.store.read(id, |flow| flow.to_request()).ok_or(GONE)??),
        None => None,
    };
    send_through(&app, request.into_request(original)).await
}

/// Returns as soon as the request is in the list. It goes on in the background.
async fn send_through(app: &App<'_>, request: OutgoingRequest) -> Result<u64, String> {
    let sending = app.sender()?.prepare(request).map_err(|e| e.to_string())?;
    let client = sending.client();
    let mut running = tauri::async_runtime::spawn(sending.run());
    let mut result = None;
    loop {
        if let Some(id) = app.store.flow_of(client) {
            return Ok(id);
        }
        if let Some(result) = result {
            // Failures of the server are in the list, so this one is ours.
            let error: Result<(), String> = result;
            return Err(error
                .err()
                .unwrap_or_else(|| "the request was not recorded".to_owned()));
        }
        if let Ok(ended) = tokio::time::timeout(Duration::from_millis(20), &mut running).await {
            result = Some(match ended {
                Ok(ended) => ended.map_err(|e| e.to_string()),
                Err(error) => Err(error.to_string()),
            });
        }
    }
}

#[tauri::command]
pub async fn copy_curl(
    window: AppHandle,
    app: App<'_>,
    id: u64,
    power_shell: bool,
) -> Result<(), String> {
    let shell = if power_shell {
        Shell::PowerShell
    } else {
        Shell::Posix
    };
    let command = blocking(&app, move |app| {
        let flow = app.store.read(id, |flow| flow.clone()).ok_or(GONE)?;
        curl(&flow, shell)
    })
    .await?;
    let clipboard = window.clipboard();
    clipboard.write_text(command).map_err(|e| e.to_string())
}

/// Ask for a place and save there. Returns the number of saved requests, or
/// nothing if the user changed their mind.
#[tauri::command]
pub async fn save_traffic(
    window: WebviewWindow,
    app: App<'_>,
    saving: Saving,
) -> Result<Option<usize>, String> {
    blocking(&app, move |app| files::save(&window, &app.store, &saving)).await
}

/// Ask for a file and add what is in it to the list.
#[tauri::command]
pub async fn open_traffic(window: WebviewWindow, app: App<'_>) -> Result<Option<Opened>, String> {
    blocking(&app, move |app| files::open(&window, &app.store)).await
}

#[tauri::command]
pub fn rules(app: App) -> RulesDto {
    RulesDto::from(&*app.rules)
}

/// Returns the id, which is new if it was 0.
#[tauri::command]
pub async fn save_rule(app: App<'_>, mut rule: Rule) -> Result<u64, String> {
    // Whatever the user saves is theirs.
    rule.by_ai = false;
    blocking(&app, |app| app.rules.save(rule)).await
}

#[tauri::command]
pub async fn delete_rule(app: App<'_>, id: u64) -> Result<(), String> {
    blocking(&app, move |app| app.rules.delete(id)).await
}

#[tauri::command]
pub async fn enable_rules(app: App<'_>, on: bool) -> Result<(), String> {
    blocking(&app, move |app| app.rules.set_enabled(on)).await
}

#[tauri::command]
pub async fn enable_rule(app: App<'_>, id: u64, on: bool) -> Result<(), String> {
    blocking(&app, move |app| app.rules.set_rule_enabled(id, on)).await
}

#[tauri::command]
pub async fn move_rule(app: App<'_>, id: u64, to: usize) -> Result<(), String> {
    blocking(&app, move |app| app.rules.move_rule(id, to)).await
}

/// Ask for a file or a folder to answer from.
#[tauri::command]
pub async fn choose_path(
    window: WebviewWindow,
    app: App<'_>,
    folder: bool,
) -> Result<Option<String>, String> {
    blocking(&app, move |_| files::choose(&window, folder)).await
}

/// What waits for the user.
#[tauri::command]
pub fn waiting(app: App) -> WaitingDto {
    let paused = app.rules.active().paused();
    WaitingDto {
        paused: paused.into_iter().map(Into::into).collect(),
        approvals: app.approvals.waiting(),
        rules: app.rules.revision(),
    }
}

fn paused(app: &App, id: u64) -> Result<Paused, String> {
    let paused = app.rules.active().paused();
    let paused = paused.into_iter().find(|paused| paused.id == id);
    paused.ok_or_else(|| "the application is no longer waiting for this".to_owned())
}

#[tauri::command]
pub fn paused_message(app: App, id: u64) -> Result<PausedMessage, String> {
    Ok(paused(&app, id)?.into())
}

/// Let a message go on with these changes. `None` stops it.
#[tauri::command]
pub fn resume(app: App, id: u64, edits: Option<Edits>) -> Result<(), String> {
    let decision = match edits {
        Some(edits) => edits.apply(paused(&app, id)?),
        None => Decision::Stop,
    };
    app.rules.active().resume(id, decision)
}

/// Let everything go on as it is.
#[tauri::command]
pub fn resume_all(app: App) {
    let rules = app.rules.active();
    for paused in rules.paused() {
        // Whoever gave up in the meantime needs nothing.
        let _ = rules.resume(paused.id, Decision::Continue);
    }
}

#[tauri::command]
pub fn decide(app: App, id: u64, allow: bool) -> Result<(), String> {
    app.decide(id, allow)
}

/// Make the window stand out in the task bar until the user looks at it.
#[tauri::command]
pub fn ask_attention(window: WebviewWindow) {
    let _ = window.request_user_attention(Some(UserAttentionType::Informational));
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
