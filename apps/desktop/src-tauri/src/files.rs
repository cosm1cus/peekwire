//! Asking for files and folders.

use std::path::PathBuf;

use peekwire_session::traffic::{self, Format, Opened, Saving};
use peekwire_store::Store;
use tauri::WebviewWindow;
use tauri_plugin_dialog::DialogExt;

const SESSION: &str = "peekwire";
const HAR: &str = "har";
/// Of Charles. The second is explained when it is opened: only Charles reads it.
const CHARLES: [&str; 3] = ["chlz", "chls", "chlsj"];

pub fn save(
    window: &WebviewWindow,
    store: &Store,
    saving: &Saving,
) -> Result<Option<usize>, String> {
    let (name, extension) = match saving.format {
        Format::Session => ("PeekWire session", SESSION),
        Format::Har => ("HTTP Archive", HAR),
    };
    let chosen = window
        .dialog()
        .file()
        .set_parent(window)
        .add_filter(name, &[extension])
        .set_file_name(format!("traffic.{extension}"))
        .blocking_save_file();
    let Some(path) = chosen else { return Ok(None) };
    let mut path = path.into_path().map_err(|e| e.to_string())?;
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    traffic::write(&path, store, saving).map(Some)
}

pub fn open(window: &WebviewWindow, store: &Store) -> Result<Option<Opened>, String> {
    let chosen = window
        .dialog()
        .file()
        .set_parent(window)
        .add_filter(
            "Recorded traffic",
            &[&[SESSION, HAR], CHARLES.as_slice()].concat(),
        )
        .blocking_pick_file();
    let Some(path) = chosen else { return Ok(None) };
    let path = path.into_path().map_err(|e| e.to_string())?;
    traffic::read(&path, store).map(Some)
}

/// Ask for files that describe messages, or for a folder of them.
pub fn choose_schemas(window: &WebviewWindow, folder: bool) -> Result<Vec<PathBuf>, String> {
    let dialog = window.dialog().file().set_parent(window);
    let chosen = if folder {
        dialog.blocking_pick_folders()
    } else {
        dialog
            .add_filter("Protobuf", &["proto", "desc", "pb", "binpb", "protoset"])
            .blocking_pick_files()
    };
    let chosen = chosen.unwrap_or_default().into_iter();
    chosen
        .map(|path| path.into_path().map_err(|e| e.to_string()))
        .collect()
}

/// Ask for the file of an Android app, or for all of them if it has several.
pub fn choose_android_app(window: &WebviewWindow) -> Result<Vec<PathBuf>, String> {
    let dialog = window.dialog().file().set_parent(window);
    let chosen = dialog.add_filter("Android app", &["apk", "apks", "xapk", "apkm"]);
    let chosen = chosen.blocking_pick_files().unwrap_or_default();
    let paths = chosen.into_iter().map(|path| path.into_path());
    paths.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Ask for a file or a folder. Returns its path.
pub fn choose(window: &WebviewWindow, folder: bool) -> Result<Option<String>, String> {
    let dialog = window.dialog().file().set_parent(window);
    let chosen = if folder {
        dialog.blocking_pick_folder()
    } else {
        dialog.blocking_pick_file()
    };
    let Some(path) = chosen else { return Ok(None) };
    let path = path.into_path().map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}
