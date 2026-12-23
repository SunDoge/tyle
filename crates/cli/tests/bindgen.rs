#![cfg(feature = "bindgen")]
use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);
impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("tyle-bindgen-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn run(&self, args: &[&str], success: bool) -> std::process::Output {
        let result = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .current_dir(&self.0)
            .arg("bindgen")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{result:?}");
        result
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn discover_only_marked_items_and_preserve_conditions() {
    let f = Fixture::new("modules");
    fs::write(
        f.0.join("main.rs"),
        r#"
        #[cfg(feature="gpu")] mod gpu;
        #[tyle::export] trait View {}
        #[tyle::export] impl Window {}
        mod nested { #[tyle::export(trailing)] pub fn visit() {} }
        pub fn helper() {}
    "#,
    )
    .unwrap();
    fs::create_dir(f.0.join("gpu")).unwrap();
    fs::write(
        f.0.join("gpu/mod.rs"),
        "#[cfg(unix)] #[tyle::export] pub fn draw() {}",
    )
    .unwrap();
    f.run(&["rust", "main.rs", "-o", "out.rs"], true);
    let code = fs::read_to_string(f.0.join("out.rs")).unwrap();
    for path in ["gpu::draw", "ViewBinding", "Window", "nested::visit"] {
        assert!(code.contains(&format!("{path}::binding(cost)")));
    }
    assert!(!code.contains("helper"));
    assert!(code.contains("#[cfg(feature = \"gpu\")]\n        #[cfg(unix)]"));
    f.run(&["rust", "main.rs", "-o", "out.rs", "--check"], true);
    fs::write(
        f.0.join("gpu/mod.rs"),
        "#[tyle::export] pub fn new_draw() {}",
    )
    .unwrap();
    f.run(&["rust", "main.rs", "-o", "out.rs", "--check"], false);
    assert_eq!(fs::read_to_string(f.0.join("out.rs")).unwrap(), code);
    f.run(&["rust", "main.rs", "-o", "main.rs"], false);
}

#[test]
fn custom_markers_are_opt_in() {
    let f = Fixture::new("marker");
    fs::write(
        f.0.join("lib.rs"),
        "mod ui { #[crate::widget] fn bar() {} }",
    )
    .unwrap();
    f.run(&["rust", "lib.rs", "-o", "out.rs"], false);
    f.run(
        &[
            "rust",
            "lib.rs",
            "-o",
            "out.rs",
            "--attribute",
            "crate::widget",
            "--callback",
            "widgets",
            "--flat",
        ],
        true,
    );
    assert!(
        fs::read_to_string(f.0.join("out.rs"))
            .unwrap()
            .contains("widgets! {\n    bar,")
    );
}

#[cfg(unix)]
#[test]
fn sdk_is_validated_before_replacement() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("sdk");
    let host = f.0.join("host");
    fs::write(
        &host,
        "#!/bin/sh\n[ \"$1\" = --tyle-sdk ] || exit 1\necho 'interface Measure { fn size() -> i64; } struct S { n: i64 } impl S { fn size(&self) -> i64 { self.n } } fn read(s: &S) -> i64 { let m: Measure = s; m.size() }'\n",
    )
    .unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
    f.run(&["sdk", "host", "-o", "sdk.tyl"], true);
    f.run(&["sdk", "host", "-o", "sdk.tyl", "--check"], true);
    let original = fs::read(f.0.join("sdk.tyl")).unwrap();
    fs::write(
        &host,
        "#!/bin/sh\necho 'interface Measure { fn size(self) -> i64; }'\n",
    )
    .unwrap();
    let failure = f.run(&["sdk", "host", "-o", "sdk.tyl"], false);
    let message = String::from_utf8_lossy(&failure.stderr);
    assert!(
        message.contains("E235") && message.contains("Rebuild the host"),
        "{message}"
    );
    assert_eq!(fs::read(f.0.join("sdk.tyl")).unwrap(), original);
    fs::write(&host, "#!/bin/sh\necho 'broken sdk'\n").unwrap();
    f.run(&["sdk", "host", "-o", "sdk.tyl"], false);
    assert!(
        fs::read_to_string(f.0.join("sdk.tyl"))
            .unwrap()
            .contains("fn size")
    );
}
