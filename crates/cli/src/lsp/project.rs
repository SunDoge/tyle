use super::*;
use std::path::{Path, PathBuf};
use tyle_build::package::Packages;
use tyle_compiler::{Diagnostic, Loader, Project, Sources};
use tyle_vm::Span;
use url::Url;

const SDK: &str = "editor-sdk/";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct HostPrelude {
    entry: String,
    additional_entries: Vec<String>,
    prelude: Option<String>,
    host_types: Option<String>,
    modules: BTreeMap<String, String>,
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
        let additional_entries: Vec<String> = match value.get("additionalEntries") {
            None => vec![],
            Some(entries) => serde_json::from_value(entries.clone())
                .map_err(|_| "expected a list of project entry filenames")?,
        };
        if additional_entries.len() > 64
            || additional_entries
                .iter()
                .any(|name| !name.ends_with(".tyl") || name.contains(['/', '\\']))
        {
            return Err("invalid additional project entry filenames".into());
        }
        // Explicit modules and the legacy implicit prelude are mutually exclusive.
        let (prelude, modules) = if let Some(modules) = value.get("modules") {
            if value.get("specifier").is_some() || value.get("source").is_some() {
                return Err("cannot combine modules with an implicit prelude".into());
            }
            let modules: BTreeMap<String, String> = serde_json::from_value(modules.clone())
                .map_err(|_| "expected module specifiers mapped to source text")?;
            (None, modules)
        } else {
            let name = value["specifier"]
                .as_str()
                .ok_or("expected a projectPrelude specifier")?;
            let source = value["source"]
                .as_str()
                .ok_or("expected projectPrelude source")?;
            (
                Some(name.to_owned()),
                BTreeMap::from([(name.to_owned(), source.to_owned())]),
            )
        };
        if modules.len() > 256
            || modules.keys().any(|s| s.is_empty() || s.len() > 256)
            || modules.values().map(String::len).sum::<usize>() > MAX_BYTES
        {
            return Err("invalid or oversized SDK modules".into());
        }
        let host_types = value
            .get("hostTypes")
            .map(|name| {
                name.as_str()
                    .filter(|name| prelude.is_none() && modules.contains_key(*name))
                    .map(str::to_owned)
                    .ok_or("hostTypes must reference a registered module")
            })
            .transpose()?;
        Ok(Some(Self {
            host_types,
            entry: entry.into(),
            additional_entries,
            prelude,
            modules,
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
    // Alternate entry files share the SDK but own their diagnostics.
    if let Some(host) = host
        && file.file_name().is_some_and(|name| {
            host.additional_entries
                .iter()
                .any(|entry| name == entry.as_str())
        })
    {
        return Some((file.to_owned(), true));
    }
    for dir in file
        .parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
    {
        if let Some(host) = host {
            let entry = dir.join(&host.entry);
            if uri(&entry).is_some_and(|uri| docs.contains_key(&uri))
                || std::fs::symlink_metadata(&entry).is_ok_and(|m| m.is_file())
            {
                return Some((entry, true));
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
    buffers: &'a BTreeMap<PathBuf, cache::Buffer<'a>>,
    host: Option<(&'a HostPrelude, PathBuf)>,
}

impl Loader for Overlay<'_> {
    fn host_types(&self, id: &str) -> bool {
        self.host
            .as_ref()
            .and_then(|(host, _)| host.host_types.as_deref())
            .is_some_and(|name| id.strip_prefix(SDK) == Some(name))
    }

    fn resolve(&mut self, from: &str, specifier: &str) -> Result<String, String> {
        if self
            .host
            .as_ref()
            .is_some_and(|(host, _)| host.modules.contains_key(specifier))
        {
            return Ok(format!("{SDK}{specifier}"));
        }
        self.packages.resolve(from, specifier)
    }

    fn load(&mut self, id: &str) -> Result<Sources, String> {
        if let Some((host, entry)) = &self.host {
            if let Some(name) = id.strip_prefix(SDK)
                && let Some(source) = host.modules.get(name)
            {
                return Ok(vec![(format!("<{name}>"), source.as_bytes().to_vec())]);
            }
            if id == self.packages.entry {
                let bytes = match self.buffers.get(entry) {
                    Some(text) => text.text().as_bytes().to_vec(),
                    None => tyle_build::package::read_file(entry, MAX_BYTES)?,
                };
                return Ok(vec![(entry.display().to_string(), bytes)]);
            }
        }
        let mut sources = self.packages.load(id)?;
        if let Some(dir) = self.packages.local_dir(id)? {
            let mut remaining = MAX_BYTES;
            for (path, bytes) in &mut sources {
                if let Some(text) = self.buffers.get(Path::new(path)) {
                    *bytes = text.text().as_bytes().to_vec();
                }
                remaining = remaining
                    .checked_sub(bytes.len())
                    .ok_or("editor package exceeds source limit")?;
            }
            for (path, buffer) in self.buffers {
                if path.parent() != Some(dir.as_path())
                    || sources.iter().any(|(file, _)| Path::new(file) == path)
                {
                    continue;
                }
                let text = buffer.text();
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
    project: &mut Project,
    root: &Path,
    host: Option<&HostPrelude>,
    buffers: &BTreeMap<PathBuf, cache::Buffer<'_>>,
) -> Result<Option<Diagnostic>, String> {
    let entry_path = root;
    let root = if host.is_some() {
        entry_path.parent().ok_or("missing entry directory")?
    } else {
        root
    };
    let packages = match host {
        Some(_) => Packages::local(root),
        None => Packages::open(root)?,
    };
    let entry = packages.entry.clone();
    let mut overlay = Overlay {
        packages,
        buffers,
        host: host.map(|host| (host, entry_path.to_owned())),
    };
    let checked = if let Some(name) = host.and_then(|h| h.prelude.as_ref()) {
        project.compile_with_prelude(&entry, &mut overlay, false, &format!("{SDK}{name}"))
    } else {
        project.compile(&entry, &mut overlay, false)
    };
    Ok(checked.err())
}

pub(super) fn offset(text: &str, position: &Json) -> Option<usize> {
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

pub(super) enum Scope<'a> {
    Prelude,
    Receiver(usize),
    Namespace(&'a str),
    Constructor { name: String, chain: Vec<String> },
}

fn identifier(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

pub(super) fn context<'a>(
    text: &'a str,
    position: &Json,
) -> Option<(Scope<'a>, usize, &'a str, &'a str)> {
    let offset = offset(text, position)?;
    let head = &text[..offset];
    let start = head.trim_end_matches(identifier).len();
    let before = head[..start].trim_end();
    let scope = if let Some(namespace) = before.strip_suffix("::") {
        let start = namespace
            .trim_end_matches(|ch| ch == ':' || identifier(ch))
            .len();
        Scope::Namespace(&namespace[start..])
    } else if let Some(receiver) = before.strip_suffix('.') {
        let receiver = receiver.trim_end();
        if receiver.ends_with(')') {
            constructor(receiver)?
        } else {
            let pos = receiver.trim_end_matches(identifier).len();
            if pos == receiver.len() || receiver[..pos].trim_end().ends_with('.') {
                return None;
            }
            Scope::Receiver(pos)
        }
    } else {
        Scope::Prelude
    };
    let width = text[offset..]
        .find(|ch| !identifier(ch))
        .unwrap_or(text.len() - offset);
    Some((
        scope,
        start,
        &text[start..offset],
        &text[start..offset + width],
    ))
}

fn constructor(receiver: &str) -> Option<Scope<'_>> {
    let spans = source_spans(receiver).ok()?;
    let tokens: Vec<_> = spans
        .iter()
        .map(|span| &receiver[span.start..span.end])
        .collect();
    let mut end = tokens.len();
    let mut chain = Vec::new();
    loop {
        if tokens.get(end.checked_sub(1)?)? != &")" {
            return None;
        }
        let mut depth = 0;
        let open = (0..end).rev().find(|&i| {
            match tokens[i] {
                ")" => depth += 1,
                "(" => {
                    depth -= 1;
                    return depth == 0;
                }
                _ => {}
            }
            false
        })?;
        let name_index = open.checked_sub(1)?;
        let name = tokens[name_index];
        if !name.chars().all(identifier) {
            return None;
        }
        match name_index
            .checked_sub(1)
            .and_then(|i| tokens.get(i))
            .copied()
        {
            Some(".") => {
                chain.push(name.to_owned());
                end = name_index - 1;
            }
            Some("::") => {
                let package = *tokens.get(name_index.checked_sub(2)?)?;
                return Some(Scope::Constructor {
                    name: format!("{package}::{name}"),
                    chain,
                });
            }
            _ => {
                return Some(Scope::Constructor {
                    name: name.into(),
                    chain,
                });
            }
        }
    }
}

pub(super) fn location(project: &Project, span: Span) -> Option<Json> {
    let (file, bytes, local) = project.locate(span)?;
    let uri = uri(Path::new(file))?;
    let text = std::str::from_utf8(bytes).ok()?;
    Some(json!({"uri":uri,"range":range(text,local.start,local.end)}))
}
