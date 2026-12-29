//! Host-supplied package graph. Files keep their original byte offsets in
//! disjoint intervals so neither qualification nor expansion rewrites spans.
use super::*;
use bumpalo::Bump;
use std::collections::{BTreeMap, BTreeSet};
mod plan;
mod syntax;
pub use plan::{PackagePlan, PackageUnit};

pub type Sources = Vec<(String, Vec<u8>)>;
/// Resolve a file-local specifier to a canonical package identity. The loader
/// defines the specifier syntax and decides which packages are accessible.
/// The compiler performs no I/O.
pub trait Loader {
    /// Preserve public struct and enum names of a trusted SDK for the host ABI.
    /// These names must be unique and still require a qualified import.
    fn host_types(&self, _id: &str) -> bool {
        false
    }

    fn resolve(&mut self, from: &str, specifier: &str) -> std::result::Result<String, String>;
    fn load(&mut self, id: &str) -> std::result::Result<Sources, String>;
}
/// A statically discovered, independently callable zero-argument test entry.
#[derive(Debug, Clone)]
pub struct TestCase {
    pub id: String,
    pub function: String,
    pub case: Option<String>,
    pub ignored: bool,
    pub span: Span,
    pub arguments: Vec<TestArgument>,
}
#[derive(Debug, Clone)]
pub struct TestArgument {
    pub name: Option<String>,
    /// Source spelling, never evaluated during discovery.
    pub source: String,
}

#[derive(Default)]
pub struct Project {
    source_name: Option<String>,
    target: Target,
    files: Vec<File>,
    tests: Vec<(String, Span)>,
    cases: Vec<TestCase>,
    end: usize,
    syntax_cache: Option<syntax::Cache>,
    cache: Option<Box<lower::Session>>,
    #[cfg(feature = "incremental")]
    stats: IncrementalStats,
    index: Option<ProjectIndex>,
}

/// Public names and file-local module bindings from the most recent analysis.
#[derive(Default)]
pub struct ProjectIndex {
    locals: Locals,
    unused_imports: BTreeMap<usize, (Span, String)>,
    receivers: BTreeMap<Type, Vec<(String, Span, bool)>>,
    names: BTreeMap<Type, String>,
    exports: BTreeMap<String, Vec<(String, Span)>>,
    aliases: BTreeMap<String, BTreeMap<String, String>>,
    selected: BTreeMap<String, BTreeMap<String, (String, String)>>,
    selections: BTreeMap<String, Vec<(String, Span)>>,
    prelude: Option<String>,
    entry_files: BTreeSet<String>,
    variants: BTreeMap<String, BTreeMap<String, Vec<(String, Span)>>>,
    methods: BTreeMap<String, BTreeMap<String, Vec<(String, Span)>>>,
    returns: BTreeMap<String, BTreeMap<String, String>>,
}

