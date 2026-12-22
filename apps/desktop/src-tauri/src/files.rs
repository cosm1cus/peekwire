//! Saving traffic to files and opening it again.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufWriter, Read, Seek},
    path::{Path, PathBuf},
    sync::Arc,
};

use peekwire_store::{
    FileError, Flow, Store, is_session, read_har, read_session, secret, write_har, write_session,
};
use serde::{Deserialize, Serialize};
use tauri::WebviewWindow;
use tauri_plugin_dialog::DialogExt;

const SESSION: &str = "peekwire";
const HAR: &str = "har";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Session,
    Har,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saving {
    pub format: Format,
    /// Only these requests, or all.
    pub ids: Option<Vec<u64>>,
    /// Leave out tokens, cookies and passwords.
    pub hide_secrets: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub count: usize,
    /// The first of the new requests.
    pub first: Option<u64>,
    /// The end of the file is missing.
    pub damaged: bool,
}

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
    write(&path, store, saving).map(Some)
}

pub fn open(window: &WebviewWindow, store: &Store) -> Result<Option<Opened>, String> {
    let chosen = window
        .dialog()
        .file()
        .set_parent(window)
        .add_filter("Recorded traffic", &[SESSION, HAR])
        .blocking_pick_file();
    let Some(path) = chosen else { return Ok(None) };
    let path = path.into_path().map_err(|e| e.to_string())?;
    read(&path, store).map(Some)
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

fn write(path: &Path, store: &Store, saving: &Saving) -> Result<usize, String> {
    let wanted: Option<HashSet<u64>> = saving.ids.as_ref().map(|ids| ids.iter().copied().collect());
    let ids = store.ids();
    let ids = ids
        .iter()
        .filter(|id| wanted.as_ref().is_none_or(|wanted| wanted.contains(id)));
    // Copied one at a time, so that recording goes on.
    let mut count = 0;
    let flows = ids.filter_map(|id| {
        let mut flow = store.read(*id, Flow::clone)?;
        if saving.hide_secrets {
            secret::hide(&mut flow);
        }
        count += 1;
        Some(flow)
    });
    // A failure must not leave half a file in place of a good one.
    let mut new = path.as_os_str().to_owned();
    new.push(".part");
    let result = (|| {
        let to = BufWriter::new(File::create(&new)?);
        let written = match saving.format {
            Format::Session => write_session(to, flows).map(|()| None),
            Format::Har => write_har(to, env!("CARGO_PKG_VERSION"), flows).map(Some),
        }?;
        fs::rename(&new, path)?;
        Ok::<_, FileError>(written)
    })();
    match result {
        Ok(written) => Ok(written.unwrap_or(count)),
        Err(error) => {
            let _ = fs::remove_file(&new);
            Err(format!("cannot save {}: {error}", path.display()))
        }
    }
}

fn read(path: &Path, store: &Store) -> Result<Opened, String> {
    let name: Arc<str> = path
        .file_name()
        .map(|name| name.to_string_lossy().into())
        .unwrap_or_else(|| "file".into());
    let mut opened = Opened::default();
    let each = |mut flow: Flow| {
        flow.source = Some(name.clone());
        opened.first.get_or_insert(flow.id.0);
        opened.count += 1;
        store.add(flow);
    };
    let whole = (|| {
        let mut file = File::open(path)?;
        let mut start = [0; 64];
        let length = file.read(&mut start)?;
        file.rewind()?;
        if is_session(&start[..length]) {
            read_session(file, each)
        } else {
            read_har(file, each).map(|()| true)
        }
    })()
    .map_err(|error| format!("cannot open {name}: {error}"))?;
    opened.damaged = !whole;
    Ok(opened)
}

#[cfg(test)]
mod tests {
    use peekwire_engine::{Event, FlowId, Header, Recorder};

    use super::*;

    #[test]
    fn traffic_is_saved_and_opened() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::default();
        for id in 1..=3 {
            store.record(Event::Request {
                id: FlowId(id),
                client: None,
                method: "GET".into(),
                uri: format!("https://a.b/{id}"),
                version: "HTTP/1.1".into(),
                headers: vec![Header {
                    name: "Authorization".into(),
                    value: "Bearer s3cr3t".into(),
                }],
            });
        }
        for (format, name) in [(Format::Session, "x.peekwire"), (Format::Har, "x.har")] {
            for (ids, hide_secrets, count) in [(None, true, 3), (Some(vec![2, 9]), false, 1)] {
                let path = dir.path().join(name);
                let saving = Saving {
                    format,
                    ids,
                    hide_secrets,
                };
                assert_eq!(write(&path, &store, &saving), Ok(count));
                let other = Store::default();
                let opened = read(&path, &other).unwrap();
                assert_eq!((opened.count, opened.damaged), (count, false));
                let (value, source) = other
                    .read(opened.first.unwrap(), |flow| {
                        let value = flow.request_headers[0].value.clone();
                        (value, flow.source.clone())
                    })
                    .unwrap();
                assert_eq!(value == "Bearer s3cr3t", !hide_secrets);
                assert_eq!(source.as_deref(), Some(name));
            }
        }
        // Nothing else is left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        fs::write(dir.path().join("bad"), "x").unwrap();
        assert!(read(&dir.path().join("bad"), &store).is_err());
        assert_eq!(store.len(), 3);
    }
}
