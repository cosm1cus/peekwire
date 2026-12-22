#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dto;
mod session;
mod settings;

use std::{env, path::PathBuf, process::ExitCode, sync::Arc};

use tauri::{Manager, RunEvent};

use crate::session::Session;

/// Starts this program as the guard described at [`peekwire_platform::Guard`].
const GUARD_ARG: &str = "--restore-proxy-after-exit";
/// Replaces the usual data folder, for tests and for running a second copy.
const DATA_DIR_VAR: &str = "PEEKWIRE_DATA_DIR";

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == GUARD_ARG) {
        let restored = args.next().map(PathBuf::from).map(|dir| {
            // Whatever goes wrong here is tried again at the next start.
            peekwire_platform::run_guard(&dir)
        });
        return match restored {
            Some(Ok(())) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .setup(|app| {
            let dir = match env::var_os(DATA_DIR_VAR) {
                Some(dir) => PathBuf::from(dir),
                None => app.path().app_data_dir()?,
            };
            let session = Arc::new(Session::open(dir)?);
            tauri::async_runtime::block_on(session.start_proxy());
            app.manage(session);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::changes,
            commands::flow,
            commands::body,
            commands::messages,
            commands::clear,
            commands::set_paused,
            commands::status,
            commands::certificate_trust,
            commands::set_system_proxy,
            commands::install_certificate,
            commands::remove_certificate,
            commands::set_bypass,
            commands::set_port,
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => {
            app.run(|app, event| {
                if let RunEvent::Exit = event {
                    let _ = app.state::<Arc<Session>>().set_system_proxy(false);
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
