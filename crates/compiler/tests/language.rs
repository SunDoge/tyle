use tyle_compiler::{MAX_BYTES, compile};
use tyle_vm::*;

fn run(src: &str) -> Result<Value, Trap> {
    let module = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(32).unwrap()];
    Vm::new(&module, &mut slots, &mut [Frame::default(); 32])
        .call("main", &[], 5000)
        .map_err(|e| e.trap)
}
#[test]
fn recursion_scope_and_precedence() {
    assert_eq!(
        run("
 fn main()->bool {
 let mut n:i64=4;
 let copy=n;
 if true {let n=n+1; if n==5 {let copy=false;} } else {n=1;}
 n=n+1;
 return fact(n)==120 == (copy + 3*2 - 10/3 < 8);
 }
 fn fact(n:i64)->i64 {if n<2{return 1;}else{return n*fact(n-1);}}
 "),
        Ok(Value::Bool(true))
    );
    assert_eq!(
        run("fn main()->i64{return -11 / 2 - 1 - 2;}"),
        Ok(Value::I64(-8))
    );
    assert_eq!(
        run("fn main()->bool{let mut t:type=bool; t=type_of(type); return t!=i64 == (t==type);}"),
        Ok(Value::Bool(true))
    );
    assert_eq!(
        run("fn main()->i64{let mut x=0;while x<4{if x<2{x=x+1;}else{x=x+2;}}return x;}"),
        Ok(Value::I64(4))
    );
}

#[test]
fn static_errors() {
    for (src, code) in [
        ("fn f(a:i64)->i64{return f(true);}", "E202"),
        ("fn f()->i64{return f(1);}", "E203"),
        ("fn f()->i64{if true{return 2;}}", "E204"),
        ("fn f()->i64{while true{return 1;}}", "E204"),
        ("fn f()->i64{let x=1;x=2;return x;}", "E206"),
        ("fn f(x:i64)->i64{x=2;return x;}", "E206"),
        ("fn f()->i64{return true+1;}", "E202"),
        ("fn f()->bool{return i64==1;}", "E202"),
        ("fn f()->i64{let t=type_of(1);let x:t=1;return x;}", "E103"),
        ("fn f()->bool{while 1{}return false;}", "E202"),
        ("fn f()->bool{if 1{}return false;}", "E202"),
        ("fn f()->i64{let mut x=1;x=true;return x;}", "E202"),
        ("fn f()->i64{let x:i64;return 0;}", "E100"),
        ("fn f()->i64{if true{let x=0;}return x;}", "E201"),
        ("fn f()->i64{let i64=0;return 1;}", "E102"),
        ("fn f(x:i64)->i64{let x=0;return x;}", "E200"),
        ("fn f()->i64{return 1;return false;}", "E202"),
        ("fn f()->i64{return 9223372036854775808;}", "E104"),
        ("fn f()->i64{return -9223372036854775809;}", "E104"),
    ] {
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, code, "{src}")
    }
}

#[test]
fn checked_math_and_order() {
    for expr in [
        "-9223372036854775808/-1",
        "--9223372036854775808",
        "9223372036854775807+1",
        "-9223372036854775808-1",
        "9223372036854775807*2",
    ] {
        assert_eq!(
            run(&format!("fn main()->i64{{return {expr};}}")),
            Err(Trap::Overflow)
        );
    }
    for expr in [
        "type_of(1/0)",
        "type_of(bad())",
        "type_of(1/0+--9223372036854775808)",
        "pair(1/0,--9223372036854775808)",
    ] {
        assert_eq!(
            run(&format!(
                "fn main()->type{{return {expr};}} fn bad()->i64{{return 1/0;}} fn pair(x:i64,y:i64)->type{{return bool;}}"
            )),
            Err(Trap::DivisionByZero)
        )
    }
    assert_eq!(
        run("fn main()->i64{while true {}return 0;}"),
        Err(Trap::OutOfFuel)
    );
}