impl ProjectIndex {
    /// Named let bindings with no resolved references in any checked specialization.
    pub fn unused_bindings(&self) -> impl Iterator<Item = (Span, &str)> {
        self.locals
            .bindings
            .iter()
            .filter(|(key, _)| !self.locals.used.contains(key))
            .map(|(_, (span, name))| (*span, name.as_str()))
    }
    pub fn unused_imports(&self) -> impl Iterator<Item = (Span, &str)> {
        self.unused_imports
            .values()
            .map(|(span, name)| (*span, name.as_str()))
    }
    /// First unreachable statement of each dead suffix, before IR truncation.
    pub fn unreachable_statements(&self) -> impl Iterator<Item = Span> + '_ {
        self.locals.unreachable.values().copied()
    }

    pub fn exports(&self, file: &str, alias: &str) -> &[(String, Span)] {
        self.aliases
            .get(file)
            .and_then(|scope| scope.get(alias))
            .and_then(|package| self.exports.get(package))
            .map_or(&[], Vec::as_slice)
    }

    /// File-local names introduced by selective imports and their original declarations.
    pub fn selections(&self, file: &str) -> &[(String, Span)] {
        self.selections.get(file).map_or(&[], Vec::as_slice)
    }
    pub fn prelude_exports(&self, file: &str) -> &[(String, Span)] {
        self.package(file, "")
            .and_then(|id| self.exports.get(id))
            .map_or(&[], Vec::as_slice)
    }

    fn symbol<'a>(&'a self, file: &str, qualified: &'a str) -> Option<(&'a str, &'a str)> {
        if let Some((id, name)) = self
            .selected
            .get(file)
            .and_then(|names| names.get(qualified))
        {
            return Some((id, name));
        }
        let (alias, name) = qualified.rsplit_once("::").unwrap_or(("", qualified));
        Some((self.package(file, alias)?, name))
    }

    pub fn variants(&self, file: &str, qualifier: &str) -> &[(String, Span)] {
        self.symbol(file, qualifier)
            .and_then(|(id, name)| self.variants.get(id)?.get(name))
            .map_or(&[], Vec::as_slice)
    }

    pub fn type_methods(&self, file: &str, qualified: &str) -> &[(String, Span)] {
        self.symbol(file, qualified)
            .and_then(|(id, name)| self.methods.get(id)?.get(name))
            .map_or(&[], Vec::as_slice)
    }
    /// Complete methods on a known package constructor's return type.
    pub fn constructor_methods(&self, file: &str, constructor: &str) -> &[(String, Span)] {
        let Some((id, name)) = self.symbol(file, constructor) else {
            return &[];
        };
        self.returns
            .get(id)
            .and_then(|functions| functions.get(name))
            .and_then(|ty| self.methods.get(id)?.get(ty))
            .map_or(&[], Vec::as_slice)
    }

    fn package<'a>(&'a self, file: &str, alias: &str) -> Option<&'a str> {
        if alias.is_empty() {
            return self
                .prelude
                .as_deref()
                .filter(|_| self.entry_files.contains(file));
        }
        self.aliases.get(file)?.get(alias).map(String::as_str)
    }

    fn declaration(&mut self, package: &str, group: &[Token<'_>]) {
        let head = group[0];
        let name = group[1];
        if head.text == "impl" {
            let mut depth = 0;
            for (i, token) in group.iter().enumerate().skip(2) {
                match token.text {
                    "{" => depth += 1,
                    "}" => depth -= 1,
                    "fn" if depth == 1 && token.public => {
                        let method = group[i + 1];
                        self.methods
                            .entry(package.into())
                            .or_default()
                            .entry(name.text.into())
                            .or_default()
                            .push((method.text.into(), method.span));
                    }
                    _ => {}
                }
            }
        } else if head.text == "enum" && head.public {
            let Some(start) = group.iter().position(|token| token.text == "{") else {
                return;
            };
            let mut depth = 0;
            let mut next = true;
            for token in &group[start + 1..] {
                match token.text {
                    "}" if depth == 0 => break,
                    "{" | "(" | "[" => depth += 1,
                    "}" | ")" | "]" => depth -= 1,
                    "," if depth == 0 => next = true,
                    spelling if next && depth == 0 && valid(spelling) => {
                        self.variants
                            .entry(package.into())
                            .or_default()
                            .entry(name.text.into())
                            .or_default()
                            .push((spelling.into(), token.span));
                        next = false;
                    }
                    _ => {}
                }
            }
        } else if head.text == "fn" && head.public {
            let mut parens = 0;
            for (i, token) in group.iter().enumerate().skip(2) {
                match token.text {
                    "(" => parens += 1,
                    ")" => parens -= 1,
                    "->" if parens == 0 => {
                        if let Some(result) = group.get(i + 1).filter(|token| valid(token.text)) {
                            self.returns
                                .entry(package.into())
                                .or_default()
                                .insert(name.text.into(), result.text.into());
                        }
                        break;
                    }
                    "{" if parens == 0 => break,
                    _ => {}
                }
            }
        }
    }
}
struct File {
    path: String,
    bytes: Vec<u8>,
    start: usize,
    package: String,
}
pub(crate) struct ImportBinding<'a> {
    pub local: &'a str,
    pub member: Option<Token<'a>>,
    span: Span,
}
struct ResolvedImport<'a> {
    target: &'a str,
    member: Option<Token<'a>>,
    span: Span,
}
struct Unit<'a> {
    host_types: bool,
    package: String,
    file_index: usize,
    aliases: BTreeMap<&'a str, ResolvedImport<'a>>,
    groups: Vec<Vec<Token<'a>>>,
}
struct Graph<'a> {
    extensions: Option<&'a extension::Compiler>,
    target: Target,
    arena: &'a Bump,
    units: Vec<Unit<'a>>,
    loaded: BTreeSet<String>,
    visiting: BTreeSet<String>,
    tokens: usize,
    entry: &'a str,
}
fn error(s: Span, msg: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: "E250",
        message: msg.into().into(),
        span: s,
    }
}
pub(crate) fn private(s: Span, name: &str) -> Diagnostic {
    Diagnostic {
        code: "E251",
        message: format!("private or unknown declaration {name}").into(),
        span: s,
    }
}
pub fn valid(name: &str) -> bool {
    name.as_bytes().first().is_some_and(|&b| ident(b))
        && name != "_"
        && !keyword(name)
        && !intrinsic(name)
        && builtin(name).is_none()
        && name.bytes().all(|b| ident(b) || b.is_ascii_digit())
}
fn package_import<'a>(
    group: &[Token<'a>],
    arena: &'a Bump,
) -> Result<(String, Vec<ImportBinding<'a>>)> {
    let start = group[0];
    if start.attribute.is_some() {
        return Err(attribute::misplaced(start.span));
    }
    let invalid = || {
        error(
            start.span,
            r#"expected import "specifier" [as alias | ::{item, ...}];"#,
        )
    };
    let mut bindings = vec![];
    let (literal, alias) = match group {
        [_, literal, sep, open, items @ .., close, _]
            if sep.text == "::" && open.text == "{" && close.text == "}" && !items.is_empty() =>
        {
            let mut rest = items;
            while let [member, tail @ ..] = rest {
                let local;
                (local, rest) = match tail {
                    [rename, alias, next @ ..] if rename.text == "as" => (alias, next),
                    _ => (member, tail),
                };
                if !valid(member.text) || !valid(local.text) {
                    return Err(invalid());
                }
                bindings.push(ImportBinding {
                    local: local.text,
                    member: Some(*member),
                    span: local.span,
                });
                if let [comma, next @ ..] = rest {
                    if comma.text != "," {
                        return Err(invalid());
                    }
                    rest = next;
                }
            }
            (literal, None)
        }
        [_, literal, _] => (literal, None),
        [_, literal, binding, alias, _] if binding.text == "as" && valid(alias.text) => {
            (literal, Some(alias.text))
        }
        _ => return Err(invalid()),
    };
    if !literal.text.starts_with('"') {
        return Err(invalid());
    }
    let specifier: String = serde_json::from_str(literal.text)
        .map_err(|_| error(literal.span, "invalid module specifier string"))?;
    if specifier.is_empty() || specifier.chars().any(char::is_control) {
        return Err(error(
            literal.span,
            "expected a nonempty module specifier without control characters",
        ));
    }
    if !bindings.is_empty() {
        return Ok((specifier, bindings));
    }
    let alias = match alias {
        Some(alias) => alias,
        None => {
            let name = specifier.rsplit('/').next().unwrap();
            if !valid(name) {
                return Err(error(
                    literal.span,
                    "cannot derive a package name from the specifier, add an alias with as",
                ));
            }
            arena.alloc_str(name)
        }
    };
    bindings.push(ImportBinding {
        local: alias,
        member: None,
        span: start.span,
    });
    Ok((specifier, bindings))
}
impl Project {
    /// Set the label embedded by dbg in single-file compilations.
    pub fn set_source_name(&mut self, name: impl Into<String>) {
        self.source_name = Some(name.into());
    }
    /// Cached tokens already contain the resolved pointer-width aliases.
    pub fn set_target(&mut self, target: Target) {
        if self.target != target {
            self.reset();
            self.target = target;
            #[cfg(feature = "incremental")]
            if let Some(cache) = self.cache.as_mut() {
                **cache = Default::default();
            }
            if let Some(cache) = &mut self.syntax_cache {
                *cache = syntax::Cache::default();
            }
        }
    }

