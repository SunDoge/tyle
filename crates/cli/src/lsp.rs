//! Incremental stdio server with in-memory overlays for read-only project loading.
mod cache;
mod editor;
mod project;
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tyle_compiler::{MAX_BYTES, compile, source_spans};

const MAX_MESSAGE: usize = 8 * MAX_BYTES;
fn message(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid LSP header");
    let mut limit = 8192u64;
    let mut length = None;
    loop {
        let mut line = String::new();
        let n = input.by_ref().take(limit).read_line(&mut line)?;
        if n == 0 && limit == 8192 {
            return Ok(None);
        }
        if !line.ends_with('\n') {
            return Err(invalid());
        }
        limit -= n as u64;
        if line.trim().is_empty() {
            break;
        }
        let (key, value) = line.split_once(':').ok_or_else(invalid)?;
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err(invalid());
            }
            length = value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|&n| n <= MAX_MESSAGE);
            if length.is_none() {
                return Err(invalid());
            }
        }
    }
    let mut body = vec![0; length.ok_or_else(invalid)?];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}
fn send(output: &mut impl Write, msg: Json) -> io::Result<()> {
    let body = msg.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    output.flush()
}
fn error(id: &Json, code: i32, message: &str) -> Json {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
// The protocol counts UTF-16 units, the compiler reports UTF-8 byte offsets.
fn position(s: &str, byte: usize) -> Json {
    let prefix = &s[..s.floor_char_boundary(byte.min(s.len()))];
    json!({"line":prefix.matches('\n').count(),"character":prefix.rsplit('\n').next().unwrap().trim_end_matches('\r').encode_utf16().count()})
}
fn range(s: &str, start: usize, end: usize) -> Json {
    json!({"start":position(s,start),"end":position(s,end)})
}
fn symbols(src: &str) -> Json {
    let Ok(api) = tyle_compiler::docs::extract(src) else {
        return json!([]);
    };
    let mut result = vec![];
    let mut offset = 0;
    let (mut line, mut character) = (0, 0);
    for item in api.items {
        let kind = match item.kind {
            "function" | "import" => 12,
            "method" => 6,
            "field" => 8,
            "variant" => 22,
            "const" => 14,
            "struct" => 23,
            "enum" => 10,
            "module" => 2,
            "interface" => 11,
            "type" | "opaque" => 5,
            _ => continue,
        };
        // Walk the buffer only once even if it contains thousands of symbols.
        for ch in src[offset..item.start].chars() {
            if ch == '\n' {
                line += 1;
                character = 0
            } else {
                character += ch.len_utf16()
            }
        }
        offset = item.start;
        let selection = json!({"start":{"line":line,"character":character},"end":{"line":line,"character":character+item.end-item.start}});
        result.push(json!({"name":item.name,"detail":item.signature,"kind":kind,"range":selection,"selectionRange":selection}));
        if result.len() == 2048 {
            break;
        }
    }
    Json::Array(result)
}

// Only accept inline declarations. Never resolve a client-provided path.
fn preludes(value: &Json) -> Result<BTreeMap<String, String>, String> {
    let mut entries = BTreeMap::new();
    if value.is_null() {
        return Ok(entries);
    }
    let values = value
        .as_object()
        .ok_or("preludes must map filenames to source text")?;
    let mut size = 0;
    for (name, src) in values {
        if name.is_empty() || name.contains(['/', '\\']) || name.len() > 255 {
            return Err("expected a prelude filename".into());
        }
        let text = src.as_str().ok_or("expected prelude source text")?;
        size += name.len() + text.len() + 1;
        if size > MAX_BYTES || values.len() > 64 {
            return Err("language server prelude limit exceeded".into());
        }
        let prefix = format!("{text}\n");
        compile(prefix.as_bytes()).map_err(|d| format!("invalid prelude for {name}: {d}"))?;
        entries.insert(name.clone(), prefix);
    }
    Ok(entries)
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum AnalysisKey {
    Package(PathBuf, bool),
    Buffer(String),
}

#[derive(Default)]
struct Server {
    cache: cache::Cache,
    preludes: BTreeMap<String, String>,
    docs: BTreeMap<String, (i64, String)>,
    cwd: PathBuf,
    host: Option<project::HostPrelude>,
    queued: Vec<Json>,
    project_errors: BTreeMap<PathBuf, String>,
    initialized: bool,
    shutdown: bool,
}
impl Server {
    fn entrypoint(&self, uri: &str) -> Option<(PathBuf, bool)> {
        let path = project::path(&self.cwd, uri)?;
        project::entrypoint(&self.cwd, &path, self.host.as_ref(), &self.docs)
    }

    fn analyze(
        &mut self,
        root: &Path,
        host: bool,
    ) -> Result<std::sync::Arc<cache::Snapshot>, String> {
        self.cache.package(
            &self.cwd,
            root,
            self.host.as_ref().filter(|_| host),
            &self.docs,
        )
    }
    fn standalone(&mut self, uri: &str) -> std::sync::Arc<cache::Snapshot> {
        self.cache
            .single(uri, &self.docs[uri].1, editor::prefix(&self.preludes, uri))
    }

    fn refresh_projects(&mut self) {
        let mut roots = BTreeMap::new();
        for uri in self.docs.keys() {
            if let Some(key) = self.entrypoint(uri) {
                roots.entry(key).or_insert_with(|| uri.clone());
            }
        }
        // A manifest or the last buffer of a project may have disappeared.
        let active: std::collections::BTreeSet<_> = roots.keys().map(|(root, _)| root).collect();
        for (_, previous) in self
            .project_errors
            .extract_if(.., |root, _| !active.contains(root))
        {
            self.queued.push(publish(&previous, vec![]));
        }
        for ((root, host), uri) in roots {
            let messages = self.diagnostics(root, host, &uri);
            self.queued.push(publish(&uri, messages));
        }
    }

    fn diagnostics(&mut self, root: PathBuf, host: bool, uri: &str) -> Vec<Json> {
        let failure = match self.analyze(&root, host) {
            Ok(snapshot) => snapshot.error.as_ref().map(|diagnostic| {
                let location = project::location(&snapshot.project, diagnostic.span);
                let target = location
                    .as_ref()
                    .and_then(|loc| loc["uri"].as_str())
                    .unwrap_or(uri)
                    .to_owned();
                let range = location.map_or_else(|| range("", 0, 0), |loc| loc["range"].clone());
                (
                    target,
                    json!({"range":range,"severity":1,"source":"tyle","code":diagnostic.code,"message":diagnostic.message}),
                )
            }),
            Err(message) => Some((
                uri.to_owned(),
                json!({"range":range("",0,0),"severity":1,"source":"tyle","code":"E401","message":message}),
            )),
        };
        if let Some(previous) = self.project_errors.remove(&root)
            && previous != uri
            && failure
                .as_ref()
                .is_none_or(|(target, _)| *target != previous)
        {
            self.queued.push(publish(&previous, vec![]));
        }
        if let Some((target, diagnostic)) = failure {
            self.project_errors.insert(root, target.clone());
            if target == uri {
                return vec![diagnostic];
            }
            self.queued.push(publish(&target, vec![diagnostic]));
        }
        vec![]
    }

    fn symbol(&mut self, uri: &str, position: &Json, method: &str) -> Json {
        let complete = method == "textDocument/completion";
        let hover = method == "textDocument/hover";
        let empty = if complete { json!([]) } else { Json::Null };
        if !self.docs.contains_key(uri) {
            return empty;
        }
        let entry = self.entrypoint(uri);
        let (file, shift, snapshot) = if let Some((root, host)) = entry {
            let Some(path) = project::path(&self.cwd, uri) else {
                return empty;
            };
            let Ok(snapshot) = self
                .cache
                .current(&AnalysisKey::Package(root.clone(), host))
                .unwrap_or_else(|| self.analyze(&root, host))
            else {
                return empty;
            };
            (Some(path), 0, snapshot)
        } else {
            (
                None,
                editor::prefix(&self.preludes, uri).len(),
                self.cache
                    .current(&AnalysisKey::Buffer(uri.into()))
                    .and_then(Result::ok)
                    .unwrap_or_else(|| self.standalone(uri)),
            )
        };
        let text = &self.docs[uri].1;
        let Some((scope, start, prefix, member)) = project::context(text, position) else {
            return empty;
        };
        let project = &snapshot.project;
        let path = file.as_ref().and_then(|path| path.to_str());
        let plain = matches!(scope, project::Scope::Prelude);
        let mut api = editor::ApiCache::default();
        if plain
            && !complete
            && !member.is_empty()
            && let Some((def, ty)) = project.local_at(path, start + shift)
            && let (Some(a), Some(b)) = (def.start.checked_sub(shift), def.end.checked_sub(shift))
            && text.get(a..b) == Some(member)
        {
            return if hover {
                editor::hover(text, start, member, &format!("{member}: {ty}"))
            } else {
                json!({"uri":uri,"range":range(text,a,b)})
            };
        }
        if plain && complete {
            let mut names = editor::completions(text, start, prefix);
            let exports = path
                .and_then(|file| project.index().map(|index| index.prelude_exports(file)))
                .unwrap_or_default();
            let selected = path
                .and_then(|file| project.index().map(|idx| idx.selections(file)))
                .unwrap_or_default();
            let imported = exports
                .iter()
                .chain(selected)
                .filter(|(name, _)| name.starts_with(prefix))
                .map(|(name, span)| (name.as_str(), *span))
                .collect::<BTreeMap<_, _>>();
            names.extend(imported.keys().copied());
            let host = if path.is_none() {
                editor::prefix(&self.preludes, uri)
            } else {
                ""
            };
            let sdk = tyle_compiler::docs::extract(host).unwrap_or_default();
            names.extend(
                sdk.items
                    .iter()
                    .map(|item| item.name.as_str())
                    .filter(|name| !name.contains("::") && name.starts_with(prefix)),
            );
            let local = tyle_compiler::docs::extract(text).unwrap_or_default();
            let items = sdk
                .items
                .iter()
                .chain(&local.items)
                .map(|item| (item.name.as_str(), item))
                .collect::<BTreeMap<_, _>>();
            return Json::Array(
                names
                    .into_iter()
                    .take(2048)
                    .map(|name| {
                        let item = items
                            .get(name)
                            .copied()
                            .or_else(|| api.item(project, *imported.get(name)?));
                        editor::completion(json!({"label":name}), item)
                    })
                    .collect(),
            );
        }
        if plain && let Some(reply) = editor::declaration(text, uri, start, member, hover) {
            return reply;
        }
        if plain
            && hover
            && path.is_none()
            && let Ok(sdk) = tyle_compiler::docs::extract(editor::prefix(&self.preludes, uri))
            && let Some(item) = sdk.items.iter().find(|i| i.name == member)
        {
            let detail = format!("{}\n{}", item.signature, item.docs);
            return editor::hover(text, start, member, detail.trim_end());
        }
        if let project::Scope::Receiver(pos) = scope {
            let prelude = if path.is_none() {
                editor::prefix(&self.preludes, uri)
            } else {
                ""
            };
            let src = format!("{prelude}{text}");
            let mut methods = BTreeMap::new();
            if let Some(resolved) = project.receiver_methods(path, pos + shift) {
                methods.extend(
                    resolved
                        .into_iter()
                        .map(|(name, span)| (name, (span, false))),
                );
            } else if let Some((ty, local)) = editor::incomplete_receiver(&src, pos + shift) {
                if let Some(file) = path
                    && let Some(index) = project.index()
                {
                    methods.extend(
                        index
                            .type_methods(file, &ty)
                            .iter()
                            .map(|(name, span)| (name.as_str(), (*span, false))),
                    );
                }
                methods.extend(local.into_iter().map(|(name, span)| (name, (span, true))));
            }
            if complete {
                let local = tyle_compiler::docs::extract(&src).unwrap_or_default();
                return Json::Array(
                    methods
                        .iter()
                        .filter(|(name, _)| name.starts_with(prefix))
                        .take(2048)
                        .map(|(name, &(span, is_local))| {
                            let item = if is_local || path.is_none() {
                                local.at(span.start)
                            } else {
                                api.item(project, span)
                            };
                            editor::completion(json!({"label":name,"kind":2}), item)
                        })
                        .collect(),
                );
            }
            let Some(&(span, local)) = methods.get(member) else {
                return empty;
            };
            if path.is_some() && !local {
                if !hover {
                    return project::location(project, span).unwrap_or(empty);
                }
                if let Some((_, bytes, s)) = project.locate(span)
                    && let Ok(source) = std::str::from_utf8(bytes)
                    && let Some(detail) = editor::method_detail(source, s.start)
                {
                    return editor::hover(text, start, member, &detail);
                }
            } else if hover {
                if let Some(detail) = editor::method_detail(&src, span.start) {
                    return editor::hover(text, start, member, &detail);
                }
            } else if span.start >= shift {
                return json!({"uri":uri,"range":range(text,span.start-shift,span.end-shift)});
            }
            return empty;
        }
        let (Some(file), Some(index)) = (path, project.index()) else {
            return empty;
        };
        let (exports, kind) = match scope {
            project::Scope::Receiver(_) => unreachable!(),
            project::Scope::Prelude
                if index
                    .selections(file)
                    .iter()
                    .any(|(name, _)| name == member) =>
            {
                (index.selections(file), None)
            }
            project::Scope::Prelude => (index.prelude_exports(file), None),
            project::Scope::Namespace(qualifier) => {
                let exports = index.exports(file, qualifier);
                if exports.is_empty() {
                    (index.variants(file, qualifier), Some(20))
                } else {
                    (exports, None)
                }
            }
            project::Scope::Constructor { name, chain } => {
                let methods = index.constructor_methods(file, &name);
                if chain
                    .iter()
                    .any(|step| !methods.iter().any(|(name, _)| name == step))
                {
                    return empty;
                }
                (methods, Some(2))
            }
        };
        if complete {
            let mut names: Vec<_> = exports
                .iter()
                .filter(|(name, _)| name.starts_with(prefix))
                .collect();
            names.sort_unstable_by_key(|(name, _)| name);
            return Json::Array(
                names
                    .into_iter()
                    .take(2048)
                    .map(|(name, span)| {
                        let value = kind.map_or_else(
                            || json!({"label":name}),
                            |kind| json!({"label":name,"kind":kind}),
                        );
                        editor::completion(value, api.item(project, *span))
                    })
                    .collect(),
            );
        }
        exports
            .iter()
            .find(|(name, _)| name == member)
            .and_then(|(_, span)| {
                if !hover {
                    return project::location(project, *span);
                }
                let (_, bytes, local) = project.locate(*span)?;
                let src = std::str::from_utf8(bytes).ok()?;
                Some(editor::hover(
                    text,
                    start,
                    member,
                    &editor::documented(src, local.start, editor::signature(src, local.start)?),
                ))
            })
            .unwrap_or(Json::Null)
    }

    fn respond(&mut self, msg: &Json, options: Option<&Json>) -> Option<Json> {
        let id = &msg["id"];
        let method = msg["method"].as_str().unwrap_or("");
        let p = &msg["params"];
        let doc = &p["textDocument"];
        let uri = doc["uri"].as_str().unwrap_or("");
        let request = msg.get("id").is_some();
        if self.shutdown || (!self.initialized && method != "initialize") {
            return request.then(|| error(id, -32002, "server unavailable"));
        }
        let result = match method {
            "initialize" if !self.initialized && request => {
                let options = options.unwrap_or(&p["initializationOptions"]);
                self.preludes = match preludes(&options["preludes"]) {
                    Ok(map) => map,
                    Err(message) => return Some(error(id, -32602, &message)),
                };
                self.host = match project::HostPrelude::read(&options["projectPrelude"]) {
                    Ok(host) => host,
                    Err(message) => return Some(error(id, -32602, &message)),
                };
                self.initialized = true;
                json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":2,"save":true},"hoverProvider":true,"documentFormattingProvider":true,"documentSymbolProvider":true,"completionProvider":{"triggerCharacters":[":","."]},"definitionProvider":true},"serverInfo":{"name":"tyle"}})
            }
            "shutdown" if request => {
                self.shutdown = true;
                Json::Null
            }
            "workspace/didChangeWatchedFiles" | "textDocument/didSave" if !request => {
                self.cache.invalidate_disk();
                self.refresh_projects();
                return None;
            }
            "textDocument/didClose" if !request => {
                let root = self.entrypoint(uri);
                self.docs.remove(uri)?;
                self.cache.reset();
                if root.is_some() {
                    self.project_errors.retain(|_, target| target != uri);
                    self.refresh_projects();
                }
                return Some(publish(uri, vec![]));
            }
            "textDocument/didOpen" | "textDocument/didChange" if !request => {
                let version = doc["version"].as_i64()?;
                let text = if method == "textDocument/didOpen" {
                    doc["text"].as_str()?.to_owned()
                } else {
                    if self.docs.get(uri)?.0 >= version {
                        return None;
                    }
                    editor::changes(&self.docs.get(uri)?.1, p["contentChanges"].as_array()?)?
                };
                let mut diagnostics = vec![];
                let total: usize = self
                    .docs
                    .iter()
                    .filter(|(k, _)| k.as_str() != uri)
                    .map(|(k, (_, s))| k.len() + s.len())
                    .sum();
                if uri.is_empty() || uri.len() > 8192 {
                    return None;
                }
                let shift = editor::prefix(&self.preludes, uri).len();
                if shift + text.len() > MAX_BYTES
                    || total + uri.len() + text.len() > 16 * MAX_BYTES
                    || self.docs.len() >= 256 && !self.docs.contains_key(uri)
                {
                    self.docs.remove(uri);
                    self.cache.reset();
                    diagnostics.push(json!({"range":range("",0,0),"severity":1,"source":"tyle","code":"E002","message":"language server document limit exceeded"}))
                } else {
                    self.docs.insert(uri.into(), (version, text));
                    if let Some((root, host)) = self.entrypoint(uri) {
                        diagnostics = self.diagnostics(root, host, uri);
                    } else if let Some(d) = &self.standalone(uri).error {
                        let text = &self.docs[uri].1;
                        let start = d.span.start.saturating_sub(shift);
                        let end = d.span.end.saturating_sub(shift);
                        diagnostics.push(json!({"range":range(text,start,end),"severity":1,"source":"tyle","code":d.code,"message":d.message}))
                    }
                }
                return Some(
                    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"version":version,"diagnostics":diagnostics}}),
                );
            }
            "textDocument/completion" | "textDocument/definition" | "textDocument/hover"
                if request =>
            {
                self.symbol(uri, &p["position"], method)
            }
            "textDocument/formatting" | "textDocument/documentSymbol" if request => {
                let Some((_, src)) = self.docs.get(uri) else {
                    return Some(error(id, -32602, "document not open"));
                };
                if method == "textDocument/documentSymbol" {
                    symbols(src)
                } else {
                    match super::format::format(src) {
                        Ok(s) if s == *src => json!([]),
                        Ok(s) => json!([{"range":range(src,0,src.len()),"newText":s}]),
                        Err(e) => return Some(error(id, -32603, &e)),
                    }
                }
            }
            _ => return request.then(|| error(id, -32601, "method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
fn publish(uri: &str, diagnostics: Vec<Json>) -> Json {
    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":diagnostics}})
}
/// Serve one session. A host can supply its own initialization options
/// instead of requiring every editor to send the SDK during initialize.
pub fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    options: Option<&Json>,
) -> io::Result<bool> {
    let mut server = Server {
        cwd: std::env::current_dir()?.canonicalize()?,
        ..Server::default()
    };
    while let Some(bytes) = message(&mut input)? {
        let Ok(msg) = serde_json::from_slice::<Json>(&bytes) else {
            send(&mut output, error(&Json::Null, -32700, "invalid JSON"))?;
            continue;
        };
        if msg["method"] == "exit" {
            break;
        }
        if let Some(response) = server.respond(&msg, options) {
            send(&mut output, response)?;
        }
        for notification in server.queued.drain(..) {
            send(&mut output, notification)?;
        }
    }
    Ok(server.shutdown)
}
pub fn command() -> ExitCode {
    match serve(io::stdin().lock(), io::stdout().lock(), None) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("E405 {e}");
            ExitCode::FAILURE
        }
    }
}
