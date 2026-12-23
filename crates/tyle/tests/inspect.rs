#![cfg(feature = "compiler")]
use tyle::{Host, vm::VerifiedModule};
use tyle_compiler::{compile_ir, inspect::prune};

#[tyle::export]
fn image(path: &str) -> i64 {
    assert_eq!(path, "icons/search.svg");
    40
}
#[tyle::export]
fn translate(key: &str) -> i64 {
    assert_eq!(key, "search.title");
    2
}

#[test]
fn generated_bindings_link_only_the_pruned_module() {
    let compile = || compile_ir(include_bytes!("../../../examples/inspect.tyl")).unwrap();
    let host = || Host::new().exports(include!("fixtures/inspect.rs"));
    assert!(host().link(VerifiedModule::from_ir(compile())).is_err());
    let pruned = prune(compile().compact_ir(), &["main"]).unwrap();
    assert_eq!(pruned.function_count(), 4);
    let script = host().link(VerifiedModule::from_ir(pruned)).unwrap();
    assert_eq!(script.call::<i64>("main", (), 1000).unwrap(), 42);
}

#[test]
fn bundle_recompiles_before_host_linking() {
    use tyle::{Bundle, Project};
    let mut project = Project::default();
    let bytes = Bundle::file(
        &mut project,
        include_bytes!("../../../examples/inspect.tyl"),
    )
    .unwrap()
    .encode()
    .unwrap();
    let module = Bundle::decode(&bytes)
        .unwrap()
        .compile(&mut Project::default(), false)
        .unwrap();
    assert!(Host::new().link(module).is_err());
    let module = Bundle::decode(&bytes)
        .unwrap()
        .compile(&mut Project::default(), false)
        .unwrap();
    let pruned = prune(module.into_verified_ir(), &["main"]).unwrap();
    let script = Host::new()
        .exports(include!("fixtures/inspect.rs"))
        .link(VerifiedModule::from_ir(pruned))
        .unwrap();
    assert_eq!(script.call::<i64>("main", (), 1000).unwrap(), 42);
}

#[cfg(feature = "incremental")]
#[test]
fn cached_host_compilation_does_not_cache_grants() {
    let mut project = tyle::Project::incremental();
    let compiler = tyle::extension::Compiler::default();
    let src = r#"pub fn main()->i64{translate("search.title")}"#;
    let build = |p: &mut tyle::Project| {
        Host::new()
            .exports([translate::binding(2)])
            .compile_with_in(p, &compiler, src)
    };
    let (script, _) = build(&mut project).unwrap();
    assert!(
        Host::new()
            .compile_with_in(&mut project, &compiler, src)
            .is_err()
    );
    assert_eq!(script.call::<i64>("main", (), 1000).unwrap(), 2);
    build(&mut project).unwrap();
    build(&mut project).unwrap();
    assert!(project.reused_tokens() > 0);
}