    pub fn enable_index(&mut self) {
        self.index = Some(ProjectIndex::default());
    }

    /// Move the latest analysis (including source locations and the index)
    /// out of this project, retaining its target and compilation caches for reuse.
    pub fn take_analysis(&mut self) -> Self {
        let mut result = std::mem::take(self);
        self.target = result.target;
        self.syntax_cache = result.syntax_cache.take();
        self.cache = result.cache.take();
        if result.index.is_some() {
            self.enable_index();
        }
        result
    }

    pub fn index(&self) -> Option<&ProjectIndex> {
        self.index.as_ref()
    }

    /// Cache imported syntax, entry siblings when indexed, and the last
    /// standalone file's normalized token prefix within fixed size limits.
    /// Every compilation still resolves imports and checks their types.
    pub fn with_syntax_cache() -> Self {
        Self {
            syntax_cache: Some(syntax::Cache::default()),
            ..Self::default()
        }
    }

    /// Reuse file syntax and checked IR for unchanged packages.
    #[cfg(feature = "incremental")]
    pub fn incremental() -> Self {
        Self {
            cache: Some(Box::default()),
            ..Self::with_syntax_cache()
        }
    }
    #[cfg(feature = "incremental")]
    pub fn incremental_stats(&self) -> &IncrementalStats {
        &self.stats
    }
    /// Number of standalone tokens reused in the most recent compile_file.
    pub fn reused_tokens(&self) -> usize {
        self.syntax_cache
            .as_ref()
            .map_or(0, |cache| cache.prefix.reused)
    }
    /// Number of complete files reused during the last project compilation.
    pub fn syntax_cache_hits(&self) -> usize {
        self.syntax_cache.as_ref().map_or(0, |cache| cache.hits)
    }

    fn reset(&mut self) {
        #[cfg(feature = "incremental")]
        if let Some(cache) = self.cache.as_deref_mut() {
            self.stats = Default::default();
            cache.begin();
        }
        self.files.clear();
        self.tests.clear();
        self.cases.clear();
        self.end = 0;
        if let Some(index) = &mut self.index {
            *index = ProjectIndex::default();
        }
        if let Some(cache) = &mut self.syntax_cache {
            cache.hits = 0;
            cache.prefix.reused = 0;
        }
    }

    fn file(&self, span: Span) -> Option<&File> {
        let index = self.files.partition_point(|f| f.start <= span.start);
        self.files.get(index.checked_sub(1)?)
    }
    /// Source files loaded by the last package compilation, in load order.
    /// Standalone compile_file borrows its input and retains no file copy.
    pub fn sources(&self) -> impl Iterator<Item = (&str, &[u8], usize)> {
        self.files
            .iter()
            .map(|f| (f.path.as_str(), f.bytes.as_slice(), f.start))
    }

    pub fn locate(&self, span: Span) -> Option<(&str, &[u8], Span)> {
        let file = self.file(span)?;
        let local = |n: usize| n.saturating_sub(file.start).min(file.bytes.len());
        Some((
            &file.path,
            &file.bytes,
            Span {
                start: local(span.start),
                end: local(span.end),
            },
        ))
    }
    /// Resolve a local identifier at its first byte to a declaration and
    /// inferred type. Offsets are file-relative. Use None for compile_file.
    pub fn local_at(&self, path: Option<&str>, byte: usize) -> Option<(Span, &str)> {
        let index = self.index.as_ref()?;
        let base = match path {
            Some(path) => {
                self.files
                    .iter()
                    .find(|f| f.path == path && byte < f.bytes.len())?
                    .start
            }
            None if self.files.is_empty() => 0,
            None => return None,
        };
        let (span, ty) = (*index.locals.positions.get(&base.checked_add(byte)?)?)?;
        let local = Span {
            start: span.start.checked_sub(base)?,
            end: span.end.checked_sub(base)?,
        };
        Some((local, index.names.get(&ty)?))
    }
    /// Resolve methods using the same inferred receiver type and package
    /// visibility as the body checker. None denotes an incomplete expression.
    pub fn receiver_methods(&self, path: Option<&str>, byte: usize) -> Option<Vec<(&str, Span)>> {
        let index = self.index.as_ref()?;
        let file = match path {
            Some(path) => Some(
                self.files
                    .iter()
                    .find(|f| f.path == path && byte < f.bytes.len())?,
            ),
            None if self.files.is_empty() => None,
            None => return None,
        };
        let offset = byte.checked_add(file.map_or(0, |f| f.start))?;
        let (_, ty) = (*index.locals.positions.get(&offset)?)?;
        Some(
            index
                .receivers
                .get(&ty)
                .into_iter()
                .flatten()
                .filter(|(_, span, public)| {
                    *public
                        || file.is_none_or(|f| {
                            self.file(*span).is_some_and(|d| d.package == f.package)
                        })
                })
                .map(|(name, span, _)| (name.as_str(), *span))
                .collect(),
        )
    }
    /// Include ignored cases and their metadata. The id is also the VM entry name.
    pub fn test_cases(&self) -> &[TestCase] {
        &self.cases
    }

    /// Runnable cases, excluding ignored tests.
    pub fn tests(&self) -> &[(String, Span)] {
        &self.tests
    }
    pub fn compile_file(&mut self, bytes: &[u8], require_main: bool) -> Result<VerifiedModule> {
        let arena = Bump::new();
        let checked = self.check_file(bytes, &arena, Registry::default(), None)?;
        self.finish(checked, require_main, None, bytes)
    }

