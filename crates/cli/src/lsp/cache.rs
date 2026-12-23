//! Cache the compiler index and diagnostic together. Only loader reads of a
//! buffer create text dependencies. Disk state is invalidated by LSP events.
use super::*;
use salsa::Setter;
use std::sync::{Arc, Mutex};
use tyle_compiler::{Diagnostic, Project};

#[salsa::input]
pub(super) struct Buffer {
    #[returns(ref)]
    pub(super) text: String,
}

enum Input {
    Single(Buffer, String),
    Package(PathBuf, Option<project::HostPrelude>),
}

#[salsa::input]
struct Entry {
    #[returns(ref)]
    input: Input,
    #[returns(ref)]
    files: BTreeMap<PathBuf, Buffer>,
    #[returns(copy)]
    disk_revision: u64,
}

pub(super) struct Snapshot {
    pub project: Project,
    pub error: Option<Diagnostic>,
}

#[salsa::db]
trait Db: salsa::Database {
    fn scratch(&self) -> &Mutex<Project>;
}

#[salsa::db]
#[derive(Clone)]
struct Database {
    storage: salsa::Storage<Self>,
    scratch: Arc<Mutex<Project>>,
}
impl Default for Database {
    fn default() -> Self {
        let mut project = Project::with_syntax_cache();
        project.enable_index();
        Self {
            storage: Default::default(),
            scratch: Arc::new(Mutex::new(project)),
        }
    }
}
#[salsa::db]
impl salsa::Database for Database {}
#[salsa::db]
impl Db for Database {
    fn scratch(&self) -> &Mutex<Project> {
        &self.scratch
    }
}

#[salsa::tracked(no_eq, returns(clone))]
fn analyze(db: &dyn Db, entry: Entry) -> Result<Arc<Snapshot>, String> {
    let mut project = db.scratch().lock().unwrap();
    let error = match entry.input(db) {
        Input::Single(buffer, prefix) => {
            let src = format!("{prefix}{}", buffer.text(db));
            project.compile_file(src.as_bytes(), false).err()
        }
        Input::Package(root, host) => {
            let _ = entry.disk_revision(db);
            project::analyze(&mut project, db, root, host.as_ref(), entry.files(db))?
        }
    };
    Ok(Arc::new(Snapshot {
        project: project.take_analysis(),
        error,
    }))
}

#[derive(Default)]
pub(super) struct Cache {
    db: Database,
    buffers: BTreeMap<String, Buffer>,
    entries: BTreeMap<AnalysisKey, Entry>,
    // The last entry's overlays have already been synchronized. Navigation
    // requests can skip filesystem probes for every other open document.
    current: Option<Entry>,
}

impl Cache {
    // A fresh database also reclaims Salsa inputs after document churn.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn current(&self, key: &AnalysisKey) -> Option<Result<Arc<Snapshot>, String>> {
        let entry = *self.entries.get(key)?;
        (self.current == Some(entry)).then(|| analyze(&self.db, entry))
    }

    pub fn invalidate_disk(&mut self) {
        self.current = None;
        for (key, &entry) in &self.entries {
            if matches!(key, AnalysisKey::Package(..)) {
                let revision = entry.disk_revision(&self.db);
                entry
                    .set_disk_revision(&mut self.db)
                    .to(revision.wrapping_add(1));
            }
        }
    }
    fn reserve(&mut self, key: &AnalysisKey) {
        if self.entries.len() >= 8 && !self.entries.contains_key(key) {
            self.reset();
        }
    }
    fn buffer(&mut self, uri: &str, text: &str) -> Buffer {
        if let Some(&buffer) = self.buffers.get(uri) {
            if buffer.text(&self.db) != text {
                buffer.set_text(&mut self.db).to(text.to_owned());
            }
            return buffer;
        }
        let buffer = Buffer::new(&self.db, text.to_owned());
        self.buffers.insert(uri.to_owned(), buffer);
        buffer
    }
    pub fn single(&mut self, uri: &str, text: &str, prefix: &str) -> Arc<Snapshot> {
        let key = AnalysisKey::Buffer(uri.into());
        self.reserve(&key);
        let buffer = self.buffer(uri, text);
        let entry = self.entries.entry(key).or_insert_with(|| {
            Entry::new(
                &self.db,
                Input::Single(buffer, prefix.into()),
                BTreeMap::new(),
                0,
            )
        });
        self.current = Some(*entry);
        analyze(&self.db, *entry).expect("standalone analysis does not perform I/O")
    }
    pub fn package(
        &mut self,
        cwd: &Path,
        root: &Path,
        host: Option<&project::HostPrelude>,
        docs: &BTreeMap<String, (i64, String)>,
    ) -> Result<Arc<Snapshot>, String> {
        let key = AnalysisKey::Package(root.to_owned(), host.is_some());
        self.reserve(&key);
        // Host projects are keyed by the exact entry file, but their
        // dependencies can be open anywhere under its parent directory.
        let directory = if host.is_some() {
            root.parent().ok_or("missing entry directory")?
        } else {
            root
        };
        let mut files = BTreeMap::new();
        for (uri, (_, text)) in docs {
            if let Some(path) = project::path(cwd, uri)
                && path.starts_with(directory)
            {
                files.insert(path, self.buffer(uri, text));
            }
        }
        let entry = if let Some(&entry) = self.entries.get(&key) {
            if entry.files(&self.db) != &files {
                entry.set_files(&mut self.db).to(files);
            }
            entry
        } else {
            let entry = Entry::new(
                &self.db,
                Input::Package(root.to_owned(), host.cloned()),
                files,
                0,
            );
            self.entries.insert(key, entry);
            entry
        };
        self.current = Some(entry);
        analyze(&self.db, entry)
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
        cache.invalidate_disk();
        assert!(Arc::ptr_eq(&other, &cache.single("two", "@", "")));
    }

    #[test]
    fn package_queries_track_reads_and_disk_events() {
        let dir = std::env::temp_dir().join(format!("tyle-salsa-{}", std::process::id()));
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
        docs.insert(uri.clone(), (3, bad.into()));
        assert!(query(&mut cache, &docs).error.is_some());
        docs.remove(&uri);
        std::fs::write(&dep, good).unwrap();
        assert!(query(&mut cache, &docs).error.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
