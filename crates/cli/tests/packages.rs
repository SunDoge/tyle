use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn temp(name: &str) -> Dir {
    let dir = std::env::temp_dir().join(format!("tyle-project-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    Dir(dir)
}
fn run(dir: &Path, args: &[&str], status: i32) -> Output {
    run_cached(dir, &dir.join("test-cache"), args, status)
}
fn run_cached(dir: &Path, cache: &Path, args: &[&str], status: i32) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_tyle"))
        .env("TYLE_MODULE_CACHE", cache)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(status),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result
}
fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    String::from_utf8(o.stdout).unwrap().trim().to_owned()
}
#[test]
fn project_diagnostics_and_stack_positions() {
    let dir = temp("positions");
    let root = &dir.0;
    run(root, &["init", "example.org/test"], 0);
    run(root, &["init", "another"], 1);
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(
        root.join("main.tyl"),
        "import \"local/lib\";\nfn main()->i64{lib::load()}",
    )
    .unwrap();
    let path = root.join("lib/error.tyl");
    let bad = "// 🐚\npub fn load()->i64{missing}";
    fs::write(&path, bad).unwrap();
    let o = run(root, &["check", "--json", "."], 1);
    let d: serde_json::Value = serde_json::from_slice(&o.stderr).unwrap();
    assert!(d["file"].as_str().unwrap().ends_with("lib/error.tyl"));
    assert_eq!(d["start"], bad.find("missing").unwrap());
    fs::write(&path, bad.replace("missing", "1/0")).unwrap();
    let o = run(root, &["run", "."], 2);
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(
        err.contains("lib/error.tyl:2:20: T006") && err.contains("main.tyl:2:16)"),
        "{err}"
    );
    fs::write(&path, [0xff]).unwrap();
    let o = run(root, &["check", "--json", "."], 1);
    assert!(String::from_utf8_lossy(&o.stderr).contains("E001"));
}
#[test]
fn selected_packages_share_one_verified_offline_snapshot() {
    let dir = temp("git");
    let repo = dir.0.join("repo");
    let app = dir.0.join("app");
    fs::create_dir_all(repo.join("packages/ui/widgets")).unwrap();
    fs::create_dir_all(repo.join("packages/math")).unwrap();
    fs::create_dir_all(repo.join("common")).unwrap();
    fs::create_dir(&app).unwrap();
    run(&repo, &["init", "example.org/lib"], 0);
    run(&app, &["init", "example.org/app"], 0);
    fs::write(repo.join("common/helper.tyl"), "pub fn width()->i64{40}").unwrap();
    fs::write(
        repo.join("packages/ui/calc.tyl"),
        "import \"local/common\"; pub fn measure()->i64{common::width()}",
    )
    .unwrap();
    fs::write(
        repo.join("packages/ui/widgets/bar.tyl"),
        "pub fn margin()->i64{2}",
    )
    .unwrap();
    fs::write(
        repo.join("packages/math/add.tyl"),
        "pub fn measure()->i64{7}",
    )
    .unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "tyle.toml", "common", "packages"]);
    git(&repo, &["commit", "-qm", "first"]);
    git(&repo, &["tag", "v1"]);
    let first = git(&repo, &["rev-parse", "HEAD"]);
    let url = format!("file://{}", repo.display());
    let add = |alias: &str, path: &str, code| {
        run(
            &app,
            &[
                "add",
                alias,
                "--git",
                &url,
                "--tag",
                "v1",
                "--package",
                path,
            ],
            code,
        );
    };
    add("ui", "packages/ui", 0);
    add("math", "packages/math", 0);
    let manifest = fs::read_to_string(app.join("tyle.toml")).unwrap();
    add("bad", "../escape", 1);
    add("bad", "missing", 1);
    assert_eq!(fs::read_to_string(app.join("tyle.toml")).unwrap(), manifest);
    let lock = fs::read_to_string(app.join("tyle.lock")).unwrap();
    assert_eq!(lock.matches(&first).count(), 2);
    let main = app.join("main.tyl");
    fs::write(&main,"import \"ui\"; import \"ui/widgets\" as bar; import \"math\"; fn main()->i64{ui::measure()+bar::margin()+math::measure()}").unwrap();
    let invoke = || run(&app, &["run", "."], 0).stdout;
    assert_eq!(invoke(), b"49\n");
    fs::write(repo.join("common/helper.tyl"), "pub fn width()->i64{999}").unwrap();
    git(&repo, &["commit", "-qam", "second"]);
    git(&repo, &["tag", "-f", "v1"]);
    run(&app, &["fetch"], 0);
    assert_eq!(fs::read_to_string(app.join("tyle.lock")).unwrap(), lock);
    fs::rename(&repo, dir.0.join("offline")).unwrap();
    assert_eq!(invoke(), b"49\n");
    fs::write(&main, "import \"ui\"; fn main()->i64{ui::measure()}").unwrap();
    fs::write(
        app.join("tyle.toml"),
        manifest.replace("packages/ui", "packages/math"),
    )
    .unwrap();
    run(&app, &["check", "."], 1);
    run(&app, &["fetch"], 0);
    assert_eq!(invoke(), b"7\n");
    let mut files = fs::read_dir(app.join("test-cache/v1"))
        .unwrap()
        .filter(|f| f.as_ref().unwrap().path().extension().unwrap() == "json");
    let cache = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    run(&app, &["bundle", ".", "-o", "locked.tylb"], 0);
    fs::write(cache, "{}").unwrap();
    assert_eq!(run(&app, &["run", "locked.tylb"], 0).stdout, b"7\n");
    run(&app, &["run", "."], 1);
}
#[cfg(unix)]
#[test]
fn local_packages_reject_symlink_traversal() {
    let dir = temp("links");
    run(&dir.0, &["init", "localtest"], 0);
    fs::write(
        dir.0.join("main.tyl"),
        "import \"local/alias\"; fn main()->i64{1}",
    )
    .unwrap();
    std::os::unix::fs::symlink("..", dir.0.join("alias")).unwrap();
    run(&dir.0, &["check", "."], 1);
}

