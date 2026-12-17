// Separate process so parallel tests cannot affect the global allocator counts.
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;
use tyle_compiler::reload::{LiveModule, Workspace};
use tyle_vm::*;
#[global_allocator]
static SYSTEM: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn fixed_heaps_and_no_per_update_allocations() {
    let a = FixedBuffer::<65536>::new();
    let b = FixedBuffer::<65536>::new();
    let first = &a;
    let second = &b;
    let limits = Limits {
        objects: 128,
        atoms: 4,
        ..Limits::default()
    };
    let mut slots = [Slot::default(); 64];
    let mut frames = [Frame::default(); 4];
    let mut w = Workspace {
        slots: &mut slots,
        frames: &mut frames,
        fuel: 500,
    };
    let mut app = LiveModule::load(
        include_bytes!("../../../examples/reload/v1.tyl"),
        |_| Runtime::from_buffer(limits, &first),
        &mut w,
    )
    .unwrap();
    app.call("click", &[], &mut w).unwrap();
    let old = app
        .reload(
            include_bytes!("../../../examples/reload/v2.tyl"),
            |_| Runtime::from_buffer(limits, &second),
            &mut w,
        )
        .unwrap();
    drop(old);
    let region = Region::new(SYSTEM);
    for i in 0..1000 {
        app.call("click", &[], &mut w).unwrap();
        if i % 16 == 0 {
            app.collect(&[]);
        }
    }
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );
    let values = app.runtime().heap.values(app.state()).unwrap();
    assert_eq!(values[3], Value::I64(2001));
    assert_eq!(app.runtime().heap.as_str(values[1]), Ok("Ada"));
}
