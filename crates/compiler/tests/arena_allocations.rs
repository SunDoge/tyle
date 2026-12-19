// Separate process so the global allocator sees only this test.
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;
use tyle_vm::*;

#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn warm_arena_and_batched_collection() {
    // Even the first dispatch must not materialize the archived IR.
    let sum = tyle_compiler::compile(include_bytes!("../../../examples/sum.tyl"))
        .unwrap()
        .compact_ir();
    let mut slots = [Slot::default(); 64];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&sum, &mut slots, &mut frames);
    let first = Region::new(ALLOC);
    assert_eq!(sum.signature(0).unwrap().0, "main");
    assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(45)));
    assert_eq!(first.change().allocations, 0);

    let module = tyle_compiler::compile(
        br#"
        fn scan(s:str)->u32 { return s.chars().sum(); }
        fn view(s:str)->bytes { return s.bytes(); }
        fn main()->i64{
            let a="a"+"b";
            let m=Map<str,i64>().put(a,40);
            let n=m.put("ab",2);
            let xs=n.keys().push("c");
            return m.get(xs.get(0))+n.get(a);
        }
    "#,
    )
    .unwrap()
    .compact_ir();
    let mut slots = vec![Slot::default(); module.slots_for_depth(1).unwrap()];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.set_auto_gc(false);
    for _ in 0..32 {
        vm.call("main", &[], 1000).unwrap();
        vm.runtime.collect_if_needed(&[]);
    }
    let region = Region::new(ALLOC);
    let mut collections = 0;
    for _ in 0..100 {
        assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(42)));
        collections += usize::from(vm.runtime.collect_if_needed(&[]));
    }
    let stats = region.change();
    assert!((1..100).contains(&collections));
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );

    // After warming metadata, neither input mode needs a payload allocation.
    let owned = String::from("a🦀");
    let region = Region::new(ALLOC);
    let borrowed = vm.runtime.heap.borrow_text("a🦀").unwrap();
    let moved = vm.runtime.heap.take_text(owned).unwrap();
    for input in [borrowed, moved] {
        let view = vm.call("view", &[input], 100).unwrap();
        assert_eq!(vm.runtime.heap.as_bytes(view).unwrap(), "a🦀".as_bytes());
        assert_eq!(
            vm.call("scan", &[input], 100),
            Ok(Value::U32('a' as u32 + '🦀' as u32))
        );
    }
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );
}
