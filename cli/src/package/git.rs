//! Fetch into an empty bare repository. No worktree, filters, submodule
//! checkout or dependency installation scripts. Read regular blobs by ID.
use super::*;
use std::process::{Command, Stdio};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Temp {
    fn git(&self, args: &[&str], limit: usize) -> Result<Vec<u8>> {
        let mut command = Command::new("git");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
        ] {
            command.env_remove(key);
        }
        let mut process = command
            .current_dir(&self.0)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env(
                "GIT_ALLOW_PROTOCOL",
                if args.iter().any(|a| a.starts_with("file:///")) {
                    "file"
                } else {
                    "ssh:https"
                },
            )
            .args(["-c", "core.hooksPath=/dev/null", "-c", "gc.auto=0"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut out = vec![];
        let result = process
            .stdout
            .take()
            .unwrap()
            .take(limit as u64 + 1)
            .read_to_end(&mut out);
        if result.is_err() || out.len() > limit {
            let _ = process.kill();
            let _ = process.wait();
            return Err("Git output exceeded limit or failed".into());
        }
        if !process.wait().map_err(|e| e.to_string())?.success() {
            return Err(format!("git {} failed", args[0]));
        }
        Ok(out)
    }
}
pub(super) fn snapshot(
    root: &Path,
    dep: &Dependency,
    pin: Option<&str>,
) -> Result<(String, Snapshot)> {
    let dir = cache_dir(root, true)?.join(format!("fetch-{}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let tmp = Temp(dir);
    tmp.git(&["init", "--bare", "--quiet", "--template="], 4096)?;
    let selector = if let Some(rev) = pin.or(dep.rev.as_deref()) {
        rev.to_owned()
    } else {
        format!("refs/tags/{}", dep.tag.as_deref().ok_or("missing tag")?)
    };
    tmp.git(
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--depth=1",
            "--",
            &dep.git,
            &selector,
        ],
        4096,
    )?;
    let commit =
        String::from_utf8(tmp.git(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"], 128)?)
            .map_err(|e| e.to_string())?
            .trim()
            .to_owned();
    if !hex(&commit, 40) || pin.or(dep.rev.as_deref()).is_some_and(|p| p != commit) {
        return Err("unexpected Git commit".into());
    }
    let tree = tmp.git(&["ls-tree", "-rz", &commit], 4 * MAX_BYTES)?;
    let mut files = Snapshot::new();
    let mut remaining = CACHE_LIMIT;
    for record in tree.split(|&b| b == 0).filter(|b| !b.is_empty()) {
        let Ok(row) = std::str::from_utf8(record) else {
            continue;
        };
        let (meta, path) = row.split_once('\t').ok_or("invalid tree")?;
        if !(path == "tyle.toml" || path.ends_with(".tyl")) {
            continue;
        }
        let mut parts = meta.split(' ');
        if !matches!(parts.next(), Some("100644" | "100755")) || parts.next() != Some("blob") {
            return Err(format!("invalid or symbolic source {path}"));
        }
        let oid = parts.next().filter(|s| hex(s, 40)).ok_or("invalid blob")?;
        if files.len() >= 1024 {
            return Err("too many repository sources".into());
        }
        let bytes = tmp.git(
            &["cat-file", "blob", oid],
            remaining.min(if path == "tyle.toml" {
                MANIFEST_LIMIT
            } else {
                MAX_BYTES
            }),
        )?;
        remaining -= bytes.len();
        files.insert(
            path.into(),
            String::from_utf8(bytes).map_err(|_| format!("invalid UTF-8 in {path}"))?,
        );
    }
    Ok((commit, files))
}
