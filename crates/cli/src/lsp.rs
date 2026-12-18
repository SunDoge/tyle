//! Full-sync stdio server with in-memory overlays for read-only project loading.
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
    let Ok(spans) = source_spans(src) else {
        return json!([]);
    };
    let mut result = vec![];
    let mut depth = 0usize;
    let mut offset = 0;
    let (mut line, mut character) = (0, 0);
    for w in spans.windows(2) {
        let text = &src[w[0].start..w[0].end];
        let kind = match text {
            "{" | "(" | "[" => {
                depth += 1;
                continue;
            }
            "}" | ")" | "]" => {
                depth = depth.saturating_sub(1);
                continue;
            }
            "fn" => 12,
            "const" => 14,
            "struct" => 23,
            "interface" => 11,
            "enum" => 10,
            "module" => 2,
            "type" | "opaque" => 5,
            _ => continue,
        };
        let name = &src[w[1].start..w[1].end];
        if depth != 0 || !name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
            continue;
        }
        // Walk the buffer only once even if it contains thousands of symbols.
        for ch in src[offset..w[1].start].chars() {
            if ch == '\n' {
                line += 1;
                character = 0
            } else {
                character += ch.len_utf16()
            }
        }
        offset = w[1].start;
        let selection = json!({"start":{"line":line,"character":character},"end":{"line":line,"character":character+name.len()}});
        result.push(json!({"name":name,"kind":kind,"range":selection,"selectionRange":selection}));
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

