//! CSV output in nanoseconds. JIT-enabled hosts retain the VM fallback.
use std::{hint::black_box, time::Instant};
#[cfg(feature = "jit")]
use tyle_jit::Executable;
use tyle_vm::{Frame, Slot, Value as V, Vm};
fn main() {
    let case = std::env::args().nth(1).unwrap();
    let n: i64 = std::env::args().nth(2).unwrap().parse().unwrap();
    let workload = if case == "hot" { "lookup" } else { &case };
    let src = std::fs::read(format!("workloads/{workload}.tyl")).unwrap();
    let args = match case.as_str() {
        "hot" => [V::I64(n), V::I64(13), V::I64(15)],
        "branch" | "mixed" | "lookup" => [V::I64(n), V::I64(13), V::I64(127)],
        "sum" | "calls" => [V::I64(n), V::I64(13), V::I64(1)],
        "affine" => [V::I64(n), V::F64(0.25), V::F64(0.999_999)],
        _ => panic!("unknown workload"),
    };
    for _ in 0..31 {
        let start = Instant::now();
        let m = tyle_compiler::compile(black_box(&src)).unwrap();
        let frontend = start.elapsed().as_nanos();
        #[cfg(feature = "jit")]
        let native = tyle_jit::cranelift::Program::compile(&m, "run").unwrap();
        let total = start.elapsed().as_nanos();
        let mut slots = vec![Slot::default(); m.slots_for_depth(4).unwrap()];
        let mut frames = [Frame::default(); 4];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        let bytes = m.instruction_bytes();
        #[cfg(feature = "jit")]
        let bytes = if let Some(code) = &native {
            code.code_bytes()
        } else {
            assert!(std::env::var_os("ALLOW_VM").is_some());
            bytes
        };
        let mut call = || {
            let args = black_box(&args);
            #[cfg(feature = "jit")]
            if let Some(code) = &native {
                return code.call(args, 100_000_000).unwrap();
            }
            vm.call("run", args, 100_000_000).unwrap()
        };
        let t = Instant::now();
        let answer = call();
        let first = t.elapsed().as_nanos();
        let t = Instant::now();
        for _ in 0..5 {
            assert_eq!(black_box(call()), answer);
        }
        let warm = t.elapsed().as_nanos() / 5;
        let result = match answer {
            V::I64(n) => n as f64,
            V::F64(x) => x,
            _ => unreachable!(),
        };
        println!("{frontend},{total},{first},{warm},{bytes},{result:.17}");
    }
}
