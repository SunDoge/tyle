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
    vm.set_auto_gc(true);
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
                let _ = json::decode(Array<Array<str>>, "[[\"some text\",\"more text\"],[]]");
            }
        }
        fn main()->str {
            let view = "preserve".to_uppercase().bytes();
            let items = Array<bytes>(view);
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
    vm.runtime.heap.enable_incremental_gc();
    vm.set_auto_gc(true);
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
