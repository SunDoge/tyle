use tyle_compiler::compile;
use tyle_vm::{Frame, Slot, Trap, Vm};

fn run(src: &str) -> Result<String, Trap> {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e} in {src}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let v = vm.call("main", &[], 100000).map_err(|e| e.trap)?;
    vm.runtime.heap.as_str(v).map(str::to_owned)
}

#[test]
fn typed_errors_keep_the_source() {
    let src = include_str!("../../../examples/errors.tyl");
    for (input, expected) in [
        (".Ok(.Some(70000))", "invalid port 70000"),
        (".Ok(.Some(443))", "port 443"),
        (".Ok(.None)", "missing port"),
        (r#".Err("offline")"#, "read failed: offline"),
    ] {
        assert_eq!(
            run(&src.replace(".Ok(.Some(70000))", input)).unwrap(),
            expected
        );
    }
}

#[test]
fn local_failure_and_lazy_context() {
    let src = r#"
    enum Issue { Bad(str), Missing }
    fn stop()->Result<i64,Issue> { return .Err(.Missing); }
    fn main()->str {
        let some:Option<i64> = .Some(42);
        let x:Result<i64,str> = try {
            ensure(true, "${1/0}")?;
            let n = some.with_context(|| "${1/0}")?;
            let y:Result<i64,Issue> = try {
                ensure(n != 42, .Bad("inner"))?;
                1/0
            };
            y.with_context(|source| match source { .Bad(msg)=>msg, .Missing=>"missing" })?
        };
        let s = stop().is_err();
        "${s} ${x.err().unwrap_or("wrong")}"
    }"#;
    assert_eq!(run(src).unwrap(), "true inner");
}

#[test]
fn no_trap_catching_and_no_new_keywords() {
    assert_eq!(
        run(r#"fn main()->str { let r=try {ensure(false,1/0)?;42}; "unused" }"#),
        Err(Trap::DivisionByZero)
    );
    assert_eq!(
        run(r#"fn fail()->str{"ok"} fn ensure()->bool{true}
        fn main()->str{if ensure(){fail()}else{"no"}}"#)
        .unwrap(),
        "ok"
    );
}

#[test]
fn rejection_is_static_even_when_skipped() {
    for body in [
        "ensure(1, 2)?;",
        "ensure(true, false)?;",
        "ensure(true, 1);",
        "ensure(true)?;",
        "ensure(true, 1, 2)?;",
        "ensure!(true, 1);",
        "fail!(1);",
        "fail(1);",
    ] {
        assert!(
            compile(format!("fn f()->Result<i64,i64>{{ {body} .Ok(1) }}").as_bytes()).is_err(),
            "{body}"
        );
    }
    for src in [
        "fn f(){ensure(false,1)?;}",
        "fn f()->Option<i64>{ensure(true,1)?;.None}",
        "fn f(){let x=try{ensure(true,1)?;ensure(false,false)?;42};}",
        "enum E{Bad(bool)} fn f(r:Result<i64,str>){let _=r.context(E::Bad);}",
        "enum E{Bad} fn f(r:Result<i64,str>){let _=r.context(E::Bad);}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn context_callbacks_only_run_on_failure() {
    let src = r#"
        fn main()->str {
            let missing:Option<i64> = .None;
            let good:Result<i64,str> = .Ok(42);
            let x=good.with_context(|_| 1/0).unwrap_or(0);
            let y=missing.with_context(|| "missing");
            "${x} ${y.err().unwrap_or("wrong")}"
        }"#;
    assert_eq!(run(src).unwrap(), "42 missing");
}

#[test]
fn ensure_is_a_value_until_explicitly_propagated() {
    let src = r#"
        enum Issue { Missing }
        fn check(n:i64)->Result<void,Issue> { ensure(n>0,.Missing) }
        fn main()->str{
            let a=ensure(false,"bad");
            let b:Result<void,Issue> = ensure(true,.Missing);
            let c=try {ensure(false,"stop")?;1/0};
            "${a.is_err()} ${b.is_ok()} ${check(0).is_err()} ${c.err().unwrap_or("wrong")}"
        }"#;
    assert_eq!(run(src).unwrap(), "true true true stop");
}

#[test]
fn aliases_and_unique_error_conversions() {
    let src = r#"
        enum Io { Offline }
        enum BuildError { Read(Io), Config(str), Other }
        type BuildResult = Result<void, BuildError>;
        fn read() -> Result<i64,Io> { .Err(.Offline) }
        fn configure() -> BuildResult {
            let _ = read()?;
            .Ok(void {})
        }
        fn main()->str {
            let r:Result<i64,BuildError> = try {
                let good:Result<i64,Io> = .Ok(1);
                let bad:Result<i64,str> = .Err("missing");
                good? + bad.context("config")?
            };
            let a = match configure() { .Err(.Read(.Offline))=>"offline", _=>"bad" };
            match r { .Err(.Config(s))=>a+" "+s, _=>"bad" }
        }"#;
    assert_eq!(run(src).unwrap(), "offline config: missing");
    for src in [
        "enum E{A(str),B(str)} fn f(x:Result<i64,str>)->Result<i64,E>{.Ok(x?)}",
        "enum E{A(bool)} fn f(x:Result<i64,str>)->Result<i64,E>{.Ok(x?)}",
        "fn f(x:Result<i64,str>)->Result<i64,Option<str>>{.Ok(x?)}",
        "fn f(x:Result<i64,bool>){let _=x.context(\"bad\");}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn string_context_and_config_pipeline() {
    let src = r#"
        fn main()->str {
            let good:Result<str,str> = .Ok("ok");
            let label = "read";
            let bad:Result<str,str> = .Err("offline");
            let parts = "α/a.tyl,α/b.tyl,skip".split(",")
                .filter(|x| x.ends_with(".tyl"))
                .map(|x| x.strip_prefix("α/").unwrap_or("").strip_suffix(".tyl").unwrap_or(""))
                .collect();
            let path = path::join("/opt/", "", "/sdk/", parts.join("-").replace("-", "_"));
            let msg = bad.context(label).err().unwrap_or("");
            "${good.context(label).ok().unwrap_or("")} ${msg} ${path}"
        }"#;
    assert_eq!(run(src).unwrap(), "ok read: offline /opt/sdk/a_b");
    assert_eq!(
        run(r#"fn main()->str{
        if "é".strip_suffix("é").unwrap_or("bad")=="" && "é".strip_prefix("e").is_none()
            && "é".strip_suffix("").unwrap_or("")=="é" {
            path::join("", "/", "a", "b")
        } else {"bad"}
    }"#)
        .unwrap(),
        "/a/b"
    );
    for src in [
        "path::join(1,2)",
        "path::join(\"a\")",
        "\"a\".strip_suffix(1)",
    ] {
        assert!(compile(format!("fn f(){{let _={src};}}").as_bytes()).is_err());
    }
}
