//! Read-only source trees. Paths are relative UTF-8 names separated by '/'.
//! A compiler source provider is never installed as a runtime capability.
use crate::{Loader, MAX_BYTES, Project, Sources};
use std::collections::BTreeMap;
use std::io::{self, Cursor, ErrorKind, Read};
use std::sync::{Arc, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metadata {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Metadata,
}

/// Implementations must return NotFound only for absent paths. In particular,
/// a file blocking traversal must return NotADirectory to mask lower layers.
pub trait Vfs: Send + Sync {
    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>>;
    fn metadata(&self, path: &str) -> io::Result<Metadata>;
    fn read_dir(&self, path: &str) -> io::Result<Vec<Entry>>;
    /// Convenience for small files, subject to the same limit as source files.
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        read_bounded(self.open(path)?, MAX_BYTES)
    }
}

fn read_bounded(reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut data = vec![];
    reader.take(limit as u64 + 1).read_to_end(&mut data)?;
    if data.len() > limit {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "source size limit exceeded",
        ));
    }
    Ok(data)
}

impl<T: Vfs + ?Sized> Vfs for Arc<T> {
    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        (**self).open(path)
    }
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        (**self).metadata(path)
    }
    fn read_dir(&self, path: &str) -> io::Result<Vec<Entry>> {
        (**self).read_dir(path)
    }
}

fn component(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
}
fn checked(path: &str) -> io::Result<&str> {
    if path.is_empty() || path == "." {
        return Ok("");
    }
    if path.len() > 4096 || !path.split('/').all(component) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "expected a relative VFS path",
        ));
    }
    Ok(path)
}
fn child(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Clones share updates. Readers keep a snapshot of the file they opened.
#[derive(Default, Clone)]
pub struct MemoryFs(Arc<RwLock<Files>>);
type Files = BTreeMap<String, Arc<[u8]>>;
fn kind(files: &Files, path: &str) -> io::Result<Metadata> {
    if path.is_empty() {
        return Ok(Metadata::Directory);
    }
    if files.contains_key(path) {
        return Ok(Metadata::File);
    }
    for (i, _) in path.match_indices('/') {
        if files.contains_key(&path[..i]) {
            return Err(ErrorKind::NotADirectory.into());
        }
    }
    let prefix = format!("{path}/");
    if files
        .range(prefix.clone()..)
        .next()
        .is_some_and(|(p, _)| p.starts_with(&prefix))
    {
        Ok(Metadata::Directory)
    } else {
        Err(ErrorKind::NotFound.into())
    }
}
impl MemoryFs {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn insert(&self, path: &str, data: impl AsRef<[u8]>) -> io::Result<()> {
        let path = checked(path)?;
        let data = Arc::from(data.as_ref());
        let mut files = self
            .0
            .write()
            .map_err(|_| io::Error::other("VFS lock poisoned"))?;
        match kind(&files, path) {
            Ok(Metadata::Directory) => return Err(ErrorKind::IsADirectory.into()),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        files.insert(path.to_owned(), data);
        Ok(())
    }
    pub fn remove(&self, path: &str) -> io::Result<bool> {
        Ok(self
            .0
            .write()
            .map_err(|_| io::Error::other("VFS lock poisoned"))?
            .remove(checked(path)?)
            .is_some())
    }
    fn files(&self) -> io::Result<std::sync::RwLockReadGuard<'_, Files>> {
        self.0
            .read()
            .map_err(|_| io::Error::other("VFS lock poisoned"))
    }
}
impl Vfs for MemoryFs {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        kind(&*self.files()?, checked(path)?)
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        let path = checked(path)?;
        let files = self.files()?;
        if kind(&files, path)? == Metadata::Directory {
            return Err(ErrorKind::IsADirectory.into());
        }
        Ok(Box::new(Cursor::new(files[path].clone())))
    }
    fn read_dir(&self, path: &str) -> io::Result<Vec<Entry>> {
        let path = checked(path)?;
        let files = self.files()?;
        if kind(&files, path)? != Metadata::Directory {
            return Err(ErrorKind::NotADirectory.into());
        }
        let prefix = child(path, "");
        let mut entries = BTreeMap::new();
        for (key, _) in files.range(prefix.clone()..) {
            let Some(rest) = key.strip_prefix(&prefix) else {
                break;
            };
            let (name, kind) = rest
                .split_once('/')
                .map_or((rest, Metadata::File), |(name, _)| {
                    (name, Metadata::Directory)
                });
            entries.insert(name, kind);
        }
        Ok(entries
            .into_iter()
            .map(|(name, kind)| Entry {
                name: name.to_owned(),
                kind,
            })
            .collect())
    }
}

