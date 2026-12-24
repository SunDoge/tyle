use tyle_compiler::compile;
use tyle_vm::*;
const SRC: &str = include_str!("../../../examples/tasks.tyl");
#[test]
fn fifo() {
    let m = compile(SRC.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 32];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let trace = vm
        .task("main", &[], 500)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let mut expected = vec![];
    for x in [0, 1, 2, 11, 12] {
        expected.push(Step::Yielded(Some(Value::I64(x))));
    }
    expected.push(Step::Returned(Value::I64(42)));
    assert_eq!(trace, expected);
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
}

#[test]
fn profiling_counts_a_task_once_across_resumes() {
    let module = compile(br#"fn main()->i64 { yield 1; yield 2; return 3; }"#).unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.set_profiling(true);
    {
        let mut task = vm.task("main", &[], 500);
        assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(1))))));
        assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(2))))));
        assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(3)))));
        assert_eq!(task.next(), None);
    }
    let stats = vm.profile().unwrap();
    assert_eq!(stats.calls, 1);
    assert_eq!(stats.failed_calls, 0);
    assert!(vm.task("main", &[], 0).next().unwrap().is_err());
    let stats = vm.profile().unwrap();
    assert_eq!(stats.calls, 2);
    assert_eq!(stats.failed_calls, 1);
}

#[test]
fn shared_fuel_and_reuse() {
    let m = compile(SRC.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 32];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for fuel in 0..60 {
        let expected = vm.call("main", &[], fuel);
        let actual = vm.task("main", &[], fuel).last().unwrap();
        assert_eq!(actual, expected.map(Step::Returned), "fuel {fuel}");
    }
    vm.set_task_limit(2).unwrap();
    assert_eq!(vm.call("main", &[], 500).unwrap_err().trap, Trap::TaskLimit);
    assert_eq!(vm.set_task_limit(MAX_TASKS + 1), Err(Trap::TaskLimit));
    vm.set_task_limit(3).unwrap();
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
}

#[test]
fn child_failure_cancels_group() {
    let m = compile(
        br#"
        fn child()->void{
            let _=build::action("child","pending");
            yield 1;
            let _=1/0;
        }
        fn main()->i64{
            let _=build::action("parent","pending");
            spawn child();
            return 42;
        }
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 32];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime.allow_actions();
    for cancel in [true, false] {
        let mut task = vm.task("main", &[], 500);
        assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(1))))));
        if !cancel {
            assert_eq!(task.next().unwrap().unwrap_err().trap, Trap::DivisionByZero);
            assert_eq!(task.next(), None);
        }
        drop(task);
        assert!(vm.runtime.actions().is_empty());
    }
    assert_eq!(
        vm.call("main", &[], 500).unwrap_err().trap,
        Trap::DivisionByZero
    );
    assert!(vm.runtime.actions().is_empty());
}

#[test]
fn worker_can_spawn_after_root_returns() {
    let m = compile(
        br#"
        struct Job{a:i64,b:i64}
        fn inner(n:i64)->i64{yield n;return n+1;}
        fn leaf(job:Job)->void{yield inner(job.a)+job.b;}
        fn child(job:Job)->void{spawn leaf(job);yield 0;}
        fn main()->i64{
            let mut x=9;
            spawn child(Job{a:x,b:10});
            x=100;
            return x;
        }
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.set_task_limit(2).unwrap();
    let mut task = vm.task("main", &[], 500);
    for n in [0, 9, 20] {
        assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(n))))));
    }
    assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(100)))));
}

#[test]
fn bounded_stacks() {
    let m = compile(
        b"
        fn recurse(n:i64)->void{yield;recurse(n+1);yield;}
        fn main()->i64{spawn recurse(0);return 9;}
    ",
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(32).unwrap()];
    let mut frames = [Frame::default(); 16];
    for (depth, space, want) in [
        (1, 32, Trap::StackLimit),
        (16, 1, Trap::SlotLimit),
        (4, 32, Trap::StackLimit),
    ] {
        let mut vm = Vm::new(
            &m,
            &mut slots[..m.slots_for_depth(space).unwrap()],
            &mut frames[..depth],
        );
        vm.set_task_limit(2).unwrap();
        assert_eq!(vm.call("main", &[], 500).unwrap_err().trap, want);
    }
}

#[test]
fn reject_invalid_tasks() {
    for s in [
        "fn f()->void{} #[no_suspend] fn main()->i64{spawn f();return 0;}",
        "fn f()->i64{return 0;} fn main()->i64{spawn f();return 0;}",
        "fn f(n:i64)->void{} fn main()->i64{spawn f(true);return 0;}",
        "fn f()->void{} fn main()->i64{spawn f().await;return 0;}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
    for op in [Op::Spawn(999, Box::new([])), Op::Spawn(0, Box::new([]))] {
        let f = Function {
            name: "forged".into(),
            regs: Box::new([Type::I64]),
            params: 0,
            result: Type::I64,
            code: [op, Op::Const(0, Value::I64(0)), Op::Return(0)]
                .map(|op| Instruction {
                    op,
                    span: Span::default(),
                })
                .into(),
        };
        assert!(verify(Box::new([f])).is_err());
    }
}
