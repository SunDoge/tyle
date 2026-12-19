//! Count live allocation bytes after compilation separately from timing runs.
mod support;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;
#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
fn main() {
    let (input, src, compact) = support::source();
    let compile = || {
        let m = tyle_compiler::compile(&src).unwrap();
        if compact { m.compact_ir() } else { m }
    };
    drop(compile());
    let region = Region::new(ALLOC);
    let m = compile();
    let stats = region.change();
    let bytes = stats.bytes_allocated - stats.bytes_deallocated;
    let code = m.instruction_bytes();
    let count = m.function_count();
    drop(m);
    let after = region.change();
    assert_eq!(after.bytes_allocated, after.bytes_deallocated);
    println!("{input} functions={count} compact_ir={compact} dispatch={code} retained={bytes}");
}
