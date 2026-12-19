//! Signal update and mount costs using a counting host callback.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Instant;
use tyle::{
    Module, Type, Value, Vm,
    signals::{self, ReactiveVm},
    vm::{Frame, Slot},
};

const SOURCE: &str = r#"
import fn emit(n:i64)->bool;
fn watch(s:Signal<i64>){
    let _=effect([s] || {let _=emit(s.get());});
}
fn mount()->Signal<i64>{
    let first=signal(0);
    watch(first);
    for row in 1..1000 { watch(signal(row)); }
    first
}
fn mount_computed()->Signal<i64>{
    let s=signal(0);
    let c=computed([s] || s.get()*2);
    let _=effect([c] || {let _=emit(c.get()+c.get());});
    s
}
fn mount_fanout()->Signal<i64>{
    let s=signal(0);
    for i in 0..100 { watch(s); }
    s
}
fn mount_large()->Signal<i64>{
    let s=signal(0);
    for i in 0..1000 { watch(s); }
    s
}
fn change(s:Signal<i64>,n:i64)->i64 {s.set(n);s.get()}
fn burst(s:Signal<i64>,n:i64)->i64 {
    batch([s,n] || {for i in 0..10 {s.set(n*10+i);}});
    s.get()
}
"#;

const FUEL: u64 = 50_000_000;
fn measure(module: &Module, backend: &str, round: usize, init: &str, update: &str) {
    let mut slots = vec![Slot::default(); module.slots_for_depth(48).unwrap()];
    let mut frames = [Frame::default(); 48];
    let mut vm = Vm::new(module, &mut slots, &mut frames);
    vm.set_auto_gc(true);
    vm.runtime.heap.enable_incremental_gc();
    let counter = Arc::new(AtomicUsize::new(0));
    let sink = counter.clone();
    vm.runtime
        .grant("emit", &[Type::I64], Type::Bool, 10, move |_, a| {
            std::hint::black_box(a[0]);
            sink.fetch_add(1, Ordering::Relaxed);
            Ok(Value::Bool(true))
        });
    let mut vm = ReactiveVm::new(vm, 2048).unwrap();
    let start = Instant::now();
    let first = vm.call(init, &[], FUEL).unwrap();
    let mount = start.elapsed().as_nanos();
    let first = vm.persist(first).unwrap();
    vm.collect(&[]).unwrap();
    let (initial, per_call, iterations) = match init {
        "mount" => (1000, 1, 2000),
        "mount_computed" => (1, 1, 2000),
        "mount_large" => (1000, 1000, 50),
        _ => (100, 100, 200),
    };
    assert_eq!(counter.swap(0, Ordering::Relaxed), initial);
    let mut gc = vec![];
    let mut samples = Vec::with_capacity(iterations);
    for i in 1..=iterations + 50 {
        let n = i as i64;
        let count = vm.heap().collections();
        let start = Instant::now();
        let result = vm.call(update, &[*first, Value::I64(n)], FUEL).unwrap();
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(
            result,
            Value::I64(if update == "burst" { 10 * n + 9 } else { n })
        );
        assert_eq!(counter.swap(0, Ordering::Relaxed), per_call);
        if i > 50 {
            samples.push(elapsed);
            if vm.heap().collections() != count {
                gc.push(elapsed);
            }
        }
    }
    samples.sort_unstable();
    gc.sort_unstable();
    let gc_p99 = gc.get(gc.len() * 99 / 100).copied().unwrap_or(0);
    println!(
        "{round},{backend},{init},{update},{iterations},{mount},{},{},{},{},{gc_p99}",
        samples[iterations / 2],
        samples[iterations * 95 / 100],
        samples[iterations * 99 / 100],
        gc.len()
    );
}

fn main() {
    let module = signals::compile(SOURCE).unwrap();
    println!(
        "round,backend,setup,operation,iterations,mount_ns,p50_ns,p95_ns,p99_ns,gc_calls,gc_call_p99_ns"
    );
    for round in 1..=6 {
        for (setup, update) in [
            ("mount", "change"),
            ("mount", "burst"),
            ("mount_computed", "change"),
            ("mount_fanout", "change"),
            ("mount_large", "change"),
        ] {
            measure(&module, "tyle", round, setup, update);
        }
    }
}