    /// Compile directly for an IR consumer without building VM dispatch tables.
    pub fn compile_file_ir(&mut self, bytes: &[u8], require_main: bool) -> Result<VerifiedIr> {
        let arena = Bump::new();
        let checked = self.check_file(bytes, &arena, Registry::default(), None)?;
        self.finish_ir(checked, require_main, None, bytes)
    }

    pub(crate) fn check_file<'a>(
        &mut self,
        bytes: &'a [u8],
        arena: &'a Bump,
        registry: Registry,
        extensions: Option<&extension::Compiler>,
    ) -> Result<Checked<'a>> {
        self.reset();
        let source = crate::source_text(bytes)?;
        let mut tokens = match &mut self.syntax_cache {
            Some(cache) => cache.prefix.lex(source, arena, self.target)?,
            None => source_tokens(source, arena, self.target)?,
        };
        debug::annotate(
            &mut tokens,
            source,
            self.source_name.as_deref().unwrap_or("<script>"),
            arena,
        )?;
        let result = expand::expand(
            tokens,
            registry,
            arena,
            extensions,
            expand::Analysis {
                indexed: self.index.is_some(),
                cache: None,
            },
        )?;
        #[cfg(feature = "incremental")]
        if let Some(session) = self.cache.as_mut() {
            session.stats.checked = result.functions.len();
        }
        Ok(result)
    }
    pub fn compile(
        &mut self,
        entry: &str,
        loader: &mut dyn Loader,
        require_main: bool,
    ) -> Result<VerifiedModule> {
        self.compile_project(entry, loader, require_main, None)
    }

    /// Compile a package graph directly to verified IR for a non-VM backend.
    pub fn compile_ir(
        &mut self,
        entry: &str,
        loader: &mut dyn Loader,
        require_main: bool,
    ) -> Result<VerifiedIr> {
        let arena = Bump::new();
        let checked = self.check_project(entry, loader, None, &arena, None)?;
        self.finish_ir(checked, require_main, Some(entry), &[])
    }

    /// Load a host-supplied prelude package. Its exported names are available
    /// unqualified in the entry and retain their identities across imports.
    pub fn compile_with_prelude(
        &mut self,
        entry: &str,
        loader: &mut dyn Loader,
        require_main: bool,
        prelude: &str,
    ) -> Result<VerifiedModule> {
        if entry == prelude {
            return Err(error(
                Span::default(),
                "entry and prelude must be distinct packages",
            ));
        }
        self.compile_project(entry, loader, require_main, Some(prelude))
    }

    fn compile_project(
        &mut self,
        entry: &str,
        loader: &mut dyn Loader,
        require_main: bool,
        prelude: Option<&str>,
    ) -> Result<VerifiedModule> {
        let arena = Bump::new();
        let checked = self.check_project(entry, loader, prelude, &arena, None)?;
        self.finish(checked, require_main, Some(entry), &[])
    }

    pub(crate) fn check_project<'a>(
        &mut self,
        entry: &'a str,
        loader: &mut dyn Loader,
        prelude: Option<&str>,
        arena: &'a Bump,
        extensions: Option<&'a extension::Compiler>,
    ) -> Result<Checked<'a>> {
        self.reset();
        let mut graph = Graph {
            extensions,
            target: self.target,
            arena,
            units: vec![],
            loaded: BTreeSet::new(),
            visiting: BTreeSet::new(),
            tokens: 0,
            entry,
        };
        if let Some(prelude) = prelude {
            // The entry implicitly imports the prelude.
            graph.visiting.insert(entry.into());
            graph.load(self, loader, prelude, Span::default())?;
            graph.visiting.remove(entry);
        }
        graph.load(self, loader, entry, Span::default())?;
        graph.link(self, entry, prelude)
    }
    fn finish(
        &mut self,
        checked: Checked,
        require_main: bool,
        entry: Option<&str>,
        source: &[u8],
    ) -> Result<VerifiedModule> {
        let ir = self.finish_ir(checked, require_main, entry, source)?;
        Ok(self.lower_verified(ir))
    }
    fn finish_ir(
        &mut self,
        checked: Checked,
        require_main: bool,
        entry: Option<&str>,
        source: &[u8],
    ) -> Result<VerifiedIr> {
        if let (Some(index), Some(locals)) = (&mut self.index, checked.locals.as_ref()) {
            for &(_, ty) in locals.positions.values().flatten() {
                index.receivers.entry(ty).or_insert_with(|| {
                    checked
                        .types
                        .methods(ty)
                        .map(|m| (m.name.clone(), m.span, m.public))
                        .collect()
                });
                index
                    .names
                    .entry(ty)
                    .or_insert_with(|| checked.types.name(ty).to_owned());
            }
        }
        let mut checked = checked;
        if let Some(index) = &mut self.index {
            index.locals = checked.locals.take().unwrap_or_default();
        }
        let cases: Vec<_> = checked
            .functions
            .iter()
            .filter(|f| {
                f.test
                    && entry.is_none_or(|root| {
                        self.file(f.name.span)
                            .is_some_and(|file| file.package == root)
                    })
            })
            .map(|f| self.describe_test(f, source))
            .collect::<Result<_>>()?;
        let (ir, _) = crate::finish_with(checked, require_main, |_, _| Ok(()))?;
        #[cfg(feature = "incremental")]
        if let Some(cache) = self.cache.as_ref() {
            self.stats = cache.stats.clone();
        }
        self.tests = cases
            .iter()
            .filter(|c| !c.ignored)
            .map(|c| (c.id.clone(), c.span))
            .collect();
        self.cases = cases;
        Ok(ir)
    }
    pub(crate) fn lower_verified(&mut self, ir: VerifiedIr) -> VerifiedModule {
        #[cfg(feature = "incremental")]
        if let Some(cache) = self.cache.as_ref() {
            self.stats = cache.stats.clone();
        }
        VerifiedModule::from_ir(ir)
    }
    fn describe_test(&self, f: &Decl, source: &[u8]) -> Result<TestCase> {
        let id = f.name.text;
        let mut result = TestCase {
            id: id.into(),
            function: id.into(),
            case: None,
            ignored: f.ignored,
            span: f.name.span,
            arguments: vec![],
        };
        if f.case {
            let [
                Stmt {
                    kind:
                        Statement::Return(Expr {
                            kind: Expression::Call(target, args),
                            ..
                        }),
                    ..
                },
            ] = f.body.as_slice()
            else {
                return Err(syntax(f.name.span));
            };
            result.function = (*target).into();
            let suffix = id.strip_prefix(target).ok_or_else(|| syntax(f.name.span))?;
            result.case = Some(
                suffix
                    .trim_start_matches("::")
                    .trim_matches(['[', ']'])
                    .into(),
            );
            for arg in args {
                let (name, expr) = match &arg.kind {
                    Expression::NamedArg(name, value) => {
                        (Some(name.text.to_owned()), value.as_ref())
                    }
                    _ => (None, arg),
                };
                let (_, bytes, span) = self.locate(expr.span).unwrap_or(("", source, expr.span));
                let raw = bytes
                    .get(span.start..span.end)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .ok_or_else(|| syntax(expr.span))?;
                result.arguments.push(TestArgument {
                    name,
                    source: raw.into(),
                });
            }
        }
        Ok(result)
    }
}
impl<'a> Graph<'a> {
    fn load(
        &mut self,
        project: &mut Project,
        loader: &mut dyn Loader,
        id: &str,
        at: Span,
    ) -> Result<()> {
        if self.loaded.contains(id) {
            return Ok(());
        }
        if id.is_empty()
            || id.len() > 192
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b))
        {
            return Err(error(at, "invalid canonical package identity"));
        }
        if self.visiting.len() >= 32 || self.loaded.len() + self.visiting.len() >= 128 {
            return Err(limit(at));
        }
        if !self.visiting.insert(id.into()) {
            return Err(error(at, format!("package cycle through {id}")));
        }
        let mut files = loader.load(id).map_err(|m| error(at, m))?;
        if files.is_empty() {
            return Err(error(at, format!("no .tyl sources for {id}")));
        }
        if files.len() > 1024 - project.files.len() {
            return Err(limit(at));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        if files.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(error(at, "duplicate source path"));
        }
        for (path, bytes) in files {
            let start = project.end;
            project.end = start
                .checked_add(bytes.len())
                .filter(|n| *n <= MAX_BYTES)
                .ok_or_else(|| limit(at))?
                + 1;
            if project.files.len() >= 1024 {
                return Err(limit(at));
            }
            let file_index = project.files.len();
            project.files.push(File {
                path,
                bytes,
                start,
                package: id.into(),
            });
            let file = project.files.last().unwrap();
            let cache = if self.extensions.is_some()
                || (id == self.entry && project.index.is_none() && project.cache.is_none())
            {
                None
            } else {
                project.syntax_cache.as_mut()
            };
            let mut groups = self.groups(file, cache, at)?;
            let mut aliases = BTreeMap::new();
            for group in groups.extract_if(.., |g| g[0].text == "import" && g[1].text != "fn") {
                let span = group[0].span;
                let (specifier, bindings) = package_import(&group, self.arena)?;
                let target = loader.resolve(id, &specifier).map_err(|m| error(span, m))?;
                self.load(project, loader, &target, span)?;
                let target = &*self.arena.alloc_str(&target);
                for binding in bindings {
                    let alias = binding.local;
                    if aliases
                        .insert(
                            alias,
                            ResolvedImport {
                                target,
                                member: binding.member,
                                span: binding.span,
                            },
                        )
                        .is_some()
                    {
                        return Err(error(
                            binding.span,
                            format!(
                                "duplicate package binding {alias}, use as to rename the import"
                            ),
                        ));
                    }
                }
            }
            self.units.push(Unit {
                host_types: loader.host_types(id),
                package: id.to_owned(),
                file_index,
                aliases,
                groups,
            });
        }
        self.visiting.remove(id);
        self.loaded.insert(id.into());
        Ok(())
    }

    fn groups(
        &mut self,
        file: &File,
        mut cache: Option<&mut syntax::Cache>,
        at: Span,
    ) -> Result<Vec<Vec<Token<'a>>>> {
        if let Some(cache) = cache.as_mut()
            && let Some((count, groups)) =
                cache.get(file, self.arena, MAX_TOKENS - self.tokens, at)?
        {
            self.tokens += count;
            return Ok(groups);
        }
        let source = std::str::from_utf8(&file.bytes).map_err(|e| {
            let n = file.start + e.valid_up_to();
            diag(
                "E001",
                "invalid UTF-8",
                Span {
                    start: n,
                    end: n + e.error_len().unwrap_or(file.bytes.len() - e.valid_up_to()),
                },
            )
        })?;
        let relocate = |mut diagnostic: Diagnostic| {
            syntax::shift_span(&mut diagnostic.span, file.start);
            diagnostic
        };
        let mut tokens = source_tokens(self.arena.alloc_str(source), self.arena, self.target)
            .map_err(relocate)?;
        debug::annotate(&mut tokens, source, &file.path, self.arena).map_err(relocate)?;
        let count = tokens.len();
        if count > MAX_TOKENS - self.tokens {
            return Err(limit(at));
        }
        self.tokens += count;
        tokens.pop();
        let mut groups = expand::explicit_results(tokens)
            .and_then(|tokens| project_groups(tokens, self.arena, self.extensions))
            .map_err(relocate)?;
        if let Some(cache) = cache
            && count <= syntax::MAX_FILE_TOKENS
        {
            cache.insert(file, count, &groups);
        }
        for token in groups.iter_mut().flatten() {
            syntax::shift_token(token, file.start, self.arena);
        }
        Ok(groups)
    }
}