#[test]
fn budgets_and_reuse() {
    let m = compile(
        b"
 fn recurse(x:i64)->i64{return 1+recurse(x);}
 fn id(x:i64)->i64{return x;}
 fn once(x:i64)->type{return type_of(id(x));}
 ",
    )
    .unwrap();
    assert_eq!(m.slots_for_depth(usize::MAX), None);
    let mut slots = vec![Slot::default(); m.slots_for_depth(2).unwrap()];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let arg = [Value::I64(9)];
    for (name, values, fuel, trap) in [
        ("recurse", &arg, 100, Trap::StackLimit),
        ("once", &arg, 3, Trap::OutOfFuel),
        ("id", &[Value::Bool(true)], 1, Trap::SignatureMismatch),
        ("bad", &arg, 1, Trap::UnknownFunction),
        ("id", &arg, 0, Trap::OutOfFuel),
    ] {
        assert_eq!(vm.call(name, values, fuel).unwrap_err().trap, trap);
        assert_eq!(vm.call("id", &arg, 1), Ok(arg[0]));
    }
    // Call, callee return, TypeOf and return. No second evaluation.
    assert_eq!(vm.call("once", &arg, 4), Ok(Value::Type(Type::I64)));
    let mut vm = Vm::new(&m, &mut slots[..3], &mut frames);
    assert_eq!(vm.call("once", &arg, 4).unwrap_err().trap, Trap::SlotLimit);
    assert_eq!(vm.call("id", &arg, 1), Ok(arg[0]));
}

#[test]
fn input_limits() {
    assert_eq!(compile(b"//\xff").unwrap_err().code, "E001");
    for src in [
        " ".repeat(MAX_BYTES + 1),
        format!(
            "fn f()->i64{{return {}1{};}}",
            "(".repeat(10000),
            ")".repeat(10000)
        ),
        format!("fn f()->i64{{return {}1;}}", "1+".repeat(30000)),
        format!(
            "fn f()->i64{{{}return 1;{} }}",
            "if true{".repeat(8000),
            "}".repeat(8000)
        ),
        format!("fn f()->i64{{return {}1;}}", "-".repeat(5000)),
        format!("fn f()->i64{{{}return 1;}}", "let a=0;".repeat(40000)),
        format!("fn f()->i64{{return {}1;}}", "f(".repeat(10000)),
    ] {
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E002")
    }
}

#[test]
fn combined_depth_and_node_budget() {
    let src = format!(
        "fn f()->i64{{{}return {}1{};{}return 0;}}",
        "if true{".repeat(47),
        "(".repeat(47),
        ")".repeat(47),
        "}".repeat(47)
    );
    compile(src.as_bytes()).unwrap();
    let src = format!("fn f(x:bool)->bool{{{}return x;}}", "if x{}".repeat(23000));
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E002");
}

#[test]
fn sum_fuel_boundary() {
    let m = compile(include_bytes!("../../../examples/sum.tyl")).unwrap();
    assert_eq!(m.function("main").unwrap().regs.len(), 9);
    assert_eq!(m.frame_size(0), Some(4));
    let mut slots = [Slot::default(); 4];
    let mut frames = [Frame::default(); 1];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 97).unwrap_err().trap, Trap::OutOfFuel);
    assert_eq!(vm.call("main", &[], 98), Ok(Value::I64(45)));
}

#[test]
fn lexical_blocks_and_shared_module() {
    let m = compile(
        b"
        fn choose(x:i64)->i64 {
            let mut out=x;
            { let x=x+1; { let x=x*2; out=x; } }
            { let x=out; return x; }
        }
    ",
    )
    .unwrap();
    std::thread::scope(|scope| {
        for x in 0..8 {
            let module = &m;
            scope.spawn(move || {
                let mut slots = vec![Slot::default(); module.slots_for_depth(1).unwrap()];
                let mut frames = [Frame::default()];
                let mut vm = Vm::new(module, &mut slots, &mut frames);
                assert_eq!(
                    vm.call("choose", &[Value::I64(x)], 32),
                    Ok(Value::I64(2 * (x + 1)))
                );
            });
        }
    });
    assert_eq!(
        compile(b"fn f()->i64{{let x=1;}return x;}")
            .unwrap_err()
            .code,
        "E201"
    );
}

