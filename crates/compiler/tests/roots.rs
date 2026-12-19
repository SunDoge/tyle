use std::sync::Arc;
use tyle_compiler::compile;
use tyle_vm::*;
#[test]
fn registered_objects_release_after_last_guard_and_cannot_revive() {
    let m = compile(b"opaque Widget; fn hold(x:ptr<Widget>)->ptr<Widget>{x}").unwrap();
    let ptr = HostPtr::<String>::bind(m.registry(), "ptr<Widget>").unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let object = Arc::new(String::from("widget"));
    let dropped = Arc::downgrade(&object);
    let v = ptr.share(&mut vm.runtime.heap, object).unwrap();
    let retained = vm.persist(v).unwrap();
    let weak = retained.downgrade();
    vm.runtime.collect(&[]);
    assert_eq!(weak.get(&vm), Some(v));
    assert!(dropped.upgrade().is_some());
    drop(retained);
    vm.runtime.collect(&[]);
    assert!(dropped.upgrade().is_none());
    let _ = ptr
        .share(&mut vm.runtime.heap, Arc::new(String::new()))
        .unwrap();
    assert_eq!(weak.get(&vm), None);
    assert_eq!(vm.persist(v).unwrap_err(), Trap::InvalidHandle);
}
#[test]
fn long_calls_preserve_parked_lane_and_host_roots() {
    let m = compile(
        br#"
    #[suspend] import fn read()->str;
    fn churn(){for i in 0..1000 {let _="temp ${i}";}}
    fn main()->str{
        let keep="parked".to_uppercase();
        task churn();
        let suffix=read();
        keep+suffix
    }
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
    vm.runtime
        .grant_suspend("read", &[], Type::Str, 1, |_, _, _| Ok(HostResult::Pending));
    let v = vm.runtime.heap.text("host").unwrap();
    let host = vm.persist(v).unwrap();
    let mut task = vm.task("main", &[], 10_000_000);
    let Step::Pending(id) = task.next().unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(task.next(), Some(Ok(Step::Waiting)));
    assert!(task.runtime().heap.collections() > 10);
    let suffix = task.text("!").unwrap();
    task.complete(id, Ok(suffix)).unwrap();
    let Step::Returned(out) = task.next().unwrap().unwrap() else {
        panic!()
    };
    drop(task);
    assert_eq!(vm.runtime.heap.as_str(out), Ok("PARKED!"));
    assert_eq!(vm.runtime.heap.as_str(*host), Ok("host"));
    assert_eq!(
        vm.call("churn", &[], 250).unwrap_err().trap,
        Trap::OutOfFuel
    );
}

#[test]
fn incremental_steps_preserve_suspended_frames_and_heap_views() {
    let m = compile(
        br#"
        #[suspend] import fn wait()->str;
        fn churn(){
            for i in 0..2000 {
                let words = "alpha123,beta1234".split(",");
                let _ = words.get(0) + words.get(1);
                let _ = json::decode(Vec<Vec<str>>, "[[\"some text\",\"more text\"],[]]");
            }
        }
        fn main()->str {
            let view = "preserve".to_uppercase().bytes();
            let items = Vec<bytes>(view);
            task churn();
            let extra = wait();
            str.from_utf8(items.get(0)).unwrap_or("bad") + extra
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("wait", &[], Type::Str, 1, |_, _, _| Ok(HostResult::Pending));
    let mut task = vm.task("main", &[], 100_000_000);
    let Step::Pending(id) = task.next().unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(task.next(), Some(Ok(Step::Waiting)));
    assert!(task.runtime().heap.incremental_steps() > 100);
    let extra = task.text("!").unwrap();
    task.complete(id, Ok(extra)).unwrap();
    let Step::Returned(result) = task.next().unwrap().unwrap() else {
        panic!()
    };
    drop(task);
    assert_eq!(vm.runtime.heap.as_str(result), Ok("PRESERVE!"));
    vm.runtime.collect(&[result]);
    assert_eq!(vm.runtime.heap.as_str(result), Ok("PRESERVE!"));
}

#[test]
fn default_gc_and_manual_modes_on_the_same_vm() {
    let module = compile(
        br#"
        fn churn() { for i in 0..300 { let _ = "item ${i}"; } }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(2).unwrap()];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let saved = vm.runtime.heap.text("host").unwrap();
    let saved = vm.persist(saved).unwrap();
    vm.call("churn", &[], 1_000_000).unwrap();
    assert!(vm.runtime.heap.incremental_steps() > 0);
    let count = vm.runtime.heap.collections();
    vm.set_auto_gc(false);
    vm.call("churn", &[], 1_000_000).unwrap();
    assert_eq!(vm.runtime.heap.collections(), count);
    vm.runtime.heap.disable_incremental_gc();
    vm.set_auto_gc(true);
    vm.call("churn", &[], 1_000_000).unwrap();
    assert!(vm.runtime.heap.collections() > count);
    assert_eq!(vm.runtime.heap.incremental_steps(), 0);
    vm.runtime.heap.enable_incremental_gc();
    vm.call("churn", &[], 1_000_000).unwrap();
    assert!(vm.runtime.heap.incremental_steps() > 0);
    assert_eq!(vm.runtime.heap.as_str(*saved), Ok("host"));
    vm.runtime.collect(&[]);
    assert_eq!(vm.runtime.heap.live(), 1);
}

#[test]
fn default_single_shot_vm_skips_unnecessary_collections() {
    let module = compile(br#"fn main()->str { "ok" }"#).unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, Runtime::default());
    let result = vm.call("main", &[], 100).unwrap();
    assert_eq!(vm.runtime.heap.as_str(result), Ok("ok"));
    assert_eq!(vm.runtime.heap.collections(), 0);
}

#[test]
fn live_root_fuel_ignores_dead_locals_and_numeric_stack_width() {
    let run = |count: usize| {
        let locals = (0..count)
            .map(|i| format!("let n{i}={i};"))
            .collect::<String>();
        let src = format!(
            r#"fn main()->str {{
            let saved="live".to_uppercase();
            {locals}
            for i in 0..600 {{ let _="tmp ${{i}}"; }}
            saved
        }}"#
        );
        let module = compile(src.as_bytes()).unwrap();
        let mut slots = vec![Slot::default(); module.slots_for_depth(1).unwrap()];
        let mut frames = [Frame::default()];
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        vm.runtime.heap.set_gc_step_limit(64);
        vm.set_profiling(true);
        let v = vm.call("main", &[], 1_000_000).unwrap();
        assert_eq!(vm.runtime.heap.as_str(v), Ok("LIVE"));
        let p = vm.profile().unwrap();
        assert!(p.collections > 1 && p.max_incremental_cells <= 64 && p.incremental_cells > 0);
        assert!(p.gc_fuel >= p.stack_scan_units && p.collection_time >= p.max_collection_time);
        assert!(p.stack_scan_units >= 2 * p.collections);
        (p.stack_scan_units, p.gc_fuel)
    };
    assert_eq!(run(0), run(90));
}

#[test]
fn immutable_map_hints_are_checked_after_updates_and_gc() {
    let m = compile(
        br#"fn main()->i64{
        let mut a=Map<i64,i64>();
        for i in 0..80 { a=a.put(i,i); }
        let b=a.put(42,1000);
        let mut sum=0;
        for j in 0..300 {
            let _="churn ${j}";
            sum=sum+a.get(42)+b.get(42)+a.get(73);
        }
        sum
    }"#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 10_000_000), Ok(Value::I64(1115 * 300)));
    assert!(vm.runtime.heap.collections() > 0);
}

#[test]
fn split_preserves_empty_parts_across_batch_boundaries() {
    for sep in [",", "界"] {
        for n in [1, 7, 8, 9, 16, 17] {
            let data = sep.repeat(n - 1);
            let module =
                compile(format!(r#"fn main()->i64{{"{data}".split("{sep}").len()}}"#).as_bytes())
                    .unwrap();
            let mut slots = vec![Slot::default(); module.slots_for_depth(1).unwrap()];
            let mut frames = [Frame::default()];
            let mut vm = Vm::new(&module, &mut slots, &mut frames);
            assert_eq!(vm.call("main", &[], 10000), Ok(Value::I64(n as i64)));
        }
    }
}
