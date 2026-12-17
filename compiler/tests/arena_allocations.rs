// Separate process so the global allocator sees only this test.
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;
use tyle_vm::*;

#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn warm_arena_and_batched_collection() {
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
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(1).unwrap()];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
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
