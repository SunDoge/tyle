use tyle_compiler::{compile_ir, inspect::*};

#[test]
fn roots_recursion_and_dynamic_arguments() {
    let module = compile_ir(
        br#"
        import fn image(path:str)->i64;
        import fn secret()->i64;
        fn recurse(x:i64)->i64{if x<1{return secret();} recurse(x-1)+1}
        pub fn extra()->i64{recurse(3)}
        pub fn render(flag:bool,path:str)->i64{
            let mut icon="default.svg";
            if flag{icon=path;}
            image(icon)+image("ok.svg")
        }
    "#,
    )
    .unwrap();
    let rules: Rules = serde_json::from_str(r#"{"image":{"resource":0}}"#).unwrap();
    let all = analyze(&module, &[]).unwrap();
    assert_eq!(all.entries, ["extra", "render"].into());
    assert_eq!(all.host_functions.reachable, ["image", "secret"].into());
    let r = analyze(&module, &["render", "render"]).unwrap();
    assert_eq!(r.host_functions.reachable, ["image"].into());
    assert_eq!(r.metadata(&rules).dynamic_resources, ["image"].into());
    assert_eq!(r.metadata(&rules).resources, ["ok.svg"].into());
    assert_eq!(r.bindings(&rules).unwrap_err().code, "E411");
    let rules = serde_json::from_str(r#"{"image":{"rust":"foo()","cost":1}}"#).unwrap();
    assert!(r.bindings(&rules).is_err());
    let trimmed = prune(module, &["render"]).unwrap();
    assert!(!trimmed.registry().is_public("extra"));
    assert!(trimmed.function("extra").is_none());
    assert_eq!(trimmed.function_count(), 2);
}

#[test]
fn dispatch_and_reindexing() {
    let module = compile_ir(
        br#"
        import fn unused();
        import fn read(n:i64)->i64;
        fn apply(f:fn(i64)->i64)->i64{f(3)}
        fn helper(x:i64)->i64{read(x)}
        fn main()->i64{apply(helper)}
    "#,
    )
    .unwrap();
    let m = prune(module, &[]).unwrap();
    let r = analyze(&m, &[]).unwrap();
    assert!(!r.dispatchers.is_empty());
    assert_eq!(r.host_functions.dynamic, ["read"].into());
    assert_eq!(r.host_functions.reachable, ["read"].into());
    assert!(!r.functions.contains("unused"));
    assert!(m.retain_functions(|f| f != "read").is_err());
}

#[test]
fn select_spawn_and_defer() {
    let module = compile_ir(
        br#"
        import fn ignored();
        #[suspend] import fn fetch(n:i64)->i64;
        import fn release(n:i64);
        fn worker(){defer release(5);}
        fn main()->i64{
            spawn worker();
            select {x=fetch(2)=>x,else=>0}
        }
    "#,
    )
    .unwrap();
    let m = prune(module, &[]).unwrap();
    let r = analyze(&m, &[]).unwrap();
    assert_eq!(r.host_functions.reachable, ["fetch", "release"].into());
    for kind in ["spawn", "select", "defer"] {
        assert!(r.calls.iter().any(|c| c.kind == kind));
    }
    assert!(!r.functions.contains("ignored"));
}

#[test]
fn no_implicit_private_entries() {
    let module = compile_ir(b"fn hidden(){}").unwrap();
    assert!(analyze(&module, &[]).unwrap().entries.is_empty());
    assert_eq!(prune(module, &[]).unwrap_err().code, "E410");
}
