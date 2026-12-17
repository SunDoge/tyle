use tyle_compiler::compile;
use tyle_vm::*;

fn run(body: &str) -> Result<Value, Trap> {
    let source = format!("fn main()->i64{{{body}}}");
    let m = compile(source.as_bytes()).unwrap_or_else(|e| panic!("{e} in {source}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 16])
        .call("main", &[], 10000)
        .map_err(|e| e.trap)
}
#[test]
fn variants_need_one_expected_enum() {
    let source = r#"enum Event{Idle,Data{n:u8}}
        fn load(v:bool)->Result<Option<Event>,str>{
            if !v{return .Err("missing");}
            .Ok(.Some(.Data{n:42}))
        }
        fn value(e:Event)->i64{match e{.Idle=>0,.Data{n}=>i64(n)}}
        fn main()->i64{let e:Event=.Idle; value(.Data{n:42})+value(e)}"#;
    let m = compile(source.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut [Frame::default(); 16]).call("main", &[], 1000),
        Ok(Value::I64(42))
    );
    for src in [
        "fn f(){let x=.Ok(42);}",
        "fn f()->i64{.None}",
        "fn f()->Option<i64>{.Some(true)}",
        "fn f()->Option<i64>{.Bad}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
#[test]
fn logic_short_circuits_and_orders() {
    assert_eq!(
        run("if !false && 2<=2 && 3>2 && 3>=3 || 1/0==0 {return 42;} 0"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run("if false && 1/0==1 || true {return 42;} 0"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run("if true && 1/0==1{return 1;} 0"),
        Err(Trap::DivisionByZero)
    );
    assert_eq!(
        run("let n=0.0/0.0;if n>=0.0 || n<=0.0 || n>0.0{return 0;} 42"),
        Ok(Value::I64(42))
    );
}
#[test]
fn integer_ops() {
    assert_eq!(
        run("let mut x=1;x<<=5;x|=15;x&=43;x^=1;x+=1;x-=1;x*=2;x/=2;x%=50;x>>=0;x"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run("let a:u8=~0; i64(a>>4)+(-7%3)+(1<<2+1)"),
        Ok(Value::I64(22))
    );
    assert_eq!(run("let mut x=255u8;x+=1;i64(x)"), Err(Trap::Overflow));
    assert_eq!(run("42%0"), Err(Trap::DivisionByZero));
    assert_eq!(run("1<<64"), Err(Trap::Bounds));
    assert_eq!(
        run("let t:Option<Option<i64>>=.Some(.Some(42));t.unwrap_or(.None).unwrap_or(0)"),
        Ok(Value::I64(42))
    );
}
#[test]
fn library() {
    assert_eq!(
        run(
            r#"let xs=Array<i64>(1,2);if !"  hi ".trim_start().trim_end().is_empty() && b"".first().is_none() {return xs.last().unwrap_or(0)+i64(math::pow(2.0,3.0))*5;}0"#
        ),
        Ok(Value::I64(42))
    );
}

#[test]
fn errors_have_actionable_context() {
    for (src, code, detail) in [
        ("fn f(){let x=.Ok(1);}", "E258", "enum annotation"),
        ("fn f()->Option<i64>{.Missing}", "E211", "Missing"),
        ("fn f()->Option<i64>{.Some()}", "E211", "Some"),
        ("fn f()->i64{missing}", "E201", "missing"),
        ("fn f(x:i64)->i64{x} fn g()->i64{f()}", "E203", "found 0"),
        ("fn f(){let x=1}", "E100", "expected `;`"),
        ("fn f()->bool{1 && true}", "E202", "expected bool"),
        ("fn f()->f64{1.0 & 2.0}", "E202", "integer operands"),
    ] {
        let e = compile(src.as_bytes()).unwrap_err();
        assert_eq!(e.code, code, "{src}: {e}");
        assert!(e.message.contains(detail), "{src}: {e}");
        assert!(e.span.start < e.span.end && e.span.end <= src.len());
    }
}

#[test]
fn compound_assignment_snapshots_the_left_operand() {
    assert_eq!(
        run("let mut x=2;x+=if true{x=10;40}else{0};x"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run(r#"let mut x="a";x+="b";if x=="ab"{return 42;}0"#),
        Ok(Value::I64(42))
    );
    for src in [
        "fn f(){let a=1;a+=2;}",
        "fn f(){let mut a=1;a+=true;}",
        "fn f()->bool{false&&3}",
        "fn f()->i64{!1}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn pipe_after_call_and_logical_or_are_not_lambdas() {
    let src = r#"fn one()->i64{1} fn yes()->bool{true}
        fn main()->i64{if yes()||false {return one()|2;}0}"#;
    assert!(compile(src.as_bytes()).is_ok());
}