// Project-only visibility markers on types, fields and methods. The ordinary
// single-file parser retains its pub fn and pub const grammar.
fn project_groups<'a>(
    mut tokens: Vec<Token<'a>>,
    arena: &'a Bump,
    extensions: Option<&extension::Compiler>,
) -> Result<Vec<Vec<Token<'a>>>> {
    let mut depth = 0usize;
    let mut write = 0;
    for i in 0..tokens.len() {
        let t = tokens[i];
        match t.text {
            "{" => depth += 1,
            "}" => depth = depth.checked_sub(1).ok_or_else(|| syntax(t.span))?,
            "pub" => {
                let next = tokens.get(i + 1).ok_or_else(|| syntax(t.span))?;
                if depth == 1
                    && next.text == "import"
                    && tokens.get(i + 2).is_some_and(|t| t.text == "fn")
                {
                    tokens[i + 2].public = true;
                    continue;
                }
                if depth == 0 && matches!(next.text, "fn" | "const") {
                    // Keep the ordinary declaration checks.
                } else if !next.public
                    && ((depth == 0
                        && matches!(
                            next.text,
                            "struct" | "enum" | "interface" | "opaque" | "type"
                        ))
                        || (depth == 1
                            && (next.text == "fn"
                                || (valid(next.text)
                                    && tokens.get(i + 2).is_some_and(|t| t.text == ":")))))
                {
                    tokens[i + 1].public = true;
                    continue;
                } else {
                    return Err(syntax(t.span));
                }
            }
            _ => {}
        }
        tokens[write] = t;
        write += 1;
    }
    tokens.truncate(write);
    expand::group_with(&tokens, arena, extensions)
}

