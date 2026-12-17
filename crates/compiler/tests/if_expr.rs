use tyle_compiler::compile;
use tyle_vm::*;
fn run(src: &str) -> Value {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e} in {src}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    Vm::new(&m, &mut slots, &mut frames)
        .call("main", &[], 1000)
        .unwrap()
}
#[test]
fn only_selected_branch_executes() {
    assert_eq!(
        run(
            "fn main()->i64{let mut n=1;let x=if false{1/0}else if true{n=n+1;let y=40;y+n}else{1/0};x+n}"
        ),
        Value::I64(44)
    );
    assert_eq!(run("fn main()->u8{if false{1}else{2}}"), Value::U8(2));
    assert_eq!(
        run("fn main()->i64{let mut n=4; n + if true{n=0; 3}else{1}}"),
        Value::I64(7)
    );
    assert_eq!(
        run("fn main()->i64{let x=if false{return 3;}else{4};x*2}"),
        Value::I64(8)
    );
    assert_eq!(
        run("fn main()->type{if false {i64} else {bool}}"),
        Value::Type(Type::Bool)
    );
}
#[test]
fn rejection_and_shadowing() {
    for src in [
        "fn main()->i64{let x=if true{1};x}",
        "fn main()->i64{let x=if true{1}else{false};x}",
        "fn main()->i64{if true{1}else{} }",
        "fn main()->i64{if 1{2}else{3}}",
        "fn main()->i64{let x=if true{let y=3;y}else{y};x}",
        "fn main()->i64{if true{2}else{3} 4}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
