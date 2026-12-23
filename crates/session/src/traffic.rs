//! Saving traffic to files and opening it again.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufWriter, Read, Seek},
    path::Path,
    sync::Arc,
};

use peekwire_store::{
    CharlesFormat, FileError, Flow, Store, is_session, read_charles, read_har, read_session,
    secret, write_har, write_session,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Session,
    Har,
}

impl Format {
    /// The format that belongs to the name of a file.
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "peekwire" => Some(Self::Session),
            "har" => Some(Self::Har),
            _ => None,
        }
    }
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

/// Save requests to a file. Returns how many there are in it.
pub fn write(path: &Path, store: &Store, saving: &Saving) -> Result<usize, String> {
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
    let written = write_flows(path, saving.format, flows)?;
    Ok(written.unwrap_or(count))
}

/// Write requests to a file. Returns how many there are in it, if it differs
/// from what was given: HAR has no place for connections without a request.
pub fn write_flows(
    path: &Path,
    format: Format,
    flows: impl Iterator<Item = Flow>,
) -> Result<Option<usize>, String> {
    // A failure must not leave half a file in place of a good one.
    let mut new = path.as_os_str().to_owned();
    new.push(".part");
    let result = (|| {
        let to = BufWriter::new(File::create(&new)?);
        let written = match format {
            Format::Session => write_session(to, flows).map(|()| None),
            Format::Har => write_har(to, env!("CARGO_PKG_VERSION"), flows).map(Some),
        }?;
        fs::rename(&new, path)?;
        Ok::<_, FileError>(written)
    })();
    result.map_err(|error| {
        let _ = fs::remove_file(&new);
        format!("cannot save {}: {error}", path.display())
    })
}

/// Add the requests of a file to `store`.
pub fn read(path: &Path, store: &Store) -> Result<Opened, String> {
    let mut opened = Opened::default();
    let whole = read_flows(path, |flow| {
        opened.first.get_or_insert(flow.id.0);
        opened.count += 1;
        store.add(flow);
    })?;
    opened.damaged = !whole;
    Ok(opened)
}

/// Read the requests of a file. Returns `false` if its end is missing.
pub fn read_flows(path: &Path, mut each: impl FnMut(Flow)) -> Result<bool, String> {
    let name: Arc<str> = path
        .file_name()
        .map(|name| name.to_string_lossy().into())
        .unwrap_or_else(|| "file".into());
    let each = |mut flow: Flow| {
        flow.source = Some(name.clone());
        each(flow);
    };
    (|| {
        let mut file = File::open(path)?;
        let mut start = [0; 64];
        let length = file.read(&mut start)?;
        file.rewind()?;
        if is_session(&start[..length]) {
            read_session(file, each)
        } else if let Some(format) = CharlesFormat::of(&start[..length]) {
            read_charles(file, format, each).map(|()| true)
        } else {
            read_har(file, each).map(|()| true)
        }
    })()
    .map_err(|error: FileError| format!("cannot open {name}: {error}"))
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