#[derive(Clone, Copy)]
struct Symbol<'a> {
    span: Span,
    full: &'a str,
    public: bool,
    is_type: bool,
    function: bool,
}
type Symbols<'a> = BTreeMap<&'a str, Symbol<'a>>;
fn declaration(g: &[Token]) -> Option<usize> {
    match g[0].text {
        "impl" => None,
        "import" => Some(2),
        _ => Some(1),
    }
}
#[derive(Default)]
struct Access<'a> {
    owners: BTreeMap<&'a str, String>,
    fields: BTreeSet<(&'a str, &'a str)>,
    methods: BTreeSet<String>,
}
impl<'a> Access<'a> {
    fn record(&mut self, g: &[Token<'a>], package: &str) {
        let owner = g[1].text;
        match g[0].text {
            "struct" | "enum" | "interface" | "opaque" => {
                self.owners.insert(owner, package.to_owned());
                if g[0].text == "struct" {
                    for w in g.windows(2) {
                        if w[0].public && w[1].text == ":" {
                            self.fields.insert((owner, w[0].text));
                        }
                    }
                }
            }
            "impl" => {
                for w in g.windows(2) {
                    if w[0].public && w[0].text == "fn" {
                        self.methods.insert(format!("{owner}${}", w[1].text));
                    }
                }
            }
            _ => {}
        }
    }
    fn check(&self, p: &Project, checked: &Checked) -> Result<()> {
        let types = &checked.types;
        for f in &checked.ir {
            for inst in &f.code {
                let s = inst.span;
                let Some(file) = p.file(s) else { continue };
                let foreign = |name: &str| {
                    self.owners
                        .get(name)
                        .is_some_and(|pkg| pkg != &file.package)
                };
                match inst.op {
                    Op::Read(_, src, _, _) | Op::Pack(src, _, _) => {
                        let ty = f.regs[src];
                        let name = types.name(ty).split('<').next().unwrap();
                        if foreign(name)
                            && let Some(Kind::Struct(v)) = types.descriptor(ty).map(|d| &d.kind)
                        {
                            let check = |field: &str| {
                                if self.fields.contains(&(name, field)) {
                                    Ok(())
                                } else {
                                    Err(private(s, field))
                                }
                            };
                            if let Op::Read(_, _, _, i) = inst.op {
                                check(&v.fields[i].0)?;
                            } else {
                                for (field, _) in &v.fields {
                                    check(field)?;
                                }
                            }
                        }
                    }
                    Op::Native(_, Native::Defer(ref key, ..), _) => {
                        if let Some((owner, name)) = key.rsplit_once('.')
                            && foreign(owner)
                            && !self.methods.contains(&format!("{owner}${name}"))
                        {
                            return Err(private(s, key));
                        }
                    }
                    Op::Call(_, id, _) => {
                        let method = &*checked.ir[id].name;
                        if let Some((owner, _)) = method.rsplit_once('$')
                            && foreign(owner)
                            && !self.methods.contains(method)
                        {
                            return Err(private(s, method));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
struct Qualified<'a> {
    all: Vec<Vec<Token<'a>>>,
    types: Registry,
    reserved: BTreeSet<String>,
    access: Access<'a>,
}

impl<'a> Graph<'a> {
    fn link(
        self,
        project: &mut Project,
        entry: &str,
        prelude: Option<&str>,
    ) -> Result<Checked<'a>> {
        let arena = self.arena;
        let multiple = self.loaded.len() > 1;
        #[cfg(feature = "incremental")]
        if multiple && let Some(cache) = project.cache.as_mut() {
            let ids: BTreeMap<_, _> = self
                .loaded
                .iter()
                .map(|id| (id.as_str(), cache.add_package(id)))
                .collect();
            for file in &project.files {
                cache.add_file(
                    ids[file.package.as_str()],
                    file.start,
                    &file.path,
                    &file.bytes,
                );
            }
            for unit in &self.units {
                for import in unit.aliases.values() {
                    cache.add_import(ids[unit.package.as_str()], ids[import.target]);
                }
            }
            if let Some(prelude) = prelude {
                cache.add_import(ids[entry], ids[prelude]);
            }
        }
        let Qualified {
            mut all,
            types,
            reserved,
            access,
        } = self.qualify(project, entry, prelude)?;
        stage::evaluate(&mut all, arena)?;
        let eof = Token::new("", Span::default());
        let checked = expand::expand_groups(
            all,
            types,
            arena,
            eof,
            false,
            reserved,
            expand::Analysis {
                indexed: project.index.is_some(),
                cache: project.cache.as_deref_mut().filter(|_| multiple),
            },
        )?;
        #[cfg(feature = "incremental")]
        if !multiple && let Some(cache) = project.cache.as_mut() {
            cache.stats.checked = checked.functions.len();
        }
        access.check(project, &checked)?;
        Ok(checked)
    }

    fn qualify(
        mut self,
        project: &mut Project,
        entry: &str,
        prelude: Option<&str>,
    ) -> Result<Qualified<'a>> {
        let mut tables = BTreeMap::<String, Symbols>::new();
        let mut reserved = BTreeSet::new();
        let mut imports = BTreeSet::new();
        if let Some(index) = &mut project.index {
            index.prelude = prelude.map(str::to_owned);
        }
        for u in &mut self.units {
            if let Some(index) = &mut project.index {
                let path = project.files[u.file_index].path.clone();
                if u.package == entry {
                    index.entry_files.insert(path.clone());
                }
                let mut aliases = BTreeMap::new();
                let mut selected = BTreeMap::new();
                for (&name, import) in &u.aliases {
                    if let Some(member) = import.member {
                        selected.insert(
                            name.to_owned(),
                            (import.target.to_owned(), member.text.to_owned()),
                        );
                    } else {
                        aliases.insert(name.to_owned(), import.target.to_owned());
                    }
                }
                index.selected.insert(path.clone(), selected);
                index.aliases.insert(path, aliases);
            }
            let table = tables.entry(u.package.clone()).or_default();
            let mut modules = BTreeSet::new();
            u.groups = expand::modules(
                std::mem::take(&mut u.groups),
                self.arena,
                &mut modules,
                |n| u.aliases.contains_key(n),
            )?;
            if let Some(import) = u
                .aliases
                .iter()
                .find_map(|(a, p)| modules.contains(*a).then_some(p))
            {
                return Err(error(import.span, "alias conflicts with inline module"));
            }
            if u.package == entry {
                reserved.extend(modules)
            }
            for g in &u.groups {
                if let Some(index) = &mut project.index {
                    index.declaration(&u.package, g);
                }
                let Some(index) = declaration(g) else {
                    continue;
                };
                let t = *g.get(index).ok_or_else(|| syntax(g[0].span))?;
                if !valid(t.text)
                    && !t.text.contains("::")
                    && !matches!(g[0].attribute, Some(Attribute::Test { case: true, .. }))
                {
                    return Err(syntax(t.span));
                }
                let host_type =
                    u.host_types && g[0].public && matches!(g[0].text, "struct" | "enum");
                let full = if host_type
                    || u.package == entry
                    || prelude == Some(u.package.as_str()) && g[0].public
                    || g[0].text == "import"
                {
                    t.text
                } else {
                    self.arena
                        .alloc_str(&format!("pkg${}::{}", u.package, t.text))
                };
                if host_type || g[0].text == "import" {
                    imports.insert(t.text);
                }
                let symbol = Symbol {
                    span: t.span,
                    full,
                    public: g[0].public,
                    function: g[0].text == "fn",
                    is_type: matches!(
                        g[0].text,
                        "enum" | "struct" | "interface" | "opaque" | "type"
                    ),
                };
                if symbol.public
                    && let Some(index) = &mut project.index
                {
                    index
                        .exports
                        .entry(u.package.clone())
                        .or_default()
                        .push((t.text.to_owned(), t.span));
                }
                if table.insert(t.text, symbol).is_some() {
                    return Err(diag("E200", "duplicate declaration", t.span));
                }
            }
        }
        if let Some(prelude) = prelude {
            let exports: Vec<_> = tables[prelude]
                .iter()
                .filter(|(_, symbol)| symbol.public)
                .map(|(&name, &symbol)| (name, symbol))
                .collect();
            let root = tables.get_mut(entry).expect("loaded entry package");
            for (name, symbol) in exports {
                if root.insert(name, symbol).is_some() {
                    let span = self
                        .units
                        .iter()
                        .filter(|u| u.package == entry)
                        .flat_map(|u| &u.groups)
                        .filter_map(|g| declaration(g).and_then(|i| g.get(i)))
                        .find(|t| t.text == name)
                        .map_or(Span::default(), |t| t.span);
                    return Err(error(
                        span,
                        format!("declaration conflicts with prelude {name}"),
                    ));
                }
            }
        }
        let mut all = vec![];
        let mut access = Access::default();
        let mut types = Registry::new(entry, 1);
        for unit in self.units {
            let table = &tables[&unit.package];
            for (&alias, import) in &unit.aliases {
                let s = &import.span;
                if let Some(member) = import.member
                    && !tables[import.target]
                        .get(member.text)
                        .is_some_and(|sym| sym.public)
                {
                    return Err(private(member.span, member.text));
                }
                if let Some(index) = &mut project.index {
                    if let Some(member) = import.member {
                        let origin = tables[import.target][member.text].span;
                        let path = &project.files[unit.file_index].path;
                        index
                            .selections
                            .entry(path.clone())
                            .or_default()
                            .push((alias.to_owned(), origin));
                    }
                    index.unused_imports.insert(s.start, (*s, alias.to_owned()));
                }
                if table.contains_key(alias) {
                    return Err(error(*s, "package alias conflicts with declaration"));
                }
            }
            for g in unit.groups {
                let mut out = Vec::with_capacity(g.len());
                let mut i = 0;
                while i < g.len() {
                    let mut t = g[i];
                    let hidden_function = unit.package != entry
                        && !table.contains_key(t.text)
                        && tables[entry].get(t.text).is_some_and(|s| s.function);
                    if !t.protected
                        && let Some(import) = unit.aliases.get(t.text)
                        && (import.member.is_some() || g.get(i + 1).is_some_and(|n| n.text == "::"))
                    {
                        if let Some(index) = &mut project.index {
                            index.unused_imports.remove(&import.span.start);
                        }
                        let item = if let Some(member) = import.member {
                            member
                        } else {
                            let item = *g.get(i + 2).ok_or_else(|| syntax(t.span))?;
                            t.span.end = item.span.end;
                            i += 2;
                            item
                        };
                        let symbol = tables[import.target]
                            .get(item.text)
                            .filter(|s| s.public)
                            .ok_or_else(|| private(item.span, item.text))?;
                        t.text = symbol.full;
                    } else if hidden_function {
                        // Labels and binding declarations retain their source
                        // spelling. Bare uses must resolve to lexical bindings.
                        t.local_only = true;
                        if !t.protected {
                            t.text = self.arena.alloc_str(&format!("{LOCAL_PREFIX}{}", t.text));
                        }
                    } else if !t.protected {
                        if let Some(symbol) = table.get(t.text) {
                            t.text = symbol.full;
                        } else if unit.package != entry && tables[entry].contains_key(t.text)
                            || imports.contains(t.text) && !table.contains_key(t.text)
                        {
                            return Err(private(t.span, t.text));
                        }
                    }
                    if let Some(expr) = t.assertion {
                        let target = self.arena.alloc_slice_copy(expr);
                        for tok in target.iter_mut() {
                            if let Some(import) = unit.aliases.get(tok.text)
                                && let Some(member) = import.member
                            {
                                tok.text = tables[import.target][member.text].full;
                                if let Some(index) = &mut project.index {
                                    index.unused_imports.remove(&import.span.start);
                                }
                            } else if let Some(sym) = table.get(tok.text) {
                                tok.text = sym.full;
                            } else if t.validates
                                || unit.package != entry && tables[entry].contains_key(tok.text)
                            {
                                return Err(private(tok.span, tok.text));
                            }
                        }
                        t.assertion = Some(target);
                    }
                    out.push(t);
                    i += 1;
                }
                if out.len() < 3 {
                    return Err(syntax(out[0].span));
                }
                if out[0].text == "impl" && !table.contains_key(g[1].text) {
                    return Err(private(g[1].span, g[1].text));
                }
                if out[0].public && out[0].text == "fn" && unit.package == entry {
                    types.expose(out[1].text).map_err(|_| limit(out[1].span))?;
                }
                check_exports(&g, table)?;
                access.record(&out, &unit.package);
                all.push(out);
            }
        }
        Ok(Qualified {
            all,
            types,
            reserved,
            access,
        })
    }
}

// Only exported signatures form the public surface. A private field or a
// function body may refer to any type declared in its own package.
fn check_exports(g: &[Token], table: &Symbols) -> Result<()> {
    let check = |t: &Token| {
        if !t.protected
            && table
                .get(t.text)
                .is_some_and(|sym| sym.is_type && !sym.public)
        {
            Err(private(t.span, t.text))
        } else {
            Ok(())
        }
    };
    match g[0].text {
        "const" if g[0].public => g
            .iter()
            .skip(2)
            .take_while(|t| t.text != "=")
            .try_for_each(check)?,
        "fn" if g[0].public => g[..expand::body_start(g).unwrap_or(g.len())]
            .iter()
            .skip(2)
            .try_for_each(check)?,
        "interface" | "enum" | "type" if g[0].public => g.iter().skip(2).try_for_each(check)?,
        "impl" => {
            for (i, t) in g.iter().enumerate().skip(2) {
                if t.text == "fn" && t.public {
                    let method = &g[i..];
                    let end = if g[i - 1].text == "import" {
                        method.iter().position(|t| t.text == ";")
                    } else {
                        expand::body_start(method)
                    }
                    .ok_or_else(|| syntax(t.span))?;
                    method[..end].iter().try_for_each(check)?;
                }
            }
        }
        "struct" if g[0].public => {
            let mut exposed = false;
            let mut nested = 0usize;
            for t in &g[2..] {
                if t.public {
                    exposed = true;
                }
                if !exposed {
                    continue;
                }
                match t.text {
                    "<" | "(" | "{" => nested += 1,
                    ">" | ")" | "}" => nested = nested.saturating_sub(1),
                    "," if nested == 0 => exposed = false,
                    _ => check(t)?,
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Original ranges include attributes and visibility tokens consumed by grouping.
/// Keep the unexpanded references too, including validator attributes and
/// interpolations which may disappear during lowering.
pub(crate) struct SourceItem<'a> {
    pub span: Span,
    pub function: Option<&'a str>,
    pub host: bool,
    pub import: Option<(String, Vec<ImportBinding<'a>>)>,
    pub words: Vec<&'a str>,
}

impl Project {
    pub(crate) fn source_items<'a>(
        &self,
        source: &'a str,
        arena: &'a Bump,
        project: bool,
    ) -> Result<Vec<SourceItem<'a>>> {
        let mut tokens = source_tokens(source, arena, self.target)?;
        tokens.pop();
        let expanded = expand::explicit_results(tokens.clone())?;
        let groups = if project {
            project_groups(expanded, arena, None)?
        } else {
            expand::group(&expanded, arena)?
        };
        let mut items = Vec::with_capacity(groups.len());
        let mut start = 0;
        for g in groups {
            let end = g.last().unwrap().span.end;
            let first = tokens.get(start).ok_or_else(|| syntax(g[0].span))?;
            let span = Span {
                start: first.span.start,
                end,
            };
            let count = tokens[start..]
                .iter()
                .position(|t| t.span.end == end && matches!(t.text, ";" | "}"))
                .ok_or_else(|| syntax(span))?
                + 1;
            let raw = &tokens[start..start + count];
            start += count;
            let host = g[0].text == "import" && g[1].text == "fn";
            let function = if host {
                Some(g[2].text)
            } else if g[0].text == "fn" {
                Some(g[1].text)
            } else {
                None
            };
            let import = if !host && g[0].text == "import" {
                Some(package_import(&g, arena)?)
            } else {
                None
            };
            let mut words: Vec<_> = raw.iter().map(|t| t.text).collect();
            if g[0].attribute == Some(Attribute::State) {
                words.push("init");
            }
            items.push(SourceItem {
                span,
                function,
                host,
                import,
                words,
            });
        }
        Ok(items)
    }
}
