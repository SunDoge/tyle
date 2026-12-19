use tyle::{
    Module, Value, Vm,
    vm::{Frame, Slot, Step, Trap, Type},
};

#[test]
fn commands_commit_only_at_explicit_yields() {
    let module = Module::compile(
        r#"
        import fn emit(value: i64) -> void;
        pub fn frames() -> void {
            for i in 0..3 {
                emit(i);
                yield i;
            }
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime
        .grant_batched(module.registry(), "emit", &[Type::I64], 1, 7)
        .unwrap();
    let mut task = vm.task("frames", &[], 100);
    let mut site = None;
    for frame in 0..3 {
        task.begin_batch(4, 4).unwrap();
        assert_eq!(task.resume(1), Some(Ok(Step::TimeSliceExpired)));
        assert!(matches!(task.finish_batch(|_, _| ()), Err(Trap::HostError)));
        assert!(task.reset_fuel_at_yield(100).is_err());
        loop {
            match task.resume(5).unwrap().unwrap() {
                Step::TimeSliceExpired => continue,
                Step::Yielded(Some(Value::I64(n))) => {
                    assert_eq!(n, frame);
                    break;
                }
                other => panic!("unexpected task event {other:?}"),
            }
        }
        let got = task
            .finish_batch(|_, batch| {
                let mut calls = batch.iter();
                let call = calls.next().unwrap();
                assert_eq!(call.tag, 7);
                assert_eq!(call.args, &[Value::I64(frame)]);
                assert!(calls.next().is_none());
                call.site
            })
            .unwrap();
        assert_eq!(*site.get_or_insert(got), got);
        task.reset_fuel_at_yield(100).unwrap();
    }
    assert!(matches!(task.next(), Some(Ok(Step::Returned(_)))));
}

#[test]
fn batch_payloads_survive_collection_and_failed_batches_are_discarded() {
    for incremental in [false, true] {
        check_batch_payloads(incremental);
    }
}

fn check_batch_payloads(incremental: bool) {
    let module = tyle_compiler::compile(
        br#"
        import fn emit(value: str) -> void;
        pub fn build(n: i64) -> void {
            for i in 0..n { emit("item${i}"); }
        }
    "#,
    )
    .unwrap()
    .compact_ir();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    if !incremental {
        vm.runtime.heap.disable_incremental_gc();
    }
    vm.runtime
        .grant_batched(module.registry(), "emit", &[Type::Str], 1, 0)
        .unwrap();
    vm.runtime.begin_batch(1000, 1000).unwrap();
    vm.call("build", &[Value::I64(1000)], 1_000_000).unwrap();
    assert!((1..50).contains(&vm.runtime.heap.collections()));
    assert_eq!(vm.runtime.heap.incremental_steps() > 0, incremental);
    vm.runtime
        .finish_batch(|heap, batch| {
            assert_eq!(batch.iter().count(), 1000);
            for (index, call) in batch.iter().enumerate() {
                assert_eq!(heap.as_str(call.args[0]).unwrap(), format!("item{index}"));
            }
        })
        .unwrap();
    vm.runtime.begin_batch(1, 1).unwrap();
    assert_eq!(
        vm.call("build", &[Value::I64(2)], 1_000_000)
            .unwrap_err()
            .trap,
        Trap::HeapLimit
    );
    assert!(matches!(
        vm.runtime.finish_batch(|_, _| ()),
        Err(Trap::HostError)
    ));
}
