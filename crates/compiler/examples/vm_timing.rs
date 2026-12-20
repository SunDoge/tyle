//! Compare dispatch formats with the same verified programs and resource limits.
use std::{hint::black_box, time::Instant};
use tyle_vm::{Frame, Slot, Value, Vm};
fn main() {
    println!("case,pcs,dispatch_bytes,median_us,p95_us,max_gc_us,stack_scan_units,gc_fuel");
    let compact = std::env::args().any(|a| a == "--compact-ir");
    for (name, src, answer) in [
        (
            "dispatch",
            "fn main()->i64{let mut a=3;for i in 0..100000{a=(a+i)*3-a*2;}a}",
            14999850003,
        ),
        (
            "cell",
            "fn main()->i64{let c=Cell<i64>(3);let mut a=0;for i in 0..100000{a=a+c.get();}a}",
            300000,
        ),
        (
            "fields",
            "struct P{x:i64,y:i64} fn main()->i64{let c=Cell<P>(P{x:3,y:4});let mut a=0;for i in 0..100000{let p=c.get();a=a+p.x+p.y;}a}",
            700000,
        ),
        (
            "tail_sum",
            "fn sum(n:i64,a:i64)->i64{if n<1{return a;}sum(n-1,a+n)} fn main()->i64{sum(100000,0)}",
            5_000_050_000,
        ),
        (
            "while_sum",
            "fn main()->i64{let mut n=100000;let mut a=0;while 0<n{a=a+n;n=n-1;}a}",
            5_000_050_000,
        ),
        (
            "leaf",
            "fn inc(x:i64)->i64{x+1} fn main()->i64{let mut x=0;while x<20000{x=inc(x);}x}",
            20000,
        ),
        (
            "map",
            "fn main()->i64{let mut m=Map<i64,i64>();for i in 0..128 {m=m.put(i,i);}let mut s=0;for i in 0..5000{s=s+m[119];}s}",
            595000,
        ),
        (
            "text",
            r#"fn main()->i64{let mut s="a";for i in 0..5000{s=s+"";}s.len()}"#,
            1,
        ),
        (
            "gc",
            r#"fn main()->i64{let mut n=0;for i in 0..4000 {let s="abc,def".split(",");n=n+s[0].len();}n}"#,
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