#[test]
fn mutual_recursion_and_extreme_literals() {
    assert_eq!(
        run("fn even(n:i64)->bool{if n==0{return true;}return odd(n-1);}
                    fn odd(n:i64)->bool{if n==0{return false;}return even(n-1);}
                    fn main()->bool{return odd(15);}"),
        Ok(Value::Bool(true))
    );
    assert_eq!(
        run("fn main()->i64{return -9223372036854775808;}"),
        Ok(Value::I64(i64::MIN))
    );
    assert_eq!(
        run("fn main()->i64{return 9223372036854775807;}"),
        Ok(Value::I64(i64::MAX))
    );
    for src in [
        "fn f()->bool{return type_of(1)==1;}",
        "fn f()->i64{return i64;}",
        "fn f()->i64{return bool+type;}",
        "fn f()->bool{return bool<type;}",
        "fn f()->type{let type_of=i64;return type_of;}",
        "fn f(a:i64,a:i64)->i64{return a;}",
        "fn f()->i64{return 1;}fn f()->i64{return 2;}",
        "fn f()->type{return type_of();}",
        "fn f()->type{return type_of(1,2);}",
        "fn f(x:bool)->bool{let v:i64=x;return true;}",
        "fn f(x)->bool{return true;}",
        "fn f(){return true;}",
        "fn f()->bool{let mut x=true;x=false return x;}",
        "fn f()->i64{let x=1 return x;}",
        "fn f()->i64{return 1}",
        "fn 名()->i64{return 1;}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn mut_is_a_local_binding_modifier() {
    assert_eq!(
        run("fn main()->i64{let mut var:i64=1;let mut n=2;var=n; n=40;return var+n;}"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run("fn main()->i64{let f=[] || {let mut n=1;n=n+1;n};return f();}"),
        Ok(Value::I64(2))
    );
    for src in [
        "fn f()->i64{let mut _=1;return 0;}",
        "fn f()->i64{let mut mut x=1;return x;}",
        "fn f()->i64{let mut x:i64;return 1;}",
        "fn f(mut x:i64)->i64{return x;}",
        "fn f()->i64{for mut x in 0..1{}return 1;}",
        "fn f()->i64{let mut=1;return 1;}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
    assert!(compile(b"fn f()->i64{var x=1;return x;}").is_err());
}

#[test]
fn named_function_tail_checks_declared_result() {
    assert_eq!(
        run("
        fn fact(x:i64)->i64 { if x<2 { return 1; } x * fact(x-1) }
        fn main()->i64 { let n = 3; fact(n) * 7 }
    "),
        Ok(Value::I64(42))
    );
    assert_eq!(run("fn main()->u8 { 42 }"), Ok(Value::U8(42)));
    assert_eq!(run("fn main()->i64 { 1 / 0 }"), Err(Trap::DivisionByZero));
    for src in [
        "fn bad() { 42 }",
        "fn bad()->void { true }",
        "fn bad()->i64 { 42; }",
        "fn bad()->i64 { true }",
        "fn bad()->i64 { 42 return 3; }",
        "fn bad()->i64 { if true { 42 } }",
        "fn bad()->i64 { return 42 }",
        "fn bad()->i64 { let x=42; }",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn omitted_result_is_exactly_void() {
    assert_eq!(
        run("
        fn idle() {}
        fn visit<T>(x:T, f:fn(T)) { f(x) }
        #[trailing] fn once(#[noescape] f:fn()) { f(); }
        fn main()->i64 {
            let mut x=0;
            once() { x=42; };
            visit(x, [] |v:i64| { let _=v; idle(); });
            x
        }
    "),
        Ok(Value::I64(42))
    );
    compile(
        b"
        interface View { fn draw(self); }
        #[implements(View)] struct Boxed {}
        impl Boxed { fn draw(self) -> void { return; } }
        import fn notify();
        fn forward(v:View) { v.draw(); notify() }
        fn pass(f:fn(fn(i64))) -> fn(fn(i64)->void)->void { f }
    ",
    )
    .unwrap();
}
