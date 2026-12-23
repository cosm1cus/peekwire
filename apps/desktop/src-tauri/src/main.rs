#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dto;
mod files;

use std::{
    env,
    path::{self, PathBuf},
    process::ExitCode,
    sync::Arc,
    thread,
    time::Duration,
};

use peekwire_capture::{HELPER_ARG, run_helper};
use peekwire_session::{GUARD_ARG, LOGIN_ARG, Session, restore_after_login};
use tauri::{App, Manager, RunEvent, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

/// Replaces the usual data folder, for tests and for running a second copy.
const DATA_DIR_VAR: &str = "PEEKWIRE_DATA_DIR";

/// Right after a crash, WebView2 may still be ending and refuses to start again
/// (`0x800700AA`, "the requested resource is in use"). So this is tried for a while.
fn open_window(app: &App) -> Result<(), Box<dyn std::error::Error>> {
    const TRIES: usize = 40;
    let config = &app.config().app.windows[0];
    let mut tries = 1;
    loop {
        let mut window = WebviewWindowBuilder::from_config(app, config)?;
        if let Some(dir) = env::var_os(DATA_DIR_VAR) {
            window = window.data_directory(path::absolute(dir)?.join("webview"));
        }
        match window.build() {
            Ok(_) => return Ok(()),
            Err(error) if tries < TRIES => {
                eprintln!("PeekWire cannot open its window yet: {error}");
                tries += 1;
                thread::sleep(Duration::from_millis(250));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn start(app: &App) -> Result<(), Box<dyn std::error::Error>> {
    let dir = match env::var_os(DATA_DIR_VAR) {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir()?,
    };
    let session = Arc::new(Session::open(dir)?);
    tauri::async_runtime::block_on(async {
        session.start_proxy().await;
        session.start_ai().await;
    });
    let trust = session.clone();
    // Skipping hosts that refuse the certificate depends on this.
    thread::spawn(move || trust.trust());
    // A crash leaves emulators with a proxy that is gone.
    let android = session.clone();
    thread::spawn(move || android.clear_android());
    let problem = session.settings_problem().map(str::to_owned);
    app.manage(session);
    open_window(app)?;
    if let Some(problem) = problem {
        let text = format!("PeekWire starts with default settings, because {problem}");
        let message = app.dialog().message(text).title("PeekWire");
        message.kind(MessageDialogKind::Warning).show(|_| {});
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first.as_ref().is_some_and(|arg| arg == HELPER_ARG) {
        let args: Vec<_> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
        return run_helper(&args);
    }
    if first.as_ref().is_some_and(|arg| arg == LOGIN_ARG) {
        let restored = args.next().map(|dir| restore_after_login(dir.as_ref()));
        return match restored {
            Some(Ok(())) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    if first.is_some_and(|arg| arg == GUARD_ARG) {
        let restored = args.next().map(PathBuf::from).map(|dir| {
            // Whatever goes wrong here is tried again at the next start.
            peekwire_platform::run_guard(&dir)
        });
        return match restored {
            Some(Ok(())) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }

    let context = tauri::generate_context!();
    #[cfg(windows)]
    peekwire_platform::wait_for_ending_copy(&context.config().identifier);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Err(error) = start(app) {
                // Returned from here, it would only reach a console that an
                // installed PeekWire does not have.
                eprintln!("PeekWire cannot start: {error}");
                let handle = app.handle().clone();
                let message = app.dialog().message(error.to_string());
                let message = message.title("PeekWire cannot start");
                let message = message.kind(MessageDialogKind::Error);
                message.show(move |_| handle.exit(1));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::changes,
            commands::flow,
            commands::body,
            commands::view,
            commands::message_types,
            commands::messages,
            commands::clear,
            commands::set_paused,
            commands::status,
            commands::certificate_trust,
            commands::set_system_proxy,
            commands::set_restore_at_login,
            commands::install_certificate,
            commands::remove_certificate,
            commands::open_browser,
            commands::open_terminal,
            commands::copy_terminal_line,
            commands::capture,
            commands::set_capture,
            commands::set_captured,
            commands::running_apps,
            commands::set_only_app,
            commands::android,
            commands::choose_android_sdk,
            commands::open_android,
            commands::install_on_android,
            commands::set_bypass,
            commands::set_port,
            commands::connections,
            commands::set_upstream,
            commands::set_reverse,
            commands::add_client_certificate,
            commands::remove_client_certificate,
            commands::add_schemas,
            commands::remove_schema,
            commands::phones,
            commands::set_network,
            commands::allow_device,
            commands::forget_device,
            commands::decrypt_again,
            commands::set_ai,
            commands::replace_ai_token,
            commands::ai_log,
            commands::repeat,
            commands::draft,
            commands::send,
            commands::copy_text,
            commands::copy_flows,
            commands::save_traffic,
            commands::open_traffic,
            commands::rules,
            commands::save_rule,
            commands::delete_rule,
            commands::enable_rules,
            commands::enable_rule,
            commands::move_rule,
            commands::choose_path,
            commands::waiting,
            commands::paused_message,
            commands::resume,
            commands::resume_all,
            commands::decide,
            commands::ask_attention,
        ])
        .build(context);
    match app {
        Ok(app) => {
            app.run(|app, event| {
                if let RunEvent::Exit = event {
                    let Some(session) = app.try_state::<Arc<Session>>() else {
                        return;
                    };
                    let _ = session.set_system_proxy(false);
                    let _ = session.set_capture(false);
                    session.disconnect_android();
                }
            });
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("PeekWire cannot start: {error}");
            ExitCode::FAILURE
        }
    }
}