#[test]
fn cli_rejects_invalid_module_paths() {
    let dir = temp("module-paths");
    run(&dir.0, &["init", "localtest"], 0);
    for path in ["/local/lib", "local//lib", "local/../lib", "local/lib/"] {
        fs::write(
            dir.0.join("main.tyl"),
            format!(r#"import "{path}" as lib; fn main()->i64{{1}}"#),
        )
        .unwrap();
        let result = run(&dir.0, &["check", "."], 1);
        let err = String::from_utf8(result.stderr).unwrap();
        assert!(err.contains("invalid module specifier"), "{path}: {err}");
    }
}

#[test]
fn test_runner_finds_root_tests_and_isolates_traps() {
    let root = temp("suite");
    let d = &root.0;
    fs::create_dir(d.join("helper")).unwrap();
    fs::write(d.join("tyle.toml"), "[package]\nname='example.org/suite'").unwrap();
    fs::write(
        d.join("helper/lib.tyl"),
        "pub fn answer()->i64{42} #[test] fn ignored()->bool{false}",
    )
    .unwrap();
    fs::write(
        d.join("a.tyl"),
        "import \"local/helper\" as lib; #[test] fn value()->bool{lib::answer()==42}",
    )
    .unwrap();
    fs::write(d.join("b.tyl"), "#[test] fn another()->bool{true}").unwrap();
    let out = run(d, &["test"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("2 passed, 0 failed"));
    let file = d.join("b.tyl");
    fs::write(&file,"#[test] fn timed()->bool{loop{}} #[test] fn bad()->bool{false} #[test] fn good()->bool{true}").unwrap();
    let out = run(d, &["test", "--fuel", "40", "b.tyl"], 2);
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed, 2 failed"));
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(errors.contains("OutOfFuel") && errors.contains("E403"));
    for src in [
        "#[test] fn f(x:i64)->bool{true}",
        "#[test] fn f(){}",
        "#[test] fn f<T>()->bool{true}",
    ] {
        fs::write(&file, src).unwrap();
        assert!(String::from_utf8_lossy(&run(d, &["check", "b.tyl"], 1).stderr).contains("E256"));
    }
    fs::write(&file, "fn f(){}").unwrap();
    run(d, &["test", "b.tyl"], 1);
    fs::write(&file, include_str!("../../../examples/schema.tyl")).unwrap();
    let out = run(d, &["test", "b.tyl"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("5 passed, 0 failed"));
}

#[test]
fn formatter_preserves_comments_strings_and_tokens() {
    let root = temp("fmt");
    let d = &root.0;
    let file = d.join("input.tyl");
    let source = r#"// before
fn main()->str{let x=2;// number
"${"a//b"} ${x}"}"#;
    fs::write(&file, source).unwrap();
    run(d, &["fmt", "--check"], 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
    run(d, &["fmt"], 0);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        concat!(
            "// before\nfn main() -> str {\n    let x = 2; // number\n",
            r#"    "${"a//b"} ${x}""#,
            "\n}\n"
        )
    );
    run(d, &["fmt", "--check"], 0);
    assert_eq!(run(d, &["run", "input.tyl"], 0).stdout, b"a//b 2\n");
    fs::write(&file, "fn main(){").unwrap();
    run(d, &["fmt", "input.tyl"], 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), "fn main(){");
}

#[test]
fn examples_are_idempotent_and_still_compile() {
    let dir = temp("all-examples");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut originals = vec![];
    for file in fs::read_dir(root).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|e| e != "tyl") {
            continue;
        }
        let copy = dir.0.join(path.file_name().unwrap());
        fs::copy(&path, &copy).unwrap();
        originals.push((path, copy));
    }
    assert!(!originals.is_empty());
    run(&dir.0, &["fmt"], 0);
    run(&dir.0, &["fmt", "--check"], 0);
    for (path, copy) in originals {
        if tyle_compiler::compile(&fs::read(&path).unwrap()).is_ok() {
            tyle_compiler::compile(&fs::read(copy).unwrap())
                .unwrap_or_else(|e| panic!("{path:?}: {e}"));
        }
    }
}

#[test]
fn path_repository_is_live_and_its_bundle_is_portable() {
    let d = temp("bundled-path");
    let app = d.0.join("app");
    let repo = app.join("repos/toolkit");
    fs::create_dir_all(repo.join("packages/ui")).unwrap();
    fs::create_dir(repo.join("common")).unwrap();
    fs::create_dir(repo.join("unused")).unwrap();
    run(&repo, &["init", "example.org/toolkit"], 0);
    run(&app, &["init", "example.org/app"], 0);
    fs::write(repo.join("unused/secret.tyl"), "bad code").unwrap();
    fs::write(
        repo.join("packages/ui/lib.tyl"),
        r#"import "local/common"; pub fn width()->i64{common::value()}"#,
    )
    .unwrap();
    let source = repo.join("common/base.tyl");
    fs::write(&source, "pub fn value()->i64{42}").unwrap();
    fs::write(
        app.join("main.tyl"),
        r#"import "ui"; fn main()->i64{ui::width()}"#,
    )
    .unwrap();
    run(
        &app,
        &[
            "add",
            "ui",
            "--path",
            "repos/toolkit",
            "--package",
            "packages/ui",
        ],
        0,
    );
    let skipped = run(&app, &["vendor"], 0);
    assert!(String::from_utf8_lossy(&skipped.stderr).contains("path dependencies"));
    assert!(!app.join("vendor").exists());
    assert!(!app.join(".tyle-cache").exists());
    assert!(
        !fs::read_to_string(app.join("tyle.lock"))
            .unwrap()
            .contains("toolkit")
    );
    assert_eq!(run(&app, &["run", "."], 0).stdout, b"42\n");
    run(&app, &["bundle", ".", "-o", "../app.tylb"], 0);
    run(&app, &["bundle", ".", "-o", "../again.tylb"], 0);
    let bundle = fs::read_to_string(d.0.join("app.tylb")).unwrap();
    assert_eq!(bundle, fs::read_to_string(d.0.join("again.tylb")).unwrap());
    assert!(!bundle.contains("secret.tyl") && !bundle.contains("repos/toolkit"));
    fs::write(source, "pub fn value()->i64{7}").unwrap();
    assert_eq!(run(&app, &["run", "."], 0).stdout, b"7\n");
    fs::remove_dir_all(app).unwrap();
    assert_eq!(run(&d.0, &["run", "app.tylb"], 0).stdout, b"42\n");
    run(&d.0, &["check", "app.tylb"], 0);
    let inspect = run(&d.0, &["inspect", "app.tylb", "--json"], 0);
    assert!(
        String::from_utf8(inspect.stdout)
            .unwrap()
            .contains("example.org/toolkit//packages/ui/lib.tyl")
    );
    let mut invalid: serde_json::Value = serde_json::from_str(&bundle).unwrap();
    invalid["content"]["project"]["packages"]["example.org/app//"]["imports"] =
        serde_json::json!({});
    fs::write(d.0.join("invalid.tylb"), invalid.to_string()).unwrap();
    run(&d.0, &["check", "invalid.tylb"], 1);
}

#[test]
fn path_dependencies_are_explicit_and_root_only() {
    let d = temp("path-errors");
    let app = d.0.join("app");
    let lib = d.0.join("lib");
    fs::create_dir(&app).unwrap();
    fs::create_dir(&lib).unwrap();
    run(&app, &["init", "app"], 0);
    fs::write(
        lib.join("tyle.toml"),
        "[package]\nname='lib'\n[dependencies]\nx={path='../app'}",
    )
    .unwrap();
    run(&app, &["add", "lib", "--path", "../lib"], 1);
    fs::write(lib.join("tyle.toml"), "[package]\nname='lib'").unwrap();
    fs::write(lib.join("a.tyl"), "pub fn answer()->i64{42}").unwrap();
    run(&app, &["add", "lib", "--path", "../lib", "--tag", "v1"], 1);
    run(
        &app,
        &["add", "lib", "--path", "../lib", "--package", ".."],
        1,
    );
    run(&app, &["add", "lib", "--path", "../lib"], 0);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../lib", app.join("alias")).unwrap();
        run(&app, &["add", "bad", "--path", "alias"], 1);
    }
    fs::write(app.join("tyle.toml"),"[package]\nname='app'\n[dependencies]\nx={path='../lib',git='https://example.org/lib',tag='v1'}").unwrap();
    run(&app, &["fetch"], 1);
}

