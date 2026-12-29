mod support;
use tyle_compiler::compile;
use tyle_vm::Value;

fn check(src: &str, expected: i64) {
    assert_eq!(
        support::run_main::<32>(src, 100000),
        Ok(Value::I64(expected))
    );
}

#[test]
fn explicit_and_contextual() {
    check(
        r#"struct Row{n:i64}
        fn score(m:Map<str,Row>)->i64{m["Jane"].n}
        fn empty()->Map<bool,i64>{.{}}
        fn main()->i64{
            let a=Map::<str,i64>{"Ada":40,};
            let b:Map<u8,i64>=.{255:1,};
            let c=Map::<bool,i64>{true:1,false:3};
            score(.{"Jane":.{n:a["Ada"]}})+b[255]+c[true]+empty().len()
        }"#,
        42,
    );
    check(
        r#"fn main()->i64{let k="x";let m:Map<str,i64>=.{k:42};m["x"]}"#,
        42,
    );
    check(
        r#"fn main()->i64{let m:Map<i64,Map<i64,i64>>=.{1:.{2:42}};m[1][2]}"#,
        42,
    );
}

#[test]
fn computed_keys_preserve_order_and_replace_in_place() {
    check(
        r#"fn main()->i64{
        let k=3;
        let m:Map<i64,i64>=.{k:1,2+2:2,k+0:3,};
        m.keys()[0]*10+m[3]+m[4]
    }"#,
        35,
    );
    check(
        r#"fn next(p:&mut i64)->i64{p.set(p.get()+1);p.get()}
        fn main()->i64{let mut n=0;let p=&mut n;
        let m=Map::<i64,i64>{next(p):next(p),next(p):next(p)};
        m[1]*10+m[3]}"#,
        24,
    );
}

#[test]
fn reject_invalid_maps() {
    for entries in [
        r#"Map::<str,i64>{"x":1,"x":2}"#,
        "Map::<i64,i64>{0:1,-0:2}",
        "Map::<bool,i64>{true:1,true:2}",
    ] {
        let src = format!("fn main(){{let m={entries};}}");
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E271", "{src}");
    }
    for src in [
        r#"fn f(){let m=Map::<str,i64>{2:3};}"#,
        r#"fn f(){let m:Map<str,i64>=.{"x":true};}"#,
        "fn f(){let m=.{1:2};}",
        "fn f(){let m=Map::<i64,i64>(1,2);}",
        "fn f(x:i64){let m:Map<i64,i64>=.{x};}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn defaults_and_constants() {
    check(
        r#"const A=Map::<str,i64>{"n":40};
        fn get(m:Map<str,i64>=.{"x":2})->i64{m["x"]}
        fn main()->i64{A["n"]+get()}"#,
        42,
    );
}

#[test]
fn native_map_signature_requires_complete_typed_pairs() {
    use tyle_vm::{Native, Type};
    let module = compile(b"fn main()->Map<str,i64>{.{} }").unwrap();
    let types = module.registry();
    let ty = module.signature(0).unwrap().2;
    let map = Native::Map(ty);
    assert_eq!(map.signature(types, &[Type::Str, Type::I64]), Some(ty));
    assert_eq!(map.signature(types, &[Type::Str]), None);
    assert_eq!(
        map.signature(types, &[Type::Str, Type::I64, Type::Str, Type::Bool]),
        None
    );
}

#[test]
fn large_literal_and_dynamic_text_collision() {
    let entries = (0..100).map(|n| format!("{n}:{n},")).collect::<String>();
    check(
        &format!("fn main()->i64{{let m=Map::<i64,i64>{{{entries}}};m.len()+m[99]}}"),
        199,
    );
    check(
        r#"fn main()->i64{
        let k="a"+"b";
        let m:Map<str,i64>=.{"ab":0,k:41};
        m.len()+m["ab"]
    }"#,
        42,
    );
}

#[test]
fn map_keys_preserve_list_and_index_semantics() {
    check("fn main()->i64{let m:Map<i64,i64>=.{[3][0]:42};m[3]}", 42);
    for src in [
        "fn f(key:str){let m:Map<str,i64>=.{[key]:1};}",
        "fn f(){let m=Map::<i64,i64>{[1]:2};}",
    ] {
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E202", "{src}");
    }
}
