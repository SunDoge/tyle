use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn staged_schema_and_dynamic_numbers() {
    let m = compile(include_bytes!("../../../examples/pure.tyl")).unwrap();
    assert!(
        m.function("main")
            .unwrap()
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Const(_, Value::I64(36))))
    );
    let types = m.registry();
    assert_eq!(
        types
            .field(types.lookup("Sample").unwrap(), 0, 0)
            .unwrap()
            .1,
        Type::I64
    );
    assert_eq!(
        types
            .field(types.lookup("Reading").unwrap(), 0, 0)
            .unwrap()
            .1,
        Type::F64
    );
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 100), Ok(Value::I64(38)));
    assert_eq!(vm.call("square", &[Value::I64(7)], 100), Ok(Value::I64(49)));
    assert_eq!(
        vm.call("scalar", &[Value::Bool(true)], 100),
        Ok(Value::Type(Type::F64))
    );
}
#[test]
fn reject_effects_and_invalid_stages() {
    for src in [
        "fn f()->i64{return 1;} #[pure] fn p()->i64{return f();}",
        "import fn h()->bool; #[pure] fn p()->bool{if false{return h();}return true;}",
        "#[pure] fn a()->bool{return b();} #[pure] fn b()->bool{return build::action(\"a\",\"b\");}",
        "fn f()->type{return i64;} type Bad=f();",
        "#[pure] fn f()->type{return f();} type Bad=f();",
        "#[pure] fn f(t:type)->type{return with_field(t,\"x\",bool);} type Bad=f(i64);",
        "#[pure] fn f(t:type)->type{return with_field(t,\"x\",bool);} fn g()->type{return f(i64);}",
        "#[pure] fn f(t:type)->type{return t;} type Bad=f(true);",
        "#[pure] fn f(t:i64)->i64{return t;} type Bad=f(1);",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
#[test]
fn traps_stay_on_the_taken_path() {
    let m=compile(b"#[pure] fn inv(n:i64)->i64{return 1/n;}fn f(flag:bool)->i64{if flag{return inv(0);}return inv(1);}").unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("f", &[Value::Bool(false)], 100), Ok(Value::I64(1)));
    assert_eq!(
        vm.call("f", &[Value::Bool(true)], 100).unwrap_err().trap,
        Trap::DivisionByZero
    );
}

#[test]
fn purity_is_checked_even_after_a_return() {
    for src in [
        "import fn read()->i64; #[pure] fn bad()->i64{return 0;return read();}",
        "#[pure] fn bad()->atom{return \"x\".intern();}",
        "fn impure()->bool{return true;} #[pure] fn bad()->bool{return impure();}",
    ] {
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E225");
    }
}
#[test]
fn forward_calls_and_local_mutable_type_values() {
    let src = br#"
    type T = adjust(bool);
    #[pure] fn adjust(original:type)->type {
        let mut result:type=original;
        if original==bool {result=i64;}
        return result;
    }
    #[pure] fn twice(x:T)->T{return x+x;}
    fn main()->T{return twice(twice(10));}
 "#;
    let m = compile(src).unwrap();
    assert!(
        !m.function("main")
            .unwrap()
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Call(..)))
    );
    assert_eq!(evaluate_closed(&m, "main", &[], 10), Ok(Value::I64(40)));
}
