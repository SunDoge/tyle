//! Project commands own filesystem and Git capabilities. The loader used by
//! check/run reads only bounded local files and content-checked snapshots.
mod git;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tyle_compiler::{Loader, MAX_BYTES, Sources};
type Result<T> = std::result::Result<T, String>;
type Snapshot = BTreeMap<String, String>;
const CACHE_LIMIT: usize = 16 * MAX_BYTES;
const MANIFEST_LIMIT: usize = 256 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    package: Package,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dependencies: BTreeMap<String, Source>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
enum Source {
    Git(Dependency),
    Path {
        path: String,
        package: Option<String>,
    },
}
fn check_package(package: Option<&str>) -> Result<()> {
    if package.is_some_and(|p| p.len() > 160 || !p.split('/').all(ident)) {
        return Err("invalid dependency package path".into());
    }
    Ok(())
}
impl Source {
    fn validate(&self, local: bool) -> Result<()> {
        match self {
            Self::Git(d) => d.validate(local),
            Self::Path { path, package } => {
                if !local {
                    return Err("only the root manifest may select local paths".into());
                }
                if path.is_empty()
                    || path.len() > 1024
                    || path.starts_with('/')
                    || path.contains(['\\', ':'])
                    || path.chars().any(char::is_control)
                {
                    return Err("expected a relative dependency path".into());
                }
                check_package(package.as_deref())
            }
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Dependency {
    git: String,
    tag: Option<String>,
    rev: Option<String>,
    package: Option<String>,
}
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Locked {
    owner: String,
    alias: String,
    module: String,
    commit: String,
    sha256: String,
    source: Dependency,
}
#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
struct Lock {
    dependency: Vec<Locked>,
}
fn ident(s: &str) -> bool {
    s.len() <= 128
        && s.as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.split('/').all(|p| {
            !matches!(p, "" | "." | "..")
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}
impl Dependency {
    fn validate(&self, local: bool) -> Result<()> {
        let url = &self.git;
        if url.len() > 2048
            || url
                .bytes()
                .any(|b| b <= 32 || b == 127 || b"?#\\".contains(&b))
            || !(url.starts_with("https://")
                || url.starts_with("ssh://")
                || local && url.starts_with("file:///"))
        {
            return Err("expected an HTTPS or SSH Git URL without credentials".into());
        }
        let host = url.split_once("://").unwrap().1.split('/').next().unwrap();
        if !url.starts_with("file:")
            && (host.is_empty()
                || host.starts_with('-')
                || host.contains('@')
                    && (!url.starts_with("ssh:")
                        || !host.split_once('@').is_some_and(|(user, h)| {
                            ident(user) && !h.contains('@') && !h.starts_with('-')
                        })))
        {
            return Err("invalid Git authority or embedded credentials".into());
        }
        match (&self.tag, &self.rev) {
            (Some(t), None) if name(t) && !t.contains("..") => {}
            (None, Some(r)) if hex(r, 40) => {}
            _ => return Err("expected exactly one Git tag or full 40-digit rev".into()),
        }
        check_package(self.package.as_deref())
    }
    fn same_request(&self, other: &Self) -> bool {
        self.git == other.git && self.tag == other.tag && self.rev == other.rev
    }
}
fn parse(src: &str, local: bool) -> Result<Manifest> {
    let m: Manifest = toml::from_str(src).map_err(|e| format!("tyle.toml: {}", e.message()))?;
    if !name(&m.package.name) || m.dependencies.len() > 64 {
        return Err("invalid module name or dependency count".into());
    }
    for (alias, d) in &m.dependencies {
        if !ident(alias) || alias == "local" {
            return Err(format!("invalid dependency alias {alias}"));
        }
        d.validate(local).map_err(|e| format!("{alias}: {e}"))?;
    }
    Ok(m)
}
pub fn read_file(path: &Path, max: usize) -> Result<Vec<u8>> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(format!("expected regular file {}", path.display()));
    }
    let mut bytes = vec![];
    fs::File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > max {
        return Err(format!("{} exceeds size limit", path.display()));
    }
    Ok(bytes)
}
fn text(path: &Path) -> Result<String> {
    String::from_utf8(read_file(path, MANIFEST_LIMIT)?)
        .map_err(|_| format!("invalid UTF-8 in {}", path.display()))
}
fn directory(root: &Path, part: &str) -> Result<PathBuf> {
    let mut p = root.to_owned();
    for segment in part.split('/').filter(|s| !s.is_empty()) {
        if !ident(segment) {
            return Err("invalid package path".into());
        }
        p.push(segment);
        if !fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            return Err(format!("missing directory or symlink {}", p.display()));
        }
    }
    Ok(p)
}
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut f = fs::File::create_new(&tmp).map_err(|e| e.to_string())?;
    let result = f
        .write_all(bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(|e| e.to_string())
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn cache_dir(root: &Path, create: bool) -> Result<PathBuf> {
    let dir = root.join(".tyle-cache");
    if create && !dir.exists() {
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
    }
    if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Err("missing or invalid cache, run tyle fetch".into());
    }
    Ok(dir)
}
fn cached(root: &Path, digest_key: &str) -> Result<Snapshot> {
    if !hex(digest_key, 64) {
        return Err("invalid lock digest".into());
    }
    let bytes = read_file(&cache_dir(root, false)?.join(digest_key), CACHE_LIMIT)?;
    if digest(&bytes) != digest_key {
        return Err("snapshot digest mismatch".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
fn selected<'a>(
    snapshot: &'a Snapshot,
    dir: &'a str,
) -> impl Iterator<Item = (&'a String, &'a String)> {
    snapshot
        .iter()
        .filter(move |(p, _)| p.ends_with(".tyl") && p.rsplit_once('/').map_or("", |x| x.0) == dir)
}

enum Tree {
    Local(PathBuf),
    Snapshot(Snapshot),
}
struct Repository {
    manifest: Manifest,
    tree: Tree,
    origin: Option<(String, String, String)>,
}
pub struct Packages {
    root: PathBuf,
    pub entry: String,
    repos: BTreeMap<String, Repository>,
    routes: BTreeMap<(String, String), (String, String)>,
    edges: BTreeMap<(String, String), Locked>,
    old: Lock,
    fetch: bool,
    remaining: usize,
}
impl Packages {
    pub fn open(root: &Path) -> Result<Self> {
        let manifest = parse(&text(&root.join("tyle.toml"))?, true)?;
        Self::build(root, manifest, false)
    }
    pub fn local(root: &Path) -> Self {
        let name = "editor";
        Self {
            root: root.to_owned(),
            entry: format!("{name}//"),
            repos: BTreeMap::from([(
                name.into(),
                Repository {
                    manifest: Manifest {
                        package: Package { name: name.into() },
                        dependencies: BTreeMap::new(),
                    },
                    tree: Tree::Local(root.to_owned()),
                    origin: None,
                },
            )]),
            routes: BTreeMap::new(),
            edges: BTreeMap::new(),
            old: Lock::default(),
            fetch: false,
            remaining: 0,
        }
    }

    pub fn local_dir(&self, id: &str) -> Result<Option<PathBuf>> {
        let (owner, dir) = id.split_once("//").ok_or("invalid package identity")?;
        let repo = self.repos.get(owner).ok_or("unknown module")?;
        match &repo.tree {
            Tree::Local(root) => directory(root, dir).map(Some),
            Tree::Snapshot(_) => Ok(None),
        }
    }
    fn build(root: &Path, manifest: Manifest, fetch: bool) -> Result<Self> {
        let lock = root.join("tyle.lock");
        let old: Lock = if lock.try_exists().map_err(|e| e.to_string())? {
            toml::from_str(&text(&lock)?).map_err(|e| format!("tyle.lock: {}", e.message()))?
        } else {
            Lock::default()
        };
        let mut keys = BTreeSet::new();
        for e in &old.dependency {
            if !keys.insert((&e.owner, &e.alias))
                || !hex(&e.commit, 40)
                || !hex(&e.sha256, 64)
                || e.source.rev.as_ref().is_some_and(|r| r != &e.commit)
            {
                return Err("invalid tyle.lock".into());
            }
        }
        let entry = manifest.package.name.clone();
        let repos = BTreeMap::from([(
            entry.clone(),
            Repository {
                manifest,
                tree: Tree::Local(root.to_owned()),
                origin: None,
            },
        )]);
        let mut this = Self {
            root: root.to_owned(),
            entry: format!("{entry}//"),
            repos,
            routes: BTreeMap::new(),
            edges: BTreeMap::new(),
            old,
            fetch,
            remaining: 32 * MAX_BYTES,
        };
        this.visit(&entry, 0)?;
        if !fetch && this.edges.len() != this.old.dependency.len() {
            return Err("stale tyle.lock, run tyle fetch".into());
        }
        Ok(this)
    }
    fn visit(&mut self, owner: &str, depth: usize) -> Result<()> {
        if depth > 32 {
            return Err("dependency depth exceeded".into());
        }
        let deps = self.repos[owner].manifest.dependencies.clone();
        for (alias, dep) in deps {
            if self.routes.len() >= 128 {
                return Err("too many dependencies".into());
            }
            let context = format!("{owner} -> {alias}");
            let key = (owner.to_owned(), alias.clone());
            let (module, base, new) = match dep {
                Source::Git(source) => {
                    let (edge, new) = self
                        .resolve_edge(owner, &alias, source)
                        .map_err(|e| format!("{context}: {e}"))?;
                    let module = edge.module.clone();
                    let base = edge.source.package.clone().unwrap_or_default();
                    self.edges.insert(key.clone(), edge);
                    (module, base, new)
                }
                Source::Path { path, package } => {
                    let base = package.unwrap_or_default();
                    let (module, new) = self
                        .local_dependency(&path, &base)
                        .map_err(|e| format!("{context}: {e}"))?;
                    (module, base, new)
                }
            };
            self.routes.insert(key, (module.clone(), base));
            if new {
                self.visit(&module, depth + 1)?;
            }
        }
        Ok(())
    }
    fn local_dependency(&mut self, path: &str, base: &str) -> Result<(String, bool)> {
        let mut root = self.root.clone();
        for part in Path::new(path).components() {
            root.push(part);
            if !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
                return Err(format!("missing directory or symlink {}", root.display()));
            }
        }
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        directory(&root, base)?;
        let manifest = parse(&text(&root.join("tyle.toml"))?, false)?;
        let module = manifest.package.name.clone();
        if let Some(repo) = self.repos.get(&module) {
            if self.entry != format!("{module}//")
                && matches!(&repo.tree,Tree::Local(existing) if existing==&root)
            {
                return Ok((module, false));
            }
            return Err(format!("conflicting module {module}"));
        }
        self.repos.insert(
            module.clone(),
            Repository {
                manifest,
                tree: Tree::Local(root),
                origin: None,
            },
        );
        Ok((module, true))
    }
    fn resolve_edge(
        &mut self,
        owner: &str,
        alias: &str,
        source: Dependency,
    ) -> Result<(Locked, bool)> {
        let previous = self
            .old
            .dependency
            .iter()
            .find(|e| e.owner == owner && e.alias == alias && e.source.same_request(&source));
        if !self.fetch && previous.is_none_or(|e| e.source != source) {
            return Err("unlocked dependency, run tyle fetch".into());
        }
        let pin = previous.or_else(|| {
            self.old
                .dependency
                .iter()
                .chain(self.edges.values())
                .find(|e| e.source.same_request(&source))
        });
        let (commit, sha256, files) = if let Some(e) = pin
            && let Ok(files) = cached(&self.root, &e.sha256)
        {
            (e.commit.clone(), e.sha256.clone(), files)
        } else if self.fetch {
            let (commit, files) =
                git::snapshot(&self.root, &source, pin.map(|e| e.commit.as_str()))?;
            let bytes = serde_json::to_vec(&files).map_err(|e| e.to_string())?;
            if bytes.len() > CACHE_LIMIT {
                return Err("repository snapshot too large".into());
            }
            let hash = digest(&bytes);
            if pin.is_some_and(|e| e.sha256 != hash) {
                return Err("pinned source digest mismatch".into());
            }
            atomic_write(&cache_dir(&self.root, true)?.join(&hash), &bytes)?;
            (commit, hash, files)
        } else {
            return Err("missing or corrupt snapshot, run tyle fetch".into());
        };
        let dir = source.package.as_deref().unwrap_or("");
        if selected(&files, dir).next().is_none() {
            return Err(format!("no .tyl files at {commit}:{dir}"));
        }
        let manifest = parse(
            files
                .get("tyle.toml")
                .ok_or("missing repository tyle.toml")?,
            false,
        )?;
        let module = manifest.package.name.clone();
        let origin = (source.git.clone(), commit.clone(), sha256.clone());
        let new = if let Some(repo) = self.repos.get(&module) {
            if repo.origin.as_ref() != Some(&origin) {
                let first = self
                    .edges
                    .values()
                    .find(|e| e.module == module)
                    .map(|e| format!("{} -> {}", e.owner, e.alias))
                    .unwrap_or_else(|| "root".into());
                return Err(format!(
                    "conflicting module {module}, first resolved by {first}"
                ));
            }
            false
        } else {
            for (path, src) in &files {
                self.remaining = self
                    .remaining
                    .checked_sub(path.len() + src.len())
                    .ok_or("dependency sources exceed limit")?;
            }
            self.repos.insert(
                module.clone(),
                Repository {
                    manifest,
                    tree: Tree::Snapshot(files),
                    origin: Some(origin),
                },
            );
            true
        };
        let edge = Locked {
            owner: owner.into(),
            alias: alias.into(),
            module,
            commit,
            sha256,
            source,
        };
        if !self.fetch && previous != Some(&edge) {
            return Err("inconsistent lock, run tyle fetch".into());
        }
        Ok((edge, new))
    }
}
impl Loader for Packages {
    fn resolve(&mut self, from: &str, specifier: &str) -> Result<String> {
        let (owner, _) = from.split_once("//").ok_or("invalid package identity")?;
        let mut segments = specifier.split('/');
        let alias = segments
            .next()
            .filter(|name| ident(name))
            .ok_or("invalid module specifier")?;
        if !segments.clone().all(ident) {
            return Err("invalid module specifier".into());
        }
        let (module, base) = if alias == "local" {
            (owner, "")
        } else {
            let (module, base) = self
                .routes
                .get(&(owner.into(), alias.into()))
                .ok_or_else(|| format!("undeclared dependency {alias}"))?;
            (module.as_str(), base.as_str())
        };
        let dir = std::iter::once(base)
            .chain(segments)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        Ok(format!("{module}//{dir}"))
    }
    fn load(&mut self, id: &str) -> Result<Sources> {
        let (owner, dir) = id.split_once("//").ok_or("invalid package identity")?;
        let repo = self.repos.get(owner).ok_or("unknown module")?;
        if let Tree::Snapshot(files) = &repo.tree {
            return Ok(selected(files, dir)
                .map(|(p, s)| (format!("{owner}/{p}"), s.as_bytes().into()))
                .collect());
        }
        let mut sources = vec![];
        let mut remaining = MAX_BYTES;
        for item in fs::read_dir(self.local_dir(id)?.ok_or("expected local directory")?)
            .map_err(|e| e.to_string())?
        {
            let path = item.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|e| e == "tyl") {
                if sources.len() >= 1024 {
                    return Err("too many source files".into());
                }
                let bytes = read_file(&path, remaining)?;
                remaining -= bytes.len();
                sources.push((path.to_string_lossy().into_owned(), bytes));
            }
        }
        Ok(sources)
    }
}
pub fn manage(args: &[String]) -> Result<()> {
    let root = Path::new(".");
    let file = root.join("tyle.toml");
    if let [cmd, module] = args
        && cmd == "init"
    {
        if !name(module) {
            return Err("invalid module name".into());
        }
        return fs::File::create_new(file)
            .and_then(|mut f| writeln!(f, "[package]\nname = \"{module}\""))
            .map_err(|e| e.to_string());
    }
    let mut src = text(&file)?;
    let manifest = parse(&src, true)?;
    let adding = args[0] == "add";
    if adding {
        let alias = args.get(1).ok_or("missing dependency alias")?;
        if !ident(alias) || alias == "local" || manifest.dependencies.contains_key(alias) {
            return Err("invalid or duplicate dependency".into());
        }
        let mut opts = BTreeMap::new();
        for pair in args[2..].chunks(2) {
            if pair.len() != 2
                || !matches!(
                    pair[0].as_str(),
                    "--path" | "--git" | "--tag" | "--rev" | "--package"
                )
                || opts.insert(pair[0].as_str(), pair[1].clone()).is_some()
            {
                return Err(
                    "expected --path DIR or --git URL (--tag TAG | --rev SHA) [--package PATH]"
                        .into(),
                );
            }
        }
        let package = opts.remove("--package");
        let dep = if let Some(path) = opts.remove("--path") {
            if !opts.is_empty() {
                return Err("--path cannot be combined with Git options".into());
            }
            Source::Path { path, package }
        } else {
            Source::Git(Dependency {
                git: opts.remove("--git").ok_or("missing --git or --path")?,
                tag: opts.remove("--tag"),
                rev: opts.remove("--rev"),
                package,
            })
        };
        dep.validate(true)?;
        src.push_str(&format!(
            "\n[dependencies.{alias}]\n{}",
            toml::to_string(&dep).map_err(|e| e.to_string())?
        ));
    } else if args != ["fetch"] {
        return Err("invalid project arguments".into());
    }
    let graph = Packages::build(root, parse(&src, true)?, true)?;
    let lock = toml::to_string(&Lock {
        dependency: graph.edges.into_values().collect(),
    })
    .map_err(|e| e.to_string())?;
    if lock.len() > MANIFEST_LIMIT || src.len() > MANIFEST_LIMIT {
        return Err("manifest or lock too large".into());
    }
    if adding {
        atomic_write(&file, src.as_bytes())?;
    }
    atomic_write(&root.join("tyle.lock"), lock.as_bytes())
}
