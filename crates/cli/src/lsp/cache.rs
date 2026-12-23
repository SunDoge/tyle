//! One compiler session per entry. The compiler tracks package imports,
//! the editor tracks which overlays the loader read.
use super::*;
use std::{cell::Cell, sync::Arc};
use tyle_compiler::{Diagnostic, Project};

pub(super) struct Buffer<'a> {
    text: &'a str,
    read: Cell<bool>,
}
impl Buffer<'_> {
    pub fn text(&self) -> &str {
        self.read.set(true);
        self.text
    }
}

pub(super) struct Snapshot {
    pub project: Project,
    pub error: Option<Diagnostic>,
}

struct Entry {
    compiler: Project,
    snapshot: Option<Result<Arc<Snapshot>, String>>,
    source: String,
    host: Option<project::HostPrelude>,
    files: BTreeMap<PathBuf, Option<String>>,
}
impl Default for Entry {
    fn default() -> Self {
        let mut compiler = Project::incremental();
        compiler.enable_index();
        Self {
            compiler,
            snapshot: None,
            source: String::new(),
            host: None,
            files: Default::default(),
        }
    }
}
impl Entry {
    fn save(&mut self, error: Option<Diagnostic>) -> Arc<Snapshot> {
        let result = Arc::new(Snapshot {
            project: self.compiler.take_analysis(),
            error,
        });
        self.snapshot = Some(Ok(result.clone()));
        result
    }
}

