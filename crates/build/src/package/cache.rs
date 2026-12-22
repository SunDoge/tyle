//! A project lock is authoritative. Only Git can populate the shared request
//! index. Project-supplied locks and vendored files never establish new pins.
use super::*;
use std::env;

pub(super) fn location() -> Result<PathBuf> {
    if let Some(path) = env::var_os("TYLE_MODULE_CACHE") {
        let root = PathBuf::from(path);
        if !root.is_absolute() {
            return Err("TYLE_MODULE_CACHE must be an absolute directory".into());
        }
        return Ok(root);
    }
    for key in ["XDG_CACHE_HOME", "LOCALAPPDATA", "HOME"] {
        if let Some(base) = env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            let dir = if key == "HOME" {
                base.join(".cache")
            } else {
                base
            };
            return Ok(dir.join("tyle/modules"));
        }
    }
    Err("set TYLE_MODULE_CACHE to an absolute private directory".into())
}

fn ensure_directory(path: &Path, create: bool) -> Result<()> {
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(true)
            .create(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(format!("missing directory or symlink {}", path.display()));
    }
    Ok(())
}

fn shared(create: bool) -> Result<PathBuf> {
    let root = location()?;
    ensure_directory(&root, create)?;
    let dir = root.join("v1");
    ensure_directory(&dir, create)?;
    Ok(dir)
}

fn vendor_dir(root: &Path, create: bool) -> Result<Option<PathBuf>> {
    let mut dir = root.to_owned();
    for segment in ["vendor", "tyle"] {
        dir.push(segment);
        if !create
            && matches!(fs::symlink_metadata(&dir),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        ensure_directory(&dir, create)?;
    }
    Ok(Some(dir))
}

fn checked(path: &Path, hash: &str) -> Result<Vec<u8>> {
    let bytes = read_file(path, CACHE_LIMIT)?;
    if digest(&bytes) != hash {
        return Err(format!("snapshot digest mismatch: {}", path.display()));
    }
    Ok(bytes)
}

fn snapshot_name(hash: &str) -> String {
    format!("{hash}.json")
}

// Tags and full commits occupy distinct namespaces. Package selection is
// deliberately excluded: the snapshot contains the entire source repository.
fn index(dir: &Path, url: &str, kind: &str, value: &str) -> PathBuf {
    let key = digest(format!("{kind}\0{url}\0{value}").as_bytes());
    dir.join(format!("{key}.ref"))
}
fn lookup(source: &Dependency) -> Option<(String, String)> {
    let dir = shared(false).ok()?;
    let path = match &source.rev {
        Some(rev) => index(&dir, &source.git, "rev", rev),
        None => index(&dir, &source.git, "tag", source.tag.as_ref()?),
    };
    let bytes = read_file(&path, 105).ok()?;
    let (commit, hash) = std::str::from_utf8(&bytes).ok()?.split_once(' ')?;
    if !hex(commit, 40) || !hex(hash, 64) || source.rev.as_ref().is_some_and(|rev| rev != commit) {
        return None;
    }
    Some((commit.into(), hash.into()))
}

fn local_bytes(root: &Path, hash: &str, fetch: bool) -> Result<Option<Vec<u8>>> {
    let file = snapshot_name(hash);
    if let Some(dir) = vendor_dir(root, false)? {
        let path = dir.join(&file);
        if !matches!(fs::symlink_metadata(&path),Err(e) if e.kind()==std::io::ErrorKind::NotFound) {
            // Never silently mask a modified project snapshot with a global copy.
            return checked(&path, hash).map(Some);
        }
    }
    if let Ok(dir) = shared(false)
        && let Ok(data) = checked(&dir.join(&file), hash)
    {
        return Ok(Some(data));
    }
    // Read pre-global caches offline. Only an explicit fetch migrates content.
    let old = root.join(".tyle-cache");
    if ensure_directory(&old, false).is_ok()
        && let Ok(data) = checked(&old.join(hash), hash)
    {
        if fetch {
            atomic_write(&shared(true)?.join(file), &data)?;
        }
        return Ok(Some(data));
    }
    Ok(None)
}

pub(super) fn resolve(
    root: &Path,
    source: &Dependency,
    pin: Option<&Locked>,
    fetch: bool,
) -> Result<(String, String, Snapshot)> {
    let request = pin
        .map(|e| (e.commit.clone(), e.sha256.clone()))
        .or_else(|| lookup(source));
    if let Some((commit, hash)) = &request
        && let Some(bytes) = local_bytes(root, hash, fetch)?
    {
        let files = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        return Ok((commit.clone(), hash.clone(), files));
    }
    if !fetch {
        return Err("missing or corrupt snapshot, run tyle fetch".into());
    }
    let dir = shared(true)?;
    let (commit, files) = git::snapshot(&dir, source, request.as_ref().map(|(c, _)| c.as_str()))?;
    let bytes = serde_json::to_vec(&files).map_err(|e| e.to_string())?;
    if bytes.len() > CACHE_LIMIT {
        return Err("repository snapshot too large".into());
    }
    let hash = digest(&bytes);
    if request.is_some_and(|(_, h)| h != hash) {
        return Err("pinned source digest mismatch".into());
    }
    atomic_write(&dir.join(snapshot_name(&hash)), &bytes)?;
    let record = format!("{commit} {hash}");
    atomic_write(&index(&dir, &source.git, "rev", &commit), record.as_bytes())?;
    // A locked tag fetch only proves the commit, not the tag association.
    if pin.is_none()
        && let Some(tag) = &source.tag
    {
        atomic_write(&index(&dir, &source.git, "tag", tag), record.as_bytes())?;
    }
    Ok((commit, hash, files))
}

/// Copy only verified Git snapshots. Never delete unrelated project files.
pub(super) fn vendor(graph: &Packages) -> Result<()> {
    if graph.repos.values().any(|repo| {
        repo.manifest
            .dependencies
            .values()
            .any(|s| matches!(s, Source::Path { .. }))
    }) {
        eprintln!(
            "tyle vendor: path dependencies remain local. Include their directories or distribute a .tylb bundle."
        );
    }
    let hashes: BTreeSet<_> = graph.edges.values().map(|e| e.sha256.as_str()).collect();
    if hashes.is_empty() {
        return Ok(());
    }
    let dir = vendor_dir(&graph.root, true)?.ok_or("missing vendor directory")?;
    for hash in hashes {
        let bytes =
            local_bytes(&graph.root, hash, false)?.ok_or("missing snapshot, run tyle fetch")?;
        let path = dir.join(snapshot_name(hash));
        if !path.exists() {
            atomic_write(&path, &bytes)?;
        }
    }
    Ok(())
}
