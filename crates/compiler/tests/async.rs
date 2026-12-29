use tyle_compiler::compile;
use tyle_vm::*;

const SOURCE: &str = include_str!("../../../examples/async.tyl");

#[test]
fn suspension() {
    let m = compile(SOURCE.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 100];
    let mut frames = [Frame::default(); 3];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut task = vm.task("main", &[], 100);
    assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(10))))));
    assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
    assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(21))))));
    assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
    assert_eq!(task.next(), None);
    drop(task);
    assert_eq!(vm.call("main", &[], 100), Ok(Value::I64(42)));
}

#[test]
fn reject() {
    for src in [
        "async fn f()->i64{return 1;}",
        "fn f()->i64{return 1;} fn g()->i64{return f().await;}",
        "#[pure] fn f()->i64{yield;return 1;}",
        "#[no_suspend] fn f()->i64{yield 1;return 1;}",
        "#[suspend] fn f()->i64{return 1;}",
        "fn a()->i64{yield;return 1;} fn b()->i64{return a();} #[no_suspend] fn c()->i64{return b();}",
        "#[suspend] import fn read()->i64; #[no_suspend] fn c()->i64{return read();}",
        "#[trailing] fn ui(#[noescape] cb:fn()->i64)->i64{return cb();} fn wait()->i64{yield;return 0;} fn f()->i64{return ui(){wait()};}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn cancel_or_trap_rolls_back_actions() {
    let m = compile(
        br#"fn run(fail:bool)->i64{
        let _=build::action("build","src");
        yield "waiting";
        if fail{return 1/0;}
        return 7;
    }"#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 100];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime.allow_actions();
    for cancel in [true, false] {
        let mut task = vm.task("run", &[Value::Bool(true)], 1000);
        let Step::Yielded(Some(text)) = task.next().unwrap().unwrap() else {
            panic!()
        };
        assert_eq!(task.runtime().heap.as_str(text), Ok("waiting"));
        if !cancel {
            assert_eq!(task.next().unwrap().unwrap_err().trap, Trap::DivisionByZero);
            assert_eq!(task.next(), None);
        }
        drop(task);
        assert!(vm.runtime.actions().is_empty());
    }
    assert_eq!(
        vm.call("run", &[Value::Bool(false)], 1000),
        Ok(Value::I64(7))
    );
    assert_eq!(vm.runtime.actions().len(), 1);
}

#[test]
fn fuel_and_stack_survive_suspension() {
    let m = compile(
        b"fn rec(n:i64)->i64{
        yield n;
        if n<1{return n;}
        return 1+rec(n-1);
    }",
    )
    .unwrap();
    let mut slots = [Slot::default(); 100];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for fuel in 0..64 {
        let args = [Value::I64(3)];
        let expected = vm.call("rec", &args, fuel);
        let mut task = vm.task("rec", &args, fuel);
        let mut seen = 0;
        let result = loop {
            match task.next().unwrap() {
                Ok(Step::Yielded(n)) => {
                    assert_eq!(n, Some(Value::I64(3 - seen)));
                    seen += 1;
                }
                Ok(Step::Returned(v)) => break Ok(v),
                Ok(other) => panic!("{other:?}"),
                Err(e) => break Err(e),
            }
        };
        assert_eq!(result, expected);
        if fuel == 63 {
            assert_eq!(result, Ok(Value::I64(3)));
            assert_eq!(seen, 4);
        }
    }
    assert_eq!(
        vm.task("rec", &[Value::I64(5)], 1000)
            .last()
            .unwrap()
            .unwrap_err()
            .trap,
        Trap::StackLimit
    );
    assert_eq!(vm.call("rec", &[Value::I64(1)], 100), Ok(Value::I64(1)));
}

#[test]
fn generic_call_and_propagation() {
    let m = compile(
        br#"fn ready<T>(x:T)->T { yield; return x; }
        fn compute()->Result<i64,str>{
            let n=ready(Result::<i64,str>::Ok(9))?;
            return Result::<i64,str>::Ok(n+1);
        }
        fn main()->i64{return match compute(){.Ok(n)=>n,.Err(_)=>0};}"#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 100];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut task = vm.task("main", &[], 100);
    assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
    assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(10)))));
}

#[test]
fn forged_yield() {
    for r in [0, 999] {
        let f = Function {
            name: "f".into(),
            params: 0,
            result: Type::I64,
            regs: Box::new([Type::I64]),
            code: [
                Op::Yield(Some(r)),
                Op::Const(0, Value::I64(0)),
                Op::Return(0),
            ]
            .map(|op| Instruction {
                op,
                span: Span::default(),
            })
            .into(),
        };
        assert!(verify(vec![f].into()).is_err());
    }
}
