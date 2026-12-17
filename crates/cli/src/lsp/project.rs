use super::*;
use crate::package::Packages;
use std::path::{Path, PathBuf};
use tyle_compiler::{Diagnostic, Loader, Project, Sources};
use tyle_vm::Span;
use url::Url;

const SDK: &str = "editor-sdk";

pub(super) struct HostPrelude {
    pub(super) entry: String,
    specifier: String,
    source: String,
}

impl HostPrelude {
    pub(super) fn read(value: &Json) -> Result<Option<Self>, String> {
        if value.is_null() {
            return Ok(None);
        }
        let entry = value["entry"]
            .as_str()
            .filter(|s| s.ends_with(".tyl") && !s.contains(['/', '\\']))
            .ok_or("expected a projectPrelude entry filename")?;
        let specifier = value["specifier"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or("expected a projectPrelude specifier")?;
        let source = value["source"]
            .as_str()
            .filter(|s| s.len() <= MAX_BYTES)
            .ok_or("expected bounded projectPrelude source")?;
        Ok(Some(Self {
            entry: entry.into(),
            specifier: specifier.into(),
            source: source.into(),
        }))
    }
}

pub(super) fn path(root: &Path, uri: &str) -> Option<PathBuf> {
    let path = Url::parse(uri).ok()?.to_file_path().ok()?;
    if path.extension()? != "tyl" || !path.starts_with(root) {
        return None;
    }
    let parent = path.parent()?;
    (parent.canonicalize().ok()? == parent
        && !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink()))
    .then_some(path)
}

pub(super) fn uri(path: &Path) -> Option<String> {
    Url::from_file_path(path).ok().map(Into::into)
}

pub(super) fn entrypoint(
    root: &Path,
    file: &Path,
    host: Option<&HostPrelude>,
    docs: &BTreeMap<String, (i64, String)>,
) -> Option<(PathBuf, bool)> {
    for dir in file
        .parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
    {
        if let Some(host) = host {
            let entry = dir.join(&host.entry);
            if uri(&entry).is_some_and(|uri| docs.contains_key(&uri))
                || std::fs::symlink_metadata(entry).is_ok_and(|m| m.is_file())
            {
                return Some((dir.to_owned(), true));
            }
        }
        if std::fs::symlink_metadata(dir.join("tyle.toml")).is_ok_and(|m| m.is_file()) {
            return Some((dir.to_owned(), false));
        }
    }
    None
}

struct Overlay<'a> {
    packages: Packages,
    buffers: BTreeMap<PathBuf, &'a str>,
    host: Option<(&'a HostPrelude, PathBuf)>,
}

impl Loader for Overlay<'_> {
    fn resolve(&mut self, from: &str, specifier: &str) -> Result<String, String> {
        if self
            .host
            .as_ref()
            .is_some_and(|(host, _)| host.specifier == specifier)
        {
            return Ok(SDK.into());
        }
        self.packages.resolve(from, specifier)
    }

    fn load(&mut self, id: &str) -> Result<Sources, String> {
        if let Some((host, entry)) = &self.host {
            if id == SDK {
                return Ok(vec![(
                    format!("<{}>", host.specifier),
                    host.source.as_bytes().to_vec(),
                )]);
            }
            if id == self.packages.entry {
                let bytes = match self.buffers.get(entry) {
                    Some(text) => text.as_bytes().to_vec(),
                    None => crate::package::read_file(entry, MAX_BYTES)?,
                };
                return Ok(vec![(entry.display().to_string(), bytes)]);
            }
        }
        let mut sources = self.packages.load(id)?;
        if let Some(dir) = self.packages.local_dir(id)? {
            let mut remaining = MAX_BYTES;
            for (path, bytes) in &mut sources {
                if let Some(text) = self.buffers.get(Path::new(path)) {
                    *bytes = text.as_bytes().to_vec();
                }
                remaining = remaining
                    .checked_sub(bytes.len())
                    .ok_or("editor package exceeds source limit")?;
            }
            for (path, text) in &self.buffers {
                if path.parent() != Some(dir.as_path())
                    || sources.iter().any(|(file, _)| Path::new(file) == path)
                {
                    continue;
                }
                remaining = remaining
                    .checked_sub(text.len())
                    .ok_or("editor package exceeds source limit")?;
                sources.push((path.display().to_string(), text.as_bytes().to_vec()));
            }
        }
        Ok(sources)
    }
}

pub(super) fn analyze(
    cwd: &Path,
    root: &Path,
    host: Option<&HostPrelude>,
    docs: &BTreeMap<String, (i64, String)>,
) -> Result<(Project, Option<Diagnostic>), String> {
    let packages = match host {
        Some(_) => Packages::local(root),
        None => Packages::open(root)?,
    };
    let entry = packages.entry.clone();
    let mut overlay = Overlay {
        packages,
        buffers: docs
            .iter()
            .filter_map(|(key, (_, text))| {
                let path = path(cwd, key)?;
                path.starts_with(root).then_some((path, text.as_str()))
            })
            .collect(),
        host: host.map(|host| (host, root.join(&host.entry))),
    };
    let mut project = Project::default();
    project.enable_index();
    let checked = if host.is_some() {
        project.compile_with_prelude(&entry, &mut overlay, false, SDK)
    } else {
        project.compile(&entry, &mut overlay, false)
    };
    Ok((project, checked.err()))
}

fn offset(text: &str, position: &Json) -> Option<usize> {
    let line = usize::try_from(position["line"].as_u64()?).ok()?;
    let column = usize::try_from(position["character"].as_u64()?).ok()?;
    let mut base = 0;
    let mut lines = text.split('\n');
    for _ in 0..line {
        base += lines.next()?.len() + 1;
    }
    let line = lines.next()?.trim_end_matches('\r');
    let mut units = 0;
    for (byte, ch) in line.char_indices() {
        if units == column {
            return Some(base + byte);
        }
        units += ch.len_utf16();
    }
    (units == column).then_some(base + line.len())
}

pub(super) fn qualified<'a>(text: &'a str, position: &Json) -> Option<(&'a str, &'a str, &'a str)> {
    let offset = offset(text, position)?;
    let ident = |c: char| c == '_' || c.is_ascii_alphanumeric();
    let head = &text[..offset];
    let member_start = head.trim_end_matches(ident).len();
    let before = head[..member_start].strip_suffix("::")?;
    let alias = before
        .rsplit(|c: char| !ident(c))
        .next()
        .filter(|s| !s.is_empty())?;
    let width = text[offset..]
        .find(|c: char| !ident(c))
        .unwrap_or(text.len() - offset);
    Some((
        alias,
        &text[member_start..offset],
        &text[member_start..offset + width],
    ))
}

pub(super) fn location(project: &Project, span: Span) -> Option<Json> {
    let (file, bytes, local) = project.locate(span)?;
    let uri = uri(Path::new(file))?;
    let text = std::str::from_utf8(bytes).ok()?;
    Some(json!({"uri":uri,"range":range(text,local.start,local.end)}))
}