#[derive(Default)]
struct Server {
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
        &self,
        root: &Path,
        host: bool,
    ) -> Result<(tyle_compiler::Project, Option<tyle_compiler::Diagnostic>), String> {
        project::analyze(
            &self.cwd,
            root,
            self.host.as_ref().filter(|_| host),
            &self.docs,
        )
    }

    fn diagnostics(&mut self, root: PathBuf, host: bool, uri: &str) -> Vec<Json> {
        let failure = match self.analyze(&root, host) {
            Ok((project, Some(diagnostic))) => {
                let location = project::location(&project, diagnostic.span);
                let target = location
                    .as_ref()
                    .and_then(|loc| loc["uri"].as_str())
                    .unwrap_or(uri)
                    .to_owned();
                let range = location.map_or_else(|| range("", 0, 0), |loc| loc["range"].clone());
                Some((
                    target,
                    json!({"range":range,"severity":1,"source":"tyle","code":diagnostic.code,"message":diagnostic.message}),
                ))
            }
            Ok((_, None)) => None,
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

    fn symbol(&self, uri: &str, position: &Json, complete: bool) -> Json {
        let empty = if complete { json!([]) } else { Json::Null };
        let Some((_, text)) = self.docs.get(uri) else {
            return empty;
        };
        let Some((scope, prefix, member)) = project::context(text, position) else {
            return empty;
        };
        let Some((root, host)) = self.entrypoint(uri) else {
            return empty;
        };
        let Some(file) = project::path(&self.cwd, uri) else {
            return empty;
        };
        let Ok((project, _)) = self.analyze(&root, host) else {
            return empty;
        };
        let Some(index) = project.index() else {
            return empty;
        };
        let file = file.to_string_lossy();
        let (exports, kind) = match scope {
            project::Scope::Prelude => (index.prelude_exports(&file), None),
            project::Scope::Namespace(qualifier) => {
                let exports = index.exports(&file, qualifier);
                if exports.is_empty() {
                    (index.variants(&file, qualifier), Some(20))
                } else {
                    (exports, None)
                }
            }
            project::Scope::Constructor { name, chain } => {
                let methods = index.constructor_methods(&file, &name);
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
                .map(|(name, _)| name)
                .collect();
            names.sort_unstable();
            return Json::Array(
                names
                    .into_iter()
                    .take(2048)
                    .map(|name| {
                        kind.map_or_else(
                            || json!({"label":name}),
                            |kind| json!({"label":name,"kind":kind}),
                        )
                    })
                    .collect(),
            );
        }
        exports
            .iter()
            .find(|(name, _)| name == member)
            .and_then(|(_, span)| project::location(&project, *span))
            .unwrap_or(Json::Null)
    }

    fn respond(&mut self, msg: &Json) -> Option<Json> {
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
                self.preludes = match preludes(&p["initializationOptions"]["preludes"]) {
                    Ok(map) => map,
                    Err(message) => return Some(error(id, -32602, &message)),
                };
                self.host =
                    match project::HostPrelude::read(&p["initializationOptions"]["projectPrelude"])
                    {
                        Ok(host) => host,
                        Err(message) => return Some(error(id, -32602, &message)),
                    };
                self.initialized = true;
                json!({"capabilities":{"positionEncoding":"utf-16","textDocumentSync":{"openClose":true,"change":1},"documentFormattingProvider":true,"documentSymbolProvider":true,"completionProvider":{"triggerCharacters":[":","."]},"definitionProvider":true},"serverInfo":{"name":"tyle"}})
            }
            "shutdown" if request => {
                self.shutdown = true;
                Json::Null
            }
            "textDocument/didClose" if !request => {
                let root = self.entrypoint(uri);
                self.docs.remove(uri)?;
                if let Some((root, host)) = root {
                    self.diagnostics(root, host, uri);
                }
                return Some(publish(uri, vec![]));
            }
            "textDocument/didOpen" | "textDocument/didChange" if !request => {
                let version = doc["version"].as_i64()?;
                let text = if method == "textDocument/didOpen" {
                    doc["text"].as_str()?
                } else {
                    if self.docs.get(uri)?.0 >= version {
                        return None;
                    }
                    let change = p["contentChanges"].as_array()?.last()?;
                    if change.get("range").is_some() {
                        return None;
                    }
                    change["text"].as_str()?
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
                let path = uri.split(['?', '#']).next().unwrap_or_default();
                let name = path.rsplit('/').next().unwrap_or_default();
                let prefix = self.preludes.get(name).map_or("", String::as_str);
                if prefix.len() + text.len() > MAX_BYTES
                    || total + uri.len() + text.len() > 16 * MAX_BYTES
                    || self.docs.len() >= 256 && !self.docs.contains_key(uri)
                {
                    self.docs.remove(uri);
                    diagnostics.push(json!({"range":range("",0,0),"severity":1,"source":"tyle","code":"E002","message":"language server document limit exceeded"}))
                } else {
                    self.docs.insert(uri.into(), (version, text.into()));
                    if let Some((root, host)) = self.entrypoint(uri) {
                        diagnostics = self.diagnostics(root, host, uri);
                    } else {
                        let source;
                        let input = if prefix.is_empty() {
                            text
                        } else {
                            source = format!("{prefix}{text}");
                            &source
                        };
                        if let Err(d) = compile(input.as_bytes()) {
                            let start = d.span.start.saturating_sub(prefix.len());
                            let end = d.span.end.saturating_sub(prefix.len());
                            diagnostics.push(json!({"range":range(text,start,end),"severity":1,"source":"tyle","code":d.code,"message":d.message}))
                        }
                    }
                }
                return Some(
                    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"version":version,"diagnostics":diagnostics}}),
                );
            }
            "textDocument/completion" | "textDocument/definition" if request => {
                self.symbol(uri, &p["position"], method == "textDocument/completion")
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
fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<bool> {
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
        if let Some(response) = server.respond(&msg) {
            send(&mut output, response)?
        }
    }
    Ok(server.shutdown)
}
pub fn command() -> ExitCode {
    if std::env::args_os().len() != 2 {
        return ExitCode::from(3);
    }
    match serve(io::stdin().lock(), io::stdout().lock()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("E405 {e}");
            ExitCode::FAILURE
        }
    }
}
