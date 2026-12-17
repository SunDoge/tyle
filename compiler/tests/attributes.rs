use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn attributes_and_identifiers_have_separate_names() {
    let src = br#"
    #[pure] fn pure(value:i64)->i64{return value+1;}
    #[trailing] fn trailing(#[noescape] body:fn(i64)->i64)->i64{return body(41);}
    fn main()->i64{return trailing() |x| {pure(x)};}
    "#;
    let m = compile(src).unwrap();
    assert_eq!(evaluate_closed(&m, "main", &[], 100), Ok(Value::I64(42)));
    let src = br#"module math {
        #[pure] fn id<T>(x:T)->T{return x;}
    }
    fn main()->i64{return math::id(42);}"#;
    let m = compile(src).unwrap();
    assert_eq!(evaluate_closed(&m, "main", &[], 100), Ok(Value::I64(42)));
}
#[test]
fn reject_invalid_attributes_and_legacy_keywords() {
    for (src, code) in [
        ("#[unknown] fn a()->bool{return true;}", "E105"),
        ("#[pure(1)] fn a()->bool{return true;}", "E106"),
        ("#[pure] #[pure] fn a()->bool{return true;}", "E107"),
        ("#[trailing] #[pure] fn a()->bool{return true;}", "E108"),
        ("#[pure] struct S{x:i64}", "E109"),
        ("#[pure] import fn a()->i64;", "E109"),
        ("fn f(#[pure] n:i64)->i64{return n;}", "E109"),
        ("fn f()->i64{#[trailing] let n=0;return n;}", "E109"),
        ("#[pure]", "E109"),
        ("#[pure", "E106"),
        ("#[pure] #[trailing] fn f()->i64{return 0;}", "E108"),
        ("pure fn f()->i64{return 1;}", "E100"),
        ("trailing fn f(body:fn()->i64)->i64{return body();}", "E100"),
    ] {
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, code, "{src}");
    }
}
