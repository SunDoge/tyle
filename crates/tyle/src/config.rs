//! Typed, one-shot configuration loading with explicit host capabilities.
use super::*;
use extension::{Expr, Expression, Statement};
use ir::Span;
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Tyle, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    pub path: String,
    pub message: String,
}
impl ValidationIssue {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ConfigLocation {
    pub span: Span,
    pub line: usize,
    pub column: usize,
}
#[derive(Debug)]
pub struct ConfigIssue {
    pub path: String,
    pub message: String,
    pub location: Option<ConfigLocation>,
}

#[derive(Debug, snafu::Snafu)]
pub enum ConfigError {
    #[snafu(display("{}: {source}", at(file, location)))]
    Load {
        file: String,
        location: Option<Box<ConfigLocation>>,
        source: BindError,
    },
    #[snafu(display("{}", describe(file, issues)))]
    Validation {
        file: String,
        issues: Vec<ConfigIssue>,
    },
}

fn at(file: &str, location: &Option<Box<ConfigLocation>>) -> String {
    match location {
        Some(loc) => format!("{file}:{}:{}", loc.line, loc.column),
        None => file.to_owned(),
    }
}

fn describe(file: &str, issues: &[ConfigIssue]) -> String {
    use std::fmt::Write;
    let mut text = format!("{file}: configuration rejected");
    for i in issues {
        text.push('\n');
        if let Some(loc) = &i.location {
            let _ = write!(text, "{file}:{}:{}: ", loc.line, loc.column);
        }
        let _ = write!(text, "{}: {}", i.path, i.message);
    }
    text
}

type Check<T> = Box<dyn FnOnce(&T, &mut Vec<ValidationIssue>)>;
/// Runs a typed `pub fn config` once. Only explicitly supplied Host bindings are accessible.
pub struct Config<T, A = ()> {
    host: Host,
    args: A,
    checks: Vec<Check<T>>,
}
impl<T: Tyle> Default for Config<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T: Tyle> Config<T> {
    pub fn new() -> Self {
        Self::from_host(Host::new())
    }
    pub fn from_host(host: Host) -> Self {
        Self {
            host: host.ty::<T>(),
            args: (),
            checks: vec![],
        }
    }
    pub fn context<C: Tyle>(self, context: C) -> Config<T, (C,)> {
        Config {
            host: self.host.ty::<C>(),
            args: (context,),
            checks: self.checks,
        }
    }
}

impl<T: for<'h> Read<'h>, A: Arguments> Config<T, A> {
    pub fn vfs(mut self, fs: impl vfs::Vfs + 'static) -> Self {
        self.host = self.host.vfs(fs);
        self
    }
    pub fn validate(mut self, check: impl FnOnce(&T, &mut Vec<ValidationIssue>) + 'static) -> Self {
        self.checks.push(Box::new(check));
        self
    }
    pub fn load(self, path: impl AsRef<Path>) -> Result<T, ConfigError> {
        let path = path.as_ref();
        let file = path.display().to_string();
        if self.host.fs.is_some() {
            let path = host::virtual_path(path).map_err(|source| ConfigError::Load {
                file,
                location: None,
                source,
            })?;
            return self.evaluate(path.into(), None);
        }
        let src = Host::read_source(path).map_err(|source| ConfigError::Load {
            location: None,
            file: file.clone(),
            source,
        })?;
        self.evaluate(file, Some(&src))
    }
    pub fn load_str(self, src: &str) -> Result<T, ConfigError> {
        self.evaluate("<config>".into(), Some(src))
    }
    fn evaluate(self, file: String, input: Option<&str>) -> Result<T, ConfigError> {
        let mut compiler = extension::Compiler::default();
        compiler
            .register_function("config", SourceMap)
            .map_err(|e| ConfigError::Load {
                file: file.clone(),
                location: None,
                source: e.into(),
            })?;
        let mut project = Project::default();
        let build = match input {
            Some(src) => self.host.compile_with(&compiler, src),
            None => self.host.build_vfs(&mut project, &compiler, &file),
        };
        let err = |source| {
            let span = match &source {
                BindError::Compile { source } => Some(source.span),
                BindError::Link { source } if source.span != Span::default() => Some(source.span),
                _ => None,
            };
            let mut name = file.clone();
            let location = span.and_then(|span| {
                let (src, span) = if let Some((path, bytes, local)) = project.locate(span) {
                    name = path.into();
                    (std::str::from_utf8(bytes).ok()?, local)
                } else {
                    (input?, span)
                };
                src.get(span.start..span.end)?;
                let prefix = &src[..span.start];
                let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
                let column = prefix.rsplit('\n').next()?.chars().count() + 1;
                Some(Box::new(ConfigLocation { span, line, column }))
            });
            ConfigError::Load {
                file: name,
                location,
                source,
            }
        };
        let (script, mut artifacts) = build.map_err(err)?;
        let (origin, mut locations) = artifacts.take::<SourceMap>("config").unwrap_or_default();
        // Resolve the signature before execution. A failing script must never run twice.
        let result = if script
            .module()
            .function::<A, Result<T, Vec<ValidationIssue>>>("config")
            .is_ok()
        {
            script.call::<Result<T, Vec<ValidationIssue>>>("config", self.args, script.fuel)
        } else {
            script.call::<T>("config", self.args, script.fuel).map(Ok)
        }
        .map_err(|e| err(e.into()))?;
        let errors = match result {
            Ok(value) => {
                let mut errors = vec![];
                for check in self.checks {
                    check(&value, &mut errors);
                }
                if errors.is_empty() {
                    return Ok(value);
                }
                errors
            }
            Err(errors) => errors,
        };
        let (file, src) = if let Some((path, bytes, _)) = project.locate(origin) {
            for span in locations.values_mut() {
                if let Some((_, _, local)) = project.locate(*span) {
                    *span = local;
                }
            }
            (
                path.to_owned(),
                std::str::from_utf8(bytes).unwrap_or_default(),
            )
        } else {
            (file, input.unwrap_or_default())
        };
        // Walk source once, including when many invalid values share one long line.
        let mut sites: Vec<_> = locations.into_iter().collect();
        sites.sort_unstable_by_key(|(_, span)| span.start);
        let (mut prev, mut line, mut column) = (0, 1, 1);
        let mut positions = BTreeMap::new();
        for (path, span) in sites {
            if src.get(span.start..span.end).is_none() {
                continue;
            }
            for ch in src[prev..span.start].chars() {
                if ch == '\n' {
                    line += 1;
                    column = 1;
                } else {
                    column += 1;
                }
            }
            prev = span.start;
            positions.insert(path, ConfigLocation { span, line, column });
        }
        let issues = errors
            .into_iter()
            .map(|ValidationIssue { path, message }| {
                let location = positions.get(&path).copied();
                ConfigIssue {
                    path,
                    message,
                    location,
                }
            })
            .collect();
        Err(ConfigError::Validation { file, issues })
    }
}

// Keep only unambiguous paths. Dynamic branches and spread lengths do not
// identify a unique source expression without tracing execution.
struct SourceMap;
type Locations = BTreeMap<String, Span>;
impl extension::Extension for SourceMap {
    const ATTRIBUTE: &'static str = "config_source";
    type Artifact = (Span, Locations);
    fn extract(&self, f: extension::FunctionView<'_>) -> Result<Self::Artifact, Diagnostic> {
        let mut map = Locations::new();
        if let Some((last, prefix)) = f.body.split_last()
            && prefix
                .iter()
                .all(|s| matches!(s.kind, Statement::Bind(..) | Statement::Const(..)))
            && let Statement::Tail(e) | Statement::Return(e) = &last.kind
        {
            collect(e, "", &mut map);
        }
        Ok((f.span, map))
    }
}
fn collect(e: &Expr<'_>, path: &str, map: &mut Locations) {
    use Expression::*;
    if path.len() > 1024 {
        return;
    }
    map.insert(
        if path.is_empty() {
            "$".into()
        } else {
            path.into()
        },
        e.span,
    );
    match &e.kind {
        Construct(_, v, _, fields, _) if v.text == "Ok" && fields.len() == 1 => {
            collect(&fields[0].1, path, map)
        }
        Record(fields, _) | Update(_, _, fields, _) | Construct(_, _, _, fields, _) => {
            for (label, value) in fields {
                if let Some(label) = label {
                    let sep = if path.is_empty() { "" } else { "." };
                    collect(value, &format!("{path}{sep}{}", label.text), map);
                }
            }
        }
        Array(items, None) => {
            for (i, item) in items.iter().enumerate() {
                if matches!(item.kind, Spread(_)) {
                    break;
                }
                collect(item, &format!("{path}[{i}]"), map);
            }
        }
        MapLiteral(_, entries) => {
            for (k, v) in entries.iter().rev() {
                let Some(Expr {
                    kind: Data(Type::Str, key),
                    ..
                }) = k
                else {
                    break;
                };
                if let Ok(key) = std::str::from_utf8(key) {
                    collect(v, &format!("{path}[{key:?}]"), map);
                }
            }
        }
        _ => {}
    }
}
