use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn generic_interface_roundtrip() {
    let m = compile(
        br#"
        interface Number { fn number()->i64; }
        struct A { n:i64 }
        impl A { fn number(self)->i64{self.n} }
        fn exchange<T>(request:T)->T{let response:T=yield request;response}
        fn main()->i64{
            let a:Number=A{n:40};
            let b=exchange(a);
            b.number()+exchange(2)
        }
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut t = vm.task("main", &[], 1000);
    let Step::Yielded(Some(a)) = t.next().unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(t.input_type(), Some(a.ty()));
    assert_eq!(
        t.send(Value::I64(1)).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    assert_eq!(t.resume(1), Some(Ok(Step::Waiting)));
    t.send(a).unwrap();
    assert_eq!(t.next(), Some(Ok(Step::Yielded(Some(Value::I64(2))))));
    t.send(Value::I64(2)).unwrap();
    assert_eq!(t.next(), Some(Ok(Step::Returned(Value::I64(42)))));
}

#[test]
fn replies_are_single_use() {
    let m = compile(br#"fn main()->str{yield 1;let mut n:str=yield; n=n+"!";n}"#).unwrap();
    let mut slots = [Slot::default(); 100];
    let mut frames = [Frame::default(); 3];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(
        vm.call("main", &[], 100).unwrap_err().trap,
        Trap::WouldBlock
    );
    for cancel in [true, false] {
        let mut t = vm.task("main", &[], 100);
        assert!(t.send(Value::Bool(true)).is_err());
        assert_eq!(t.next(), Some(Ok(Step::Yielded(Some(Value::I64(1))))));
        assert_eq!(t.input_type(), None);
        assert!(t.send(Value::Bool(true)).is_err());
        assert_eq!(t.next(), Some(Ok(Step::Yielded(None))));
        if cancel {
            continue;
        }
        let text = t.text("hello").unwrap();
        t.send(text).unwrap();
        assert!(t.send(text).is_err());
        let Step::Returned(v) = t.next().unwrap().unwrap() else {
            panic!()
        };
        assert_eq!(t.runtime().heap.as_str(v).unwrap(), "hello!");
    }
}

#[test]
fn requires_typed_suspending_binding() {
    for src in [
        "fn f(){let n=yield 1;}",
        "#[pure] fn f(){let n:i64=yield;}",
        "#[no_suspend] fn f(){let n:i64=yield;}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn concrete_receiver_can_answer_an_interface_request() {
    let m = compile(
        br#"
        interface Number {fn number()->i64;}
        struct A {n:i64}
        impl A {fn number(self)->i64{self.n}}
        fn main()->i64{let x:Number=yield A{n:42};x.number()}
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut t = vm.task("main", &[], 1000);
    let Step::Yielded(Some(a)) = t.next().unwrap().unwrap() else {
        panic!()
    };
    assert_ne!(t.input_type(), Some(a.ty()));
    t.send(a).unwrap();
    assert_eq!(t.next(), Some(Ok(Step::Returned(Value::I64(42)))));
}

#[test]
fn reply_survives_lane_rotation_and_gc() {
    let m = compile(
        br#"
        fn churn(){for i in 0..1000 {let _="temp ${i}";}}
        fn main()->str{spawn churn();let text:str=yield 1;text}
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::with_runtime(
        &m,
        &mut slots,
        &mut frames,
        Runtime::new(Limits {
            objects: 48,
            ..Limits::default()
        }),
    );
    let foreign = Runtime::new(Limits::default())
        .heap
        .text("foreign")
        .unwrap();
    let mut t = vm.task("main", &[], 10_000_000);
    assert_eq!(t.next(), Some(Ok(Step::Yielded(Some(Value::I64(1))))));
    assert_eq!(t.send(foreign).unwrap_err().trap, Trap::InvalidHandle);
    let text = t.text("live").unwrap();
    t.send(text).unwrap();
    assert_eq!(t.next(), Some(Ok(Step::Returned(text))));
    assert!(t.runtime().heap.collections() > 10);
    assert_eq!(t.runtime().heap.as_str(text).unwrap(), "live");
}

#[test]
fn reply_does_not_refill_fuel() {
    let m = compile(b"fn main()->i64{let n:i64=yield;n}").unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut t = vm.task("main", &[], 1);
    assert_eq!(t.resume(1), Some(Ok(Step::Yielded(None))));
    assert!(t.is_waiting());
    assert_eq!(t.next(), None);
    t.send(Value::I64(42)).unwrap();
    assert_eq!(t.next().unwrap().unwrap_err().trap, Trap::OutOfFuel);
}

#[test]
fn forged_exchange() {
    for op in [
        Op::Exchange(1, None),
        Op::Exchange(0, Some(1)),
        Op::Exchange(0, Some(0)),
    ] {
        let f = Function {
            name: "f".into(),
            params: 0,
            result: Type::I64,
            regs: Box::new([Type::I64]),
            code: [op, Op::Return(0)]
                .map(|op| Instruction {
                    op,
                    span: Span::default(),
                })
                .into(),
        };
        assert!(verify(vec![f].into()).is_err());
    }
}

#[test]
fn automatic_driver_never_waits_for_an_unavailable_sender() {
    use std::task::{Context, Poll, Waker};
    let m = compile(b"fn main()->i64{let n:i64=yield;n}").unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut driver = std::pin::pin!(vm.task("main", &[], 100).drive());
    assert!(matches!(
        driver
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(Err(Failure {
            trap: Trap::WouldBlock,
            ..
        }))
    ));
}
