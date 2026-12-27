#![cfg(feature = "compiler")]
use tyle::{Config, ConfigError, Tyle, ValidationIssue};

#[derive(Debug, Tyle)]
struct Settings {
    #[tyle(default = 80)]
    port: i64,
    names: Vec<String>,
}
#[derive(Tyle)]
struct Context {
    name: String,
}

#[test]
fn typed_context_and_defaults() {
    let cfg = Config::<Settings>::new()
        .context(Context {
            name: "test".into(),
        })
        .load_str("pub fn config(ctx:Context)->Settings { .{names:[ctx.name]} }")
        .unwrap();
    assert_eq!(cfg.port, 80);
    assert_eq!(cfg.names, ["test"]);
}
#[test]
fn locations() {
    let src = "pub fn config()->Settings {\n  .{names:[\"好\",\"bad\"],port:0}\n}";
    let error = Config::<Settings>::new()
        .validate(|cfg, issues| {
            if cfg.port == 0 {
                issues.push(ValidationIssue::new("port", "bad port"));
            }
            issues.push(ValidationIssue::new("names[1]", "bad name"));
        })
        .load_str(src)
        .unwrap_err();
    let ConfigError::Validation { issues, .. } = error else {
        panic!("{error}")
    };
    assert_eq!(issues.len(), 2);
    let loc = issues[1].location.as_ref().unwrap();
    assert_eq!(&src[loc.span.start..loc.span.end], "\"bad\"");
    assert_eq!((loc.line, loc.column), (2, 16));
}
#[test]
fn script_errors() {
    let src = r#"pub fn config()->Result<Settings,Vec<ValidationIssue>> {
    .Err([.{path:"names",message:"missing"}])
 }"#;
    let err = Config::<Settings>::new().load_str(src).unwrap_err();
    assert!(
        matches!(&err, ConfigError::Validation{issues,..} if issues[0].message=="missing"),
        "{err}"
    );
}
#[test]
fn typo() {
    let err = Config::<Settings>::new()
        .load_str("pub fn config()->Settings { .{names:[],prot:1} }")
        .unwrap_err();
    assert!(matches!(&err,ConfigError::Load{location:Some(loc),..} if loc.line==1));
    assert!(err.to_string().contains("Did you mean `port`"), "{err}");
}

#[test]
fn file_and_limits() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/config.tyl");
    let cfg = Config::<Settings>::new().load(file).unwrap();
    assert_eq!(cfg.names, ["src", r"dir\file"]);
    let err = Config::<Settings>::from_host(tyle::Host::new().fuel(0))
        .load(file)
        .unwrap_err();
    assert!(matches!(
        err,
        ConfigError::Load {
            source: tyle::BindError::Link {
                source: tyle::Failure {
                    trap: tyle::Trap::OutOfFuel,
                    ..
                }
            },
            ..
        }
    ));
    let err = Config::<Settings>::new()
        .validate(|_, issues| issues.push(ValidationIssue::new("names[1]", "invalid")))
        .load(file)
        .unwrap_err();
    assert!(matches!(err,ConfigError::Validation{issues,..} if issues[0].location.is_none()));
}
