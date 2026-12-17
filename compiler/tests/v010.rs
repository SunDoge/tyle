//! Source-level release contract.
use tyle_compiler::compile;
use tyle_vm::{Frame, Slot, Value, Vm};

fn run(source: &str) -> Value {
    let m = compile(source.as_bytes()).unwrap_or_else(|e| panic!("{e} in {source}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(32).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 32])
        .call("main", &[], 50000)
        .unwrap()
}

#[test]
fn static_constructor_needs_no_dummy_function() {
    let src = r#"struct A{x:i64}
        type B=with_field(A,"y",i64);
        fn main()->i64{ B{x:1,y:42}.y }"#;
    assert_eq!(run(src), Value::I64(42));
    assert_eq!(
        run(&format!(
            "{src} #[pure] fn unused(t:type)->type{{with_field(t,\"b\",bool)}}"
        )),
        Value::I64(42)
    );
    assert!(compile(b"fn f(base:type)->type{with_field(base,\"x\",i64)}").is_err());
}

#[test]
fn ordinary_tuple_aliases_do_not_consume_the_type_evaluation_budget() {
    let mut source = (0..40)
        .map(|n| format!("type Pair{n}=(i64,bool);"))
        .collect::<String>();
    source.push_str("type Read=fn(Pair0)->i64; fn main()->i64{let f:Read=[] |p|p.0;let a:Pair39=(42,true);f(a)}");
    assert_eq!(run(&source), Value::I64(42));
}

#[test]
fn removed_spellings_are_not_builtins() {
    assert_eq!(
        run("fn get(alias:i64)->i64{alias} fn main()->i64{let comptime=42; get(comptime)}"),
        Value::I64(42)
    );
    for old in [
        "alias X=i64;",
        "fn f(x:str)->bytes{utf8(x)}",
        "fn f(x:bytes)->i64{len(x)}",
        "fn f(x:bytes)->i64{get(x,0)}",
        "fn f(x:Array<i64>)->Array<i64>{push(x,1)}",
        "fn f(x:Map<i64,i64>)->Map<i64,i64>{put(x,1,2)}",
        "fn f(x:Map<i64,i64>)->Array<i64>{keys(x)}",
        "fn f(x:DecodeError)->str{x}",
        "fn f(x:Utf8Error)->str{x}",
        "comptime fn choose()->type{i64}",
        "#[pure] fn choose()->type{i64} type Id=comptime choose();",
    ] {
        assert!(compile(old.as_bytes()).is_err());
    }
    let current = "#[pure] fn choose()->type{i64} type Id=choose();type Key=Id; fn main()->Key{42}";
    assert_eq!(run(current), Value::I64(42));
    assert!(
        compile(current.as_bytes())
            .unwrap()
            .function("choose")
            .is_some()
    );
}

#[test]
fn no_runtime_layout_changes_or_implicit_effects() {
    for src in [
        "fn f(t:type){let x:t=1;}",
        "fn f()->i64{let x=42;x=0;x}",
        "fn f(x:i64)->f64{x}",
        "fn f(x:i64)->bool{if x{true}else{false}}",
        "fn f()->bool{null}",
        "fn f()->i64{1;} ",
        "fn f(x:i64)->i64{x} fn g()->i64{f(x=1)}",
        "fn f()->i64{42} fn g()->i64{f(){1}}",
        "#[pure] fn f(){yield;}",
        "fn f()->i64{let x=1;let g:fn()->i64=[] || x;g()}",
        "fn f()->i64{let x=Result<i64,str>::Ok(42);x?}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}")
    }
}

#[test]
fn constants_are_mandatory_and_scoped() {
    assert_eq!(
        run(r#"#[pure] fn square(x:i64)->i64{x*x}
        const SIZE=square(16); const VERSION:str="0.1.0";
        fn main()->bool{const A=SIZE;const B:i64=A+1; if B==257 {const A=VERSION; return A=="0.1.0";} false}"#),
        Value::Bool(true)
    );
    for src in [
        "const BAD=1/0;",
        "const X=true;const X=false;",
        "const X:bool=1;",
        "fn main(x:i64)->i64{const A=x; A}",
        "fn f(){let x=1;const A=x;}",
        "fn f(){const A=0;A=1;}",
        "fn f(){const A=1/0;}",
        "fn f()->i64{1}const X=f();",
        "#[pure] fn spin()->i64{while true{} 0}const X=spin();",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn frozen_data_and_scoped_names() {
    for src in [
        "const KIND:type=i64; type T=KIND; fn main()->T{42}",
        "const N=M+1; const M=41; fn main()->i64{N}",
        "module a{const N:i64=42;} fn main()->i64{a::N}",
        r#"struct A{n:i64} struct B{a:A,s:str} const X=B{a:A{n:42},s:"abc"};fn main()->i64{X.a.n}"#,
        r#"const M=Map<str,i64>().put("a",42);fn main()->i64{M.get("a")}"#,
        "const A=Array<i64>(42,0); fn main()->i64{A.get(0)}",
        "const X=if true {42} else {1/0};fn main()->i64{X}",
    ] {
        assert_eq!(run(src), Value::I64(42), "{src}");
    }
}
#[test]
fn forced_vs_optional() {
    let m =
        compile(b"#[pure] fn square(n:i64)->i64{n*n} const SIZE=square(16); fn main()->i64{SIZE}")
            .unwrap();
    assert!(
        m.function("main")
            .unwrap()
            .code
            .iter()
            .all(|i| !matches!(i.op, tyle_vm::Op::Call(..)))
    );
    assert!(compile(b"#[pure] fn fail()->i64{1/0} fn main()->i64{let x=fail();x}").is_ok());
    for src in [
        "const X=1/0;",
        "const X=-9223372036854775808 / -1;",
        "const A=B;const B=A;",
    ] {
        assert_eq!(compile(src.as_bytes()).err().unwrap().code, "E257");
    }
}

#[test]
fn constant_boundaries() {
    for good in [
        "const ANSWER:i64=42;",
        "import fn host()->i64;const N=1;",
        "const N:u8=42;fn f()->u8{N}",
        "const K=type;fn f()->bool{K==type}",
    ] {
        assert!(compile(good.as_bytes()).is_ok(), "{good}");
    }
    for bad in [
        "const X=if true {yield;42}else{0};",
        "const X=1;fn main()->i64{let X=2;X}",
        "import fn host()->i64;const N=host();",
        "const K=i64;fn f()->K{42}",
        "const X=1;fn f(){const X=2;}",
        "const X=1;fn f(){X=2;}",
        "fn f(){const A=1;{let A=2;const B=A;}}",
    ] {
        assert!(compile(bad.as_bytes()).is_err(), "{bad}");
    }
    let huge = (0..129)
        .map(|i| format!("const X{i}={i};"))
        .collect::<String>();
    assert_eq!(compile(huge.as_bytes()).err().unwrap().code, "E002");
}

#[test]
fn action_and_intern_are_ordinary_names() {
    assert_eq!(
        run("fn action(x:i64)->i64{x} fn intern()->i64{42} fn main()->i64{action(intern())}"),
        Value::I64(42)
    );
    for src in [
        r#"fn f()->atom{intern("x")}"#,
        r#"fn f()->bool{action("x","y")}"#,
    ] {
        assert!(compile(src.as_bytes()).is_err());
    }
}

#[test]
fn namespace_names_are_available_to_values() {
    assert_eq!(
        run(r#"fn read(json:str)->i64{
        match json::decode(i64,json){.Ok(dep)=>dep,.Err(_)=>0}
    } fn main()->i64{read("42")}"#),
        Value::I64(42)
    );
}