#[derive(Default)]
pub(super) struct Cache {
    entries: BTreeMap<AnalysisKey, Entry>,
    current: Option<AnalysisKey>,
}
impl Cache {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn current(&self, key: &AnalysisKey) -> Option<Result<Arc<Snapshot>, String>> {
        if self.current.as_ref() != Some(key) {
            return None;
        }
        self.entries.get(key)?.snapshot.clone()
    }
    pub fn invalidate_disk(&mut self) {
        self.current = None;
        for (key, entry) in &mut self.entries {
            if matches!(key, AnalysisKey::Package(..)) {
                entry.snapshot = None;
            }
        }
    }
    fn entry(&mut self, key: AnalysisKey) -> &mut Entry {
        if self.entries.len() >= 8 && !self.entries.contains_key(&key) {
            self.reset();
        }
        self.current = Some(key.clone());
        self.entries.entry(key).or_default()
    }
    pub fn single(&mut self, uri: &str, text: &str, prefix: &str) -> Arc<Snapshot> {
        let entry = self.entry(AnalysisKey::Buffer(uri.into()));
        if entry.source.strip_prefix(prefix) == Some(text)
            && let Some(Ok(snapshot)) = &entry.snapshot
        {
            return snapshot.clone();
        }
        entry.source.clear();
        entry.source.push_str(prefix);
        entry.source.push_str(text);
        let error = entry
            .compiler
            .compile_file(entry.source.as_bytes(), false)
            .err();
        entry.save(error)
    }
    pub fn package(
        &mut self,
        cwd: &Path,
        root: &Path,
        host: Option<&project::HostPrelude>,
        docs: &BTreeMap<String, (i64, String)>,
    ) -> Result<Arc<Snapshot>, String> {
        let directory = if host.is_some() {
            root.parent().ok_or("missing entry directory")?
        } else {
            root
        };
        let entry = self.entry(AnalysisKey::Package(root.to_owned(), host.is_some()));
        let files: BTreeMap<_, _> = docs
            .iter()
            .filter_map(|(uri, (_, text))| {
                let path = project::path(cwd, uri)?;
                path.starts_with(directory).then_some((
                    path,
                    Buffer {
                        text,
                        read: Cell::new(false),
                    },
                ))
            })
            .collect();
        if let Some(result) = &entry.snapshot
            && entry.host.as_ref() == host
            && files.len() == entry.files.len()
            && files.iter().all(|(path, buf)| {
                entry
                    .files
                    .get(path)
                    .is_some_and(|old| old.as_deref().is_none_or(|s| s == buf.text))
            })
        {
            return result.clone();
        }
        let result = project::analyze(&mut entry.compiler, root, host, &files);
        entry.host = host.cloned();
        entry.files = files
            .into_iter()
            .map(|(path, buf)| (path, buf.read.get().then(|| buf.text.to_owned())))
            .collect();
        match result {
            Ok(error) => Ok(entry.save(error)),
            Err(e) => {
                entry.snapshot = Some(Err(e.clone()));
                Err(e)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_file_reuse_includes_error_and_index() {
        let mut cache = Cache::default();
        let src = "fn main()->i64{let x=1;x}";
        let first = cache.single("one", src, "");
        let other = cache.single("two", "@", "");
        assert!(other.error.is_some());
        assert!(Arc::ptr_eq(&first, &cache.single("one", src, "")));
        let changed = cache.single("one", "fn main()->bool{let x=true;x}", "");
        assert!(!Arc::ptr_eq(&changed, &first));
        assert_eq!(
            first
                .project
                .local_at(None, src.rfind('x').unwrap())
                .unwrap()
                .1,
            "i64"
        );
        assert_eq!(changed.project.local_at(None, 27).unwrap().1, "bool");
        let shifted = "// shifted\nfn main()->bool{let x=true;x}";
        let moved = cache.single("one", shifted, "");
        assert_eq!(moved.project.incremental_stats().checked, 1);
        assert_eq!(
            moved
                .project
                .local_at(None, shifted.rfind('x').unwrap())
                .unwrap()
                .1,
            "bool"
        );
        cache.invalidate_disk();
        assert!(Arc::ptr_eq(&other, &cache.single("two", "@", "")));
    }

    #[test]
    fn package_queries_track_reads_and_disk_events() {
        let dir = std::env::temp_dir().join(format!("tyle-lsp-cache-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let root = dir.canonicalize().unwrap();
        std::fs::write(root.join("tyle.toml"), "[package]\nname='app'").unwrap();
        std::fs::write(
            root.join("main.tyl"),
            "import \"local/lib\";fn main()->i64{lib::n()}",
        )
        .unwrap();
        let dep = root.join("lib/n.tyl");
        let good = "pub fn n()->i64{1}";
        let bad = "pub fn n()->i64{false}";
        std::fs::write(&dep, good).unwrap();
        let unused = project::uri(&root.join("other/not_loaded.tyl")).unwrap();
        let mut docs = BTreeMap::from([(unused.clone(), (1, "@".into()))]);
        let mut cache = Cache::default();
        let query = |cache: &mut Cache, docs: &_| cache.package(&root, &root, None, docs).unwrap();
        let first = query(&mut cache, &docs);
        assert!(first.error.is_none(), "{:?}", first.error);
        docs.insert(unused, (2, "fn other(){}".into()));
        assert!(Arc::ptr_eq(&first, &query(&mut cache, &docs)));
        std::fs::write(&dep, bad).unwrap();
        cache.invalidate_disk();
        let failed = query(&mut cache, &docs);
        assert!(failed.error.is_some());
        let uri = project::uri(&dep).unwrap();
        docs.insert(uri.clone(), (1, good.into()));
        let fixed = query(&mut cache, &docs);
        assert!(fixed.error.is_none());
        docs.insert(uri.clone(), (2, good.into()));
        assert!(Arc::ptr_eq(&fixed, &query(&mut cache, &docs)));
        docs.insert(uri.clone(), (3, "pub fn n()->i64{42}".into()));
        let edited = query(&mut cache, &docs);
        assert!(edited.error.is_none());
        assert_eq!(edited.project.incremental_stats().reused, 1);
        docs.insert(uri.clone(), (4, bad.into()));
        assert!(query(&mut cache, &docs).error.is_some());
        docs.remove(&uri);
        std::fs::write(&dep, good).unwrap();
        assert!(query(&mut cache, &docs).error.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