#[test]
fn single_file_bundle_checks_before_replacing_and_rejects_unknown_versions() {
    let d = temp("bundle-file");
    let source = d.0.join("main.tyl");
    fs::write(&source, include_str!("../../../examples/quickstart.tyl")).unwrap();
    run(&d.0, &["bundle", "main.tyl", "-o", "demo.tylb"], 0);
    fs::write(&source, "invalid").unwrap();
    run(&d.0, &["bundle", "main.tyl", "-o", "demo.tylb"], 1);
    run(&d.0, &["bundle", "main.tyl", "-o", "main.tyl"], 3);
    assert_eq!(run(&d.0, &["run", "demo.tylb"], 0).stdout, b"42\n");
    run(&d.0, &["test", "demo.tylb"], 0);
    run(&d.0, &["run", "--fuel", "1", "demo.tylb"], 2);
    fs::write(
        d.0.join("demo.tylb"),
        r#"{"version":2,"content":{"file":"fn main(){}"}}"#,
    )
    .unwrap();
    let err = run(&d.0, &["check", "--json", "demo.tylb"], 1);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&err.stderr).unwrap()["code"],
        "E420"
    );
}

#[test]
fn shared_cache_locks_and_vendoring_are_independent() {
    let dir = temp("shared-cache");
    let cache = dir.0.join("cache");
    let repo = dir.0.join("repo");
    fs::create_dir(&repo).unwrap();
    run(&repo, &["init", "example.org/lib"], 0);
    fs::write(repo.join("lib.tyl"), "pub fn value()->i64{42}").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    git(&repo, &["tag", "v1"]);
    let rev = git(&repo, &["rev-parse", "HEAD"]);
    let url = format!("file://{}", repo.display());
    let app = |name: &str| {
        let p = dir.0.join(name);
        fs::create_dir(&p).unwrap();
        run(&p, &["init", name], 0);
        fs::write(
            p.join("main.tyl"),
            r#"import "lib";fn main()->i64{lib::value()}"#,
        )
        .unwrap();
        p
    };
    let a = app("first");
    let b = app("second");
    let c = app("third");
    let add = ["add", "lib", "--git", &url, "--tag", "v1"];
    run_cached(&a, &cache, &add, 0);
    let lock = fs::read(a.join("tyle.lock")).unwrap();
    assert!(!a.join(".tyle-cache").exists());
    let hash = fs::read_dir(cache.join("v1"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    fs::write(&hash, "broken").unwrap();
    run_cached(&a, &cache, &["run", "."], 1);
    run_cached(&a, &cache, &["fetch"], 0);
    assert_eq!(lock, fs::read(a.join("tyle.lock")).unwrap());
    // With no upstream, a new lock can be generated from either reference.
    fs::remove_dir_all(&repo).unwrap();
    run_cached(&b, &cache, &add, 0);
    run_cached(&c, &cache, &["add", "lib", "--git", &url, "--rev", &rev], 0);
    for p in [&a, &b, &c] {
        assert_eq!(run_cached(p, &cache, &["run", "."], 0).stdout, b"42\n");
    }
    // Reject unpinned input even when the shared index knows the tag.
    fs::remove_file(c.join("tyle.lock")).unwrap();
    run_cached(&c, &cache, &["check", "."], 1);
    run_cached(&c, &cache, &["vendor"], 1);
    #[cfg(unix)]
    {
        let external = dir.0.join("outside");
        fs::create_dir(&external).unwrap();
        std::os::unix::fs::symlink(&external, a.join("vendor")).unwrap();
        run_cached(&a, &cache, &["vendor"], 1);
        assert!(fs::read_dir(external).unwrap().next().is_none());
        fs::remove_file(a.join("vendor")).unwrap();
    }
    run_cached(&a, &cache, &["vendor"], 0);
    let snapshot = a.join("vendor/tyle").join(hash.file_name().unwrap());
    let bytes = fs::read(&snapshot).unwrap();
    fs::write(&snapshot, "{}").unwrap();
    run_cached(&a, &cache, &["check", "."], 1);
    fs::write(&snapshot, &bytes).unwrap();
    fs::remove_dir_all(&cache).unwrap();
    run_cached(&a, &cache, &["vendor"], 0);
    assert_eq!(run_cached(&a, &cache, &["run", "."], 0).stdout, b"42\n");
    run_cached(&b, &cache, &["check", "."], 1);
    assert!(!cache.exists());
    // A legacy local cache is read without writes until an explicit fetch.
    fs::create_dir(b.join(".tyle-cache")).unwrap();
    fs::write(
        b.join(".tyle-cache").join(hash.file_stem().unwrap()),
        &bytes,
    )
    .unwrap();
    run_cached(&b, &cache, &["check", "."], 0);
    assert!(!cache.exists());
    run_cached(&b, &cache, &["fetch"], 0);
    assert_eq!(fs::read(hash).unwrap(), bytes);
    assert_eq!(fs::read(a.join("tyle.lock")).unwrap(), lock);
}

#[test]
fn cache_location_is_configurable_and_read_only() {
    let d = temp("xdg-cache");
    let output = Command::new(env!("CARGO_BIN_EXE_tyle"))
        .env_remove("TYLE_MODULE_CACHE")
        .env("XDG_CACHE_HOME", &d.0)
        .args(["cache", "dir"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        d.0.join("tyle/modules").to_str().unwrap()
    );
    assert!(!d.0.join("tyle").exists());
    run_cached(&d.0, Path::new("relative"), &["cache", "dir"], 1);
}

#[test]
fn tree_shaking_drops_unused_packages_and_preserves_file_aliases() {
    let d = temp("shake-project");
    let root = &d.0;
    run(root, &["init", "example.org/shake"], 0);
    for (name, n) in [("one", 40), ("two", 2), ("debug", 100)] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(
            root.join(name).join("helpers.tyl"),
            format!("pub fn value()->i64{{{n}}} pub fn unused()->i64{{-1}}"),
        )
        .unwrap();
    }
    fs::write(
        root.join("main.tyl"),
        r#"import "local/one" as ui;
        import "local/debug" as dev;
        pub fn diagnostics()->i64{dev::value()}
        fn main()->i64{ui::value()+second()}"#,
    )
    .unwrap();
    fs::write(
        root.join("second.tyl"),
        r#"import "local/two" as ui;fn second()->i64{ui::value()}"#,
    )
    .unwrap();
    run(
        root,
        &["bundle", ".", "--tree-shake", "-o", "default.tylb"],
        0,
    );
    assert!(
        fs::read_to_string(root.join("default.tylb"))
            .unwrap()
            .contains("diagnostics")
    );
    run(
        root,
        &["bundle", ".", "--entry", "main", "-o", "app.tylb"],
        0,
    );
    let archive = fs::read_to_string(root.join("app.tylb")).unwrap();
    for removed in ["unused", "diagnostics", "debug"] {
        assert!(!archive.contains(removed), "{archive}");
    }
    assert_eq!(run(root, &["run", "app.tylb"], 0).stdout, b"42\n");
    run(
        root,
        &["bundle", ".", "--entry", "absent", "-o", "app.tylb"],
        1,
    );
    assert_eq!(fs::read_to_string(root.join("app.tylb")).unwrap(), archive);
}

#[test]
fn usage_commands_reject_duplicate_scalars_and_accept_multiple_entries() {
    let d = temp("usage");
    let dir = &d.0;
    fs::write(
        dir.join("app.tyl"),
        include_bytes!("../../../examples/inspect.tyl"),
    )
    .unwrap();
    let help = run(dir, &["bundle", "--help"], 0);
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("--tree-shake")
    );
    for args in [
        &["check", "--json", "--json", "app.tyl"][..],
        &["run", "--fuel", "1", "--fuel", "2", "app.tyl"],
        &["bundle", "app.tyl", "-o", "a.tylb", "--output", "b.tylb"],
    ] {
        assert!(run(dir, args, 3).stderr.starts_with(b"E400"));
    }
    run(
        dir,
        &[
            "bundle",
            "app.tyl",
            "--entry",
            "main",
            "--entry",
            "debug_upload",
            "--output",
            "both.tylb",
        ],
        0,
    );
    let archive = fs::read_to_string(dir.join("both.tylb")).unwrap();
    assert!(
        archive.contains("debug_upload")
            && archive.contains("upload")
            && !archive.contains("unused")
    );
}

#[test]
fn lint_levels_locations_and_policy() {
    let root = temp("lint-check");
    let d = &root.0;
    let src = "fn main()->i64{let _tag=\"你好\";let x=1;return 2;return 3;}";
    fs::write(d.join("app.tyl"), src).unwrap();
    for (flags, status, level) in [
        (&["check", "--json", "app.tyl"][..], 0, "warning"),
        (&["check", "--strict", "--json", "app.tyl"][..], 1, "error"),
    ] {
        let output = run(d, flags, status);
        assert!(output.stdout.is_empty());
        let rows: Vec<serde_json::Value> = String::from_utf8(output.stderr)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["code"], "unused_variable");
        assert_eq!(rows[0]["start"], src.find("x=").unwrap());
        assert_eq!(rows[0]["end"], src.find("x=").unwrap() + 1);
        assert_eq!(rows[1]["code"], "unreachable_code");
        assert!(rows.iter().all(|r| r["severity"] == level));
    }
    fs::write(d.join("app.tyl"),r#"import fn fetch(path:str)->i64; fn load()->i64{"图标" |> fetch()} fn main()->i64{load()}"#).unwrap();
    let out = run(
        d,
        &[
            "check",
            "--deny-host",
            "read",
            "--deny-host",
            "fetch",
            "app.tyl",
        ],
        1,
    );
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(
        text.contains("error[denied_host]") && text.contains("图标") && text.contains("main"),
        "{text}"
    );
    run(
        d,
        &["check", "--strict", "--deny-host", "read", "app.tyl"],
        0,
    );
}

#[test]
fn lint_imports_are_file_local() {
    let root = temp("lint-imports");
    let d = &root.0;
    fs::create_dir(d.join("helper")).unwrap();
    fs::write(d.join("tyle.toml"), "[package]\nname='app'").unwrap();
    fs::write(d.join("helper/lib.tyl"), "pub fn answer()->i64{42}").unwrap();
    fs::write(
        d.join("a.tyl"),
        r#"import "local/helper" as h;fn main()->i64{h::answer()}"#,
    )
    .unwrap();
    fs::write(
        d.join("b.tyl"),
        "// 模块\nimport \"local/helper\" as h; fn other(){}",
    )
    .unwrap();
    let out = run(d, &["check", "--strict", "--json", "."], 1);
    let row: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(row["code"], "unused_import");
    assert!(row["file"].as_str().unwrap().ends_with("b.tyl"));
    assert_eq!(row["start"], "// 模块\n".len());
}

#[test]
fn discover_and_run_individual_cases() {
    let dir = temp("cases");
    let d = &dir.0;
    fs::write(d.join("a.tyl"), include_str!("../../../examples/cases.tyl")).unwrap();
    let command = |args: &[&str], status| {
        let out = run(d, args, status);
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let list = command(&["test", "--list", "--json", "a.tyl"], 0);
    let tests = list["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 4);
    assert_eq!(tests[0]["id"], "math::addition::positive");
    assert_eq!(tests[0]["arguments"], serde_json::json!([1, 2, 3]));
    assert_eq!(tests[0]["line"], 3);
    assert_eq!(tests[1]["case"], "negative");
    assert_eq!(tests[2]["id"], "math::addition[2]");
    assert_eq!(tests[3]["ignored"], true);
    let all = command(&["test", "--json", "a.tyl"], 0);
    assert_eq!(all["passed"], 3);
    assert_eq!(all["ignored"], 1);
    let one = command(
        &[
            "test",
            "--json",
            "--exact",
            "math::addition::negative",
            "a.tyl",
        ],
        0,
    );
    assert_eq!(one["tests"].as_array().unwrap().len(), 1);
    assert_eq!(one["tests"][0]["status"], "passed");
    assert_eq!(
        command(&["test", "--json", "--ignored", "a.tyl"], 0)["passed"],
        1
    );
    let filtered = run(d, &["test", "--filter", "addition", "a.tyl"], 0);
    assert!(String::from_utf8_lossy(&filtered.stdout).contains("3 passed, 0 failed"));
    run(d, &["test", "--exact", "unknown", "a.tyl"], 1);
    run(d, &["test", "--filter", "a", "--exact", "b", "a.tyl"], 3);
}
#[test]
fn case_discovery_does_not_run_arguments_or_tests() {
    let dir = temp("case-traps");
    let d = &dir.0;
    fs::write(
        d.join("a.tyl"),
        r#"#[test] #[case::trap(1/0)] #[case::failure(0)] #[case::success(1)]
    fn positive(n:i64)->bool{0<n}"#,
    )
    .unwrap();
    run(d, &["test", "--list", "--fuel", "0", "a.tyl"], 0);
    let out = run(d, &["test", "--json", "a.tyl"], 2);
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["passed"], 1);
    assert_eq!(result["failed"], 2);
    assert_eq!(result["tests"][0]["error"]["message"], "DivisionByZero");
    assert_eq!(result["tests"][1]["error"]["code"], "E403");
    run(d, &["test", "--exact", "positive::success", "a.tyl"], 0);
    for invalid in [
        "#[case(1)] fn f(n:i64)->bool{true}",
        "#[ignore] fn f()->bool{true}",
        "#[test] #[case(true)] fn f(n:i64)->bool{true}",
        "#[test] #[case::x(1)] #[case::x(2)] fn f(n:i64)->bool{true}",
        "#[test] #[case(1)] fn f(n:i64)->i64{n}",
    ] {
        fs::write(d.join("a.tyl"), invalid).unwrap();
        run(d, &["check", "a.tyl"], 1);
    }
}

#[test]
fn case_metadata_across_files_and_json_stdout() {
    let dir = temp("cases-project");
    let d = &dir.0;
    fs::create_dir(d.join("lib")).unwrap();
    fs::write(d.join("tyle.toml"), "[package]\nname='app'").unwrap();
    fs::write(
        d.join("lib/lib.tyl"),
        "pub fn sum(a:i64,b:i64)->i64{a+b} #[test] #[case(0)] fn private(x:i64)->bool{false}",
    )
    .unwrap();
    fs::write(d.join("a.tyl"), "fn extra()->i64{0}").unwrap();
    fs::write(
        d.join("b.tyl"),
        r#"import "local/lib";
#[test]
#[case(lib::sum(1,2),"🙂")]
fn total(x:i64,s:str)->bool{println(s); x==3}"#,
    )
    .unwrap();
    let out = run(d, &["test", "--list", "--json", "."], 0);
    assert!(out.stderr.is_empty());
    let manifest: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(manifest["tests"].as_array().unwrap().len(), 1);
    let test = &manifest["tests"][0];
    assert_eq!(test["id"], "total[0]");
    assert!(test["file"].as_str().unwrap().ends_with("b.tyl"));
    assert_eq!(test["line"], 3);
    assert_eq!(test["arguments"][0]["source"], "lib::sum(1,2)");
    let inspect = run(d, &["inspect", "--json", "."], 0);
    let info: serde_json::Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(manifest["tests"], info["tests"]);
    let executed = run(d, &["test", "--json", "."], 0);
    let info: serde_json::Value = serde_json::from_slice(&executed.stdout).unwrap();
    assert_eq!(info["passed"], 1);
    assert_eq!(executed.stderr, "🙂\n".as_bytes());
}

#[test]
fn each_case_has_a_fresh_budget_and_ignore_applies_to_all_cases() {
    let dir = temp("case-fuel");
    let d = &dir.0;
    fs::write(
        d.join("a.tyl"),
        r#"
        #[test] #[case::hang(true)] #[case::quick(false)]
        fn budget(hang:bool)->bool{while hang{} true}

        #[ignore] #[test] #[case(1)] #[case(0)]
        fn skip(x:i64)->bool{x==1}
    "#,
    )
    .unwrap();
    let out = run(d, &["test", "--json", "--fuel", "40", "a.tyl"], 2);
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["tests"][0]["error"]["message"], "OutOfFuel");
    assert_eq!(result["tests"][1]["status"], "passed");
    assert_eq!(result["ignored"], 2);
    run(d, &["test", "--ignored", "--exact", "skip[1]", "a.tyl"], 1);
    run(d, &["test", "--ignored", "--exact", "skip[0]", "a.tyl"], 0);
}
