#![cfg(feature = "compiler")]
use tyle::{Config, ConfigError, Host, Tyle, ValidationIssue, vfs::*};
#[derive(Debug, Tyle)]
struct Settings {
    #[tyle(default = 80)]
    port: i64,
    name: String,
}
#[test]
fn config_imports() {
    let fs = MemoryFs::new();
    fs.insert(
        "config.tyl",
        r#"import "local/env";
pub fn config()->Settings{.{name:env::name()}}"#,
    )
    .unwrap();
    fs.insert("env/main.tyl", "pub fn name()->str{value()}")
        .unwrap();
    fs.insert("env/value.tyl", r#"fn value()->str{"dev"}"#)
        .unwrap();
    let settings = Config::<Settings>::new()
        .vfs(fs.clone())
        .load("config.tyl")
        .unwrap();
    assert_eq!(settings.port, 80);
    assert_eq!(settings.name, "dev");
    let error = Config::<Settings>::new()
        .vfs(fs.clone())
        .validate(|_, issues| issues.push(ValidationIssue::new("name", "bad")))
        .load("config.tyl")
        .unwrap_err();
    assert!(
        matches!(error,ConfigError::Validation{issues,..} if issues[0].location.unwrap().line==2)
    );
    fs.insert("env/value.tyl", "\nfn value()->str{123}")
        .unwrap();
    let error = Config::<Settings>::new()
        .vfs(fs)
        .load("config.tyl")
        .unwrap_err();
    assert!(
        matches!(&error,ConfigError::Load{file,location:Some(loc),..} if file=="env/value.tyl" && loc.line==2),
        "{error}"
    );
}
#[test]
fn host_overlay() {
    let fs = MemoryFs::new();
    fs.insert(
        "app.tyl",
        r#"import "local/lib/math"; pub fn answer()->i64{math::answer()}"#,
    )
    .unwrap();
    fs.insert("lib/math.tyl", "pub fn answer()->i64{1}")
        .unwrap();
    let edits = MemoryFs::new();
    edits
        .insert("lib/math.tyl", "pub fn answer()->i64{42}")
        .unwrap();
    let mut workspace = Host::new()
        .vfs(OverlayFs::new(edits, fs))
        .load_file("app.tyl")
        .unwrap();
    assert_eq!(workspace.call::<i64>("answer", ()).unwrap(), 42);
}

#[tyle::export]
fn scale(x: i64) -> i64 {
    x * 2
}

#[test]
fn grants_are_independent_of_sources() {
    let fs = MemoryFs::new();
    fs.insert("main.tyl", "pub fn run()->i64{scale(21)}")
        .unwrap();
    assert!(Host::new().vfs(fs.clone()).load_file("main.tyl").is_err());
    let mut workspace = Host::new()
        .export(scale::binding(1))
        .vfs(fs.clone())
        .load_file("main.tyl")
        .unwrap();
    assert_eq!(workspace.call::<i64>("run", ()).unwrap(), 42);
    fs.insert(
        "main.tyl",
        r#"pub fn run()->str{fs::read_to_string("secret")}"#,
    )
    .unwrap();
    assert!(Host::new().vfs(fs).load_file("main.tyl").is_err());
}
