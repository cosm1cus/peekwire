//! Names and types from `.proto` files.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, PoisonError, RwLock},
};

use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, SerializeOptions};
use protox::Compiler;

/// In one folder.
const MAX_FILES: usize = 5_000;
const MAX_FOLDER_DEPTH: usize = 20;
const MAX_ERRORS: usize = 5;

/// A file or folder the user chose, and what came of it.
#[derive(Debug, Clone)]
pub struct SchemaSource {
    pub path: PathBuf,
    /// How many types of messages it describes.
    pub messages: usize,
    pub errors: Vec<String>,
}

/// Everything known about the messages of services.
#[derive(Debug, Clone, Default)]
pub struct Schemas {
    /// One for each source: they may contradict each other.
    pools: Vec<DescriptorPool>,
    sources: Vec<SchemaSource>,
}

impl Schemas {
    /// Read `.proto` files, folders of them, and compiled descriptor sets. For
    /// imports, a path starts at the chosen folder, or at that of the chosen file.
    pub fn load(paths: &[PathBuf]) -> Self {
        let mut schemas = Self::default();
        for path in paths {
            let (pool, errors) = load(path);
            schemas.sources.push(SchemaSource {
                path: path.clone(),
                messages: pool.all_messages().filter(is_own).count(),
                errors,
            });
            schemas.pools.push(pool);
        }
        schemas
    }

    pub fn sources(&self) -> &[SchemaSource] {
        &self.sources
    }

    /// The names of all messages, in order.
    pub fn messages(&self) -> Vec<String> {
        let all = self.pools.iter().flat_map(DescriptorPool::all_messages);
        let mut names: Vec<_> = all
            .filter(|m| is_own(m) && !m.is_map_entry())
            .map(|message| message.full_name().to_owned())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub(crate) fn message(&self, name: &str) -> Option<MessageDescriptor> {
        let name = name.trim_start_matches('.');
        self.pools
            .iter()
            .find_map(|pool| pool.get_message_by_name(name))
    }

    /// What `/package.Service/Method` takes or returns.
    pub(crate) fn of_method(&self, path: &str, is_request: bool) -> Option<MessageDescriptor> {
        let mut parts = path.trim_end_matches('/').rsplit('/');
        let (method, service) = (parts.next()?, parts.next()?);
        self.pools.iter().find_map(|pool| {
            let service = pool.get_service_by_name(service)?;
            let method = service.methods().find(|m| m.name() == method)?;
            Some(if is_request {
                method.input()
            } else {
                method.output()
            })
        })
    }
}

/// The schemas in use. They can be replaced at any time.
#[derive(Debug, Default)]
pub struct CurrentSchemas(RwLock<Arc<Schemas>>);

impl CurrentSchemas {
    pub fn get(&self) -> Arc<Schemas> {
        let schemas = self.0.read().unwrap_or_else(PoisonError::into_inner);
        schemas.clone()
    }

    pub fn set(&self, schemas: Schemas) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(schemas);
    }
}

/// Types that come with Protobuf itself are part of every pool.
fn is_own(message: &MessageDescriptor) -> bool {
    !message.full_name().starts_with("google.protobuf.")
}

/// A message as JSON, and whether it had fields that the schema does not know.
/// `None` if it cannot be of this type.
pub(crate) fn to_json(data: &[u8], descriptor: MessageDescriptor) -> Option<(String, bool)> {
    let message = DynamicMessage::decode(descriptor, data).ok()?;
    let has_unknown = message.unknown_fields().next().is_some();
    let mut out = Vec::new();
    let mut to = serde_json::Serializer::pretty(&mut out);
    message
        .serialize_with_options(&mut to, &SerializeOptions::new())
        .ok()?;
    Some((String::from_utf8(out).ok()?, has_unknown))
}

fn load(path: &Path) -> (DescriptorPool, Vec<String>) {
    match try_load(path) {
        Ok(loaded) => loaded,
        Err(error) => (DescriptorPool::new(), vec![error]),
    }
}

fn try_load(path: &Path) -> Result<(DescriptorPool, Vec<String>), String> {
    let is_folder = fs::metadata(path).map_err(|e| e.to_string())?.is_dir();
    let is_source = path.extension().is_some_and(is_proto);
    if !is_folder && !is_source {
        let data = fs::read(path).map_err(|e| e.to_string())?;
        let pool = DescriptorPool::decode(data.as_slice())
            .map_err(|_| "this is neither a .proto file nor a descriptor set".to_owned())?;
        return Ok((pool, Vec::new()));
    }
    let (root, files) = if is_folder {
        let mut files = Vec::new();
        find(path, 0, &mut files).map_err(|e| e.to_string())?;
        if files.is_empty() {
            return Err("there are no .proto files in this folder".to_owned());
        }
        (path, files)
    } else {
        (path.parent().unwrap_or(path), vec![path.to_owned()])
    };
    let mut compiler = Compiler::new([root]).map_err(|e| e.to_string())?;
    compiler.include_imports(true);
    let mut errors = Vec::new();
    // One bad file must not take the others with it.
    for file in &files {
        if let Err(error) = compiler.open_file(file)
            && errors.len() < MAX_ERRORS
        {
            let name = file.strip_prefix(root).unwrap_or(file).display();
            errors.push(format!("{name}: {error}"));
        }
    }
    Ok((compiler.descriptor_pool(), errors))
}

fn is_proto(extension: &std::ffi::OsStr) -> bool {
    extension.eq_ignore_ascii_case("proto")
}

fn find(folder: &Path, depth: usize, files: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(folder)?.flatten().collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        if files.len() >= MAX_FILES {
            break;
        }
        let path = entry.path();
        // Not the target of a link: folders may contain themselves that way.
        let kind = entry.file_type()?;
        if kind.is_dir() && depth < MAX_FOLDER_DEPTH {
            // A folder that cannot be read is like one without files.
            let _ = find(&path, depth + 1, files);
        } else if kind.is_file() && path.extension().is_some_and(is_proto) {
            files.push(path);
        }
    }
    Ok(())
}
