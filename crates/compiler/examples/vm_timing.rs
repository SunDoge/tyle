//! Compare dispatch formats with the same verified programs and resource limits.
use std::{hint::black_box, time::Instant};
use tyle_vm::{Frame, Slot, Value, Vm};
fn main() {
    println!("case,pcs,dispatch_bytes,median_us,p95_us,max_gc_us,stack_scan_units,gc_fuel");
    let compact = std::env::args().any(|a| a == "--compact-ir");
    for (name, src, answer) in [
        (
            "leaf",
            "fn inc(x:i64)->i64{x+1} fn main()->i64{let mut x=0;while x<20000{x=inc(x);}x}",
            20000,
        ),
        (
            "map",
            "fn main()->i64{let mut m=Map<i64,i64>();for i in 0..128 {m=m.put(i,i);}let mut s=0;for i in 0..5000{s=s+m.get(119);}s}",
            595000,
        ),
        (
            "text",
            r#"fn main()->i64{let mut s="a";for i in 0..5000{s=s+"";}s.len()}"#,
            1,
        ),
        (
            "gc",
            r#"fn main()->i64{let mut n=0;for i in 0..4000 {let s="abc,def".split(",");n=n+s.get(0).len();}n}"#,
            12000,
        ),
    ] {
        let m = tyle_compiler::compile(src.as_bytes()).unwrap();
        let pcs: usize = m.functions().iter().map(|f| f.code.len()).sum();
        let m = if compact { m.compact_ir() } else { m };
        let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
        let mut frames = [Frame::default(); 16];
        let mut samples = vec![];
        let mut pause = 0;
        let mut p = tyle_vm::Profile::default();
        for i in 0..55 {
            let mut vm = Vm::new(&m, &mut slots, &mut frames);
            vm.set_profiling(true);
            let start = Instant::now();
            let v = black_box(vm.call("main", &[], 100_000_000)).unwrap();
            let elapsed = start.elapsed().as_nanos();
            assert_eq!(v, Value::I64(answer));
            if i >= 5 {
                samples.push(elapsed);
                p = vm.profile().unwrap();
                pause = pause.max(p.max_collection_time.as_nanos());
            }
        }
        samples.sort_unstable();
        println!(
            "{name},{pcs},{},{:.2},{:.2},{:.2},{},{}",
            m.instruction_bytes(),
            samples[24] as f64 / 1000.,
            samples[47] as f64 / 1000.,
            pause as f64 / 1000.,
            p.stack_scan_units,
            p.gc_fuel
        );
    }
}
