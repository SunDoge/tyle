//! Time fresh compilation and repeated VM calls separately in a release build.
use std::{hint::black_box, time::Instant};
use tyle_compiler::compile_script;
use tyle_vm::{Frame, Native, Op, Slot, Value, Vm};

fn measure(name: &str, source: &str, expected: i64, iterations: usize) {
    let compile = || compile_script(black_box(source.as_bytes())).unwrap();
    let m = compile();
    let count = m
        .functions()
        .iter()
        .flat_map(|f| &f.code)
        .filter(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _)))
        .count();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.set_profiling(true);
    assert_eq!(
        vm.call("main", &[], 10_000_000).unwrap(),
        Value::I64(expected)
    );
    let growth = vm.profile().unwrap().heap_growth_bytes;
    let live = vm.runtime.heap.live();
    vm.set_profiling(false);
    let mut call = || vm.call("main", &[], 10_000_000).unwrap();
    let repeats = if expected == 42 { 1000 } else { 10 };
    let mut times = vec![];
    for i in 0..17 {
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(compile());
        }
        let build = start.elapsed().as_secs_f64() * 1e6 / iterations as f64;
        let start = Instant::now();
        for _ in 0..repeats {
            assert_eq!(black_box(call()), Value::I64(expected));
        }
        let run = start.elapsed().as_secs_f64() * 1e6 / repeats as f64;
        if i >= 2 {
            times.push((build, run));
        }
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    let build = times[7].0;
    times.sort_by(|a, b| a.1.total_cmp(&b.1));
    println!(
        "{name} compile_us={build:.2} run_us={:.2} ref_new={count} live={live} growth_bytes={growth}",
        times[7].1
    );
}
fn main() {
    for (name, helper, action) in [
        ("local", "", "p.x+=1;"),
        ("direct", "fn inc(a:&mut P){a.x+=1;}", "inc(&mut p);"),
        (
            "chain",
            "fn inner(a:&mut P){a.x+=1;} fn inc(a:&mut P){inner(a);}",
            "inc(&mut p);",
        ),
        (
            "return",
            "fn same(a:&mut P)->&mut P{a}",
            "same(&mut p).x+=1;",
        ),
    ] {
        let src = format!(
            "struct P{{x:i64}} {helper} fn main()->i64{{let mut p=P{{x:0}};for i in 0..10000{{{action}}}p.x}}"
        );
        measure(name, &src, 10000, 50);
    }
    let mut src = "struct P{x:i64} fn inc(p:&mut P){p.x+=1;}".to_owned();
    for i in 0..200 {
        src.push_str(&format!(
            "fn site{i}()->i64{{let mut p=P{{x:41}};inc(&mut p);p.x}}"
        ));
    }
    src.push_str("fn main()->i64{site0()}");
    measure("200-sites", &src, 42, 3);
}
