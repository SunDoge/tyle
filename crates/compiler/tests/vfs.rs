use std::io::{ErrorKind, Read};
use tyle_compiler::{MAX_BYTES, Project, extension::Compiler, vfs::*};
use tyle_vm::{Frame, Slot, Value, Vm};

#[test]
fn overlays_and_open_snapshots() {
    let base = MemoryFs::new();
    base.insert("src/a.tyl", "disk").unwrap();
    base.insert("src/b.tyl", "base").unwrap();
    base.insert("src/hidden/item.tyl", "hidden").unwrap();
    let edits = MemoryFs::new();
    edits.insert("src/a.tyl", "draft").unwrap();
    edits.insert("src/hidden", "file").unwrap();
    let fs = OverlayFs::new(edits.clone(), base);
    let mut snapshot = fs.open("src/a.tyl").unwrap();
    edits.insert("src/a.tyl", "edited").unwrap();
    let mut text = String::new();
    snapshot.read_to_string(&mut text).unwrap();
    assert_eq!(text, "draft");
    assert_eq!(fs.read("src/a.tyl").unwrap(), b"edited");
    assert!(edits.remove("src/a.tyl").unwrap());
    assert_eq!(fs.read("src/a.tyl").unwrap(), b"disk");
    assert_eq!(
        fs.read("src/hidden/item.tyl").unwrap_err().kind(),
        ErrorKind::NotADirectory
    );
    assert_eq!(
        fs.read_dir("src")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect::<Vec<_>>(),
        ["a.tyl", "b.tyl", "hidden"]
    );
}
#[test]
fn packages_and_recompilation() {
    let fs = MemoryFs::new();
    fs.insert(
        "main.tyl",
        r#"import "local/lib"; fn main()->i64{lib::answer()}"#,
    )
    .unwrap();
    fs.insert(
        "lib/a.tyl",
        r#"import "local/util"; pub fn answer()->i64{twice(util::value())}"#,
    )
    .unwrap();
    fs.insert("lib/b.tyl", "fn twice(x:i64)->i64{x+x}").unwrap();
    let mut project = Project::default();
    for n in [21, 22] {
        fs.insert("util.tyl", format!("pub fn value()->i64{{{n}}}"))
            .unwrap();
        let module = project.compile_vfs(&fs, "main.tyl", true).unwrap();
        let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
        let mut frames = [Frame::default(); 8];
        assert_eq!(
            Vm::new(&module, &mut slots, &mut frames).call("main", &[], 500),
            Ok(Value::I64(n * 2))
        );
    }
    Compiler::default().compile_vfs(&fs, "main.tyl").unwrap();
    fs.insert(
        "util.tyl",
        r#"import "local/lib"; pub fn value()->i64{lib::answer()}"#,
    )
    .unwrap();
    assert!(
        project
            .compile_vfs(&fs, "main.tyl", true)
            .err()
            .unwrap()
            .message
            .contains("cycle")
    );
}
#[test]
fn invalid_paths_and_limits() {
    let fs = MemoryFs::new();
    for path in [
        "..",
        "../x",
        "/etc",
        "./file",
        "foo//bar",
        "a/../b",
        r"C:\a",
        "file:stream",
        "a\0b",
    ] {
        assert_eq!(
            fs.insert(path, "").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    fs.insert(
        "main.tyl",
        r#"import "../outside" as bad; fn main(){bad::run();}"#,
    )
    .unwrap();
    assert!(
        Project::default()
            .compile_vfs(&fs, "main.tyl", true)
            .is_err()
    );
    fs.insert("main.tyl", [255]).unwrap();
    assert_eq!(
        Project::default()
            .compile_vfs(&fs, "main.tyl", true)
            .err()
            .unwrap()
            .code,
        "E001"
    );
    fs.insert("main.tyl", vec![b' '; MAX_BYTES + 1]).unwrap();
    assert!(
        Project::default()
            .compile_vfs(&fs, "main.tyl", false)
            .is_err()
    );
}
#[cfg(any(unix, windows))]
#[test]
fn rooted_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("root");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("main.tyl"), "fn main()->i64{helper()}").unwrap();
    std::fs::write(dir.join("helper.tyl"), "fn helper()->i64{1}").unwrap();
    let fs = OsFs::new(&dir).unwrap();
    Project::default().compile_vfs(&fs, ".", true).unwrap();
    assert!(fs.read("../other").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path(), dir.join("escape")).unwrap();
        assert_eq!(
            fs.read("escape/root/main.tyl").unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        let lower = MemoryFs::new();
        lower.insert("escape/root/main.tyl", "shadowed").unwrap();
        assert_eq!(
            OverlayFs::new(fs, lower)
                .read("escape/root/main.tyl")
                .unwrap_err()
                .kind(),
            ErrorKind::PermissionDenied
        );
    }
}