/// Upper entries shadow lower entries. Directories are merged by child name.
pub struct OverlayFs<U, L> {
    upper: U,
    lower: L,
}
impl<U: Vfs, L: Vfs> OverlayFs<U, L> {
    pub fn new(upper: U, lower: L) -> Self {
        Self { upper, lower }
    }
    fn layer(&self, path: &str) -> io::Result<&dyn Vfs> {
        match self.upper.metadata(checked(path)?) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(&self.lower),
            Err(e) => Err(e),
            Ok(_) => Ok(&self.upper),
        }
    }
}
impl<U: Vfs, L: Vfs> Vfs for OverlayFs<U, L> {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        self.layer(path)?.metadata(path)
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        self.layer(path)?.open(path)
    }
    fn read_dir(&self, path: &str) -> io::Result<Vec<Entry>> {
        let path = checked(path)?;
        let upper = match self.upper.read_dir(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return self.lower.read_dir(path),
            other => other?,
        };
        let lower = match self.lower.read_dir(path) {
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => vec![],
            other => other?,
        };
        let mut merged = BTreeMap::new();
        for e in lower.into_iter().chain(upper) {
            merged.insert(e.name, e.kind);
        }
        Ok(merged
            .into_iter()
            .map(|(name, kind)| Entry { name, kind })
            .collect())
    }
}

#[cfg(any(unix, windows))]
mod os;
#[cfg(any(unix, windows))]
pub use os::OsFs;

/// Adapter for the package graph, bundle builder and analysis APIs. Use
/// "local" as the entry ID. Imports are rooted in the supplied tree.
pub struct VfsLoader<'a> {
    fs: &'a dyn Vfs,
    entry: &'a str,
    sdk: &'a str,
}
impl<'a> VfsLoader<'a> {
    pub fn new(fs: &'a dyn Vfs, entry: &'a str) -> Self {
        Self { fs, entry, sdk: "" }
    }
    pub fn with_sdk(mut self, sdk: &'a str) -> Self {
        self.sdk = sdk;
        self
    }
    fn sources(&self, id: &str) -> io::Result<Sources> {
        let entry = id == "local";
        let path = checked(if entry {
            self.entry
        } else {
            id.strip_prefix("local/").ok_or(ErrorKind::InvalidInput)?
        })?;
        let mut paths = vec![];
        match self.fs.metadata(path) {
            Ok(Metadata::Directory) => {
                for item in self.fs.read_dir(path)? {
                    if !component(&item.name) {
                        return Err(ErrorKind::InvalidData.into());
                    }
                    if item.kind == Metadata::File && item.name.ends_with(".tyl") {
                        if paths.len() >= 1024 {
                            return Err(io::Error::other("too many source files"));
                        }
                        paths.push(child(path, &item.name));
                    }
                }
                paths.sort_unstable();
            }
            Ok(Metadata::File) if path.ends_with(".tyl") => paths.push(path.to_owned()),
            Ok(Metadata::File) => return Err(ErrorKind::InvalidInput.into()),
            Err(e) if !entry && e.kind() == ErrorKind::NotFound => {
                paths.push(format!("{path}.tyl"))
            }
            Err(e) => return Err(e),
        }
        let mut room = MAX_BYTES;
        let mut sources = vec![];
        for path in paths {
            checked(&path)?;
            let mut bytes = read_bounded(self.fs.open(&path)?, room)?;
            if entry && sources.is_empty() && !self.sdk.is_empty() {
                if self.sdk.len() >= room - bytes.len() {
                    return Err(io::Error::other("source size limit exceeded"));
                }
                bytes.push(b'\n');
                bytes.extend_from_slice(self.sdk.as_bytes());
            }
            room = room.saturating_sub(bytes.len() + 1);
            sources.push((path, bytes));
        }
        Ok(sources)
    }
}
impl Loader for VfsLoader<'_> {
    fn resolve(&mut self, _from: &str, specifier: &str) -> Result<String, String> {
        let name = specifier.strip_prefix("local/").unwrap_or(specifier);
        if name.len() > 186 || !name.split('/').all(crate::is_identifier) {
            return Err(format!("invalid VFS import {specifier:?}"));
        }
        // Entry and dependency must share an identity if an import points
        // back to the entry. A real directory wins over its .tyl fallback.
        if name == self.entry
            || (self.entry.strip_suffix(".tyl") == Some(name)
                && self
                    .fs
                    .metadata(name)
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound))
        {
            return Ok("local".into());
        }
        Ok(format!("local/{name}"))
    }
    fn load(&mut self, id: &str) -> Result<Sources, String> {
        self.sources(id)
            .map_err(|e| format!("{}: {e}", if id == "local" { self.entry } else { id }))
    }
}
impl Project {
    pub fn compile_vfs(
        &mut self,
        fs: &dyn Vfs,
        entry: &str,
        require_main: bool,
    ) -> Result<tyle_vm::VerifiedModule, crate::Diagnostic> {
        self.compile("local", &mut VfsLoader::new(fs, entry), require_main)
    }
}
