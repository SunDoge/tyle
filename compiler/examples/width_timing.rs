//! Compare whole calls on a reused module, including fuel and signature checks.
use std::{hint::black_box, time::Instant};
use tyle_vm::{Frame, Slot, Type, Value, Vm};

fn main() {
    for ty in [
        Type::I8,
        Type::U8,
        Type::I16,
        Type::U16,
        Type::I32,
        Type::U32,
        Type::I64,
        Type::U64,
        Type::F32,
        Type::F64,
    ] {
        let t = ty.name();
        let value = |n: i32| match ty {
            Type::F32 => Value::F32(n as f32),
            Type::F64 => Value::F64(f64::from(n)),
            _ => ty.integer(i128::from(n)).unwrap(),
        };
        for (term, n, total) in [("i", 1000, 499500), ("step", 100, 100)] {
            if ty.is_integer() && ty.integer(total.into()).is_none() {
                continue;
            }
            let src = format!(
                "fn main(end:{t},step:{t})->{t}{{let mut i:{t}=0;let mut sum:{t}=0;while i<end{{sum=sum+{term};i=i+step;}}return sum;}}"
            );
            let m = tyle_compiler::compile(src.as_bytes()).unwrap();
            let mut slots = vec![Slot::default(); m.slots_for_depth(1).unwrap()];
            let mut frames = [Frame::default()];
            let mut vm = Vm::new(&m, &mut slots, &mut frames);
            let args = [value(n), value(1)];
            let expected = Ok(value(total));
            let mut call = || {
                assert_eq!(
                    black_box(vm.call("main", black_box(&args), 100_000)),
                    expected
                )
            };
            for _ in 0..100 {
                call();
            }
            let mut samples = [0; 9];
            for sample in &mut samples {
                let start = Instant::now();
                for _ in 0..500 {
                    call();
                }
                *sample = start.elapsed().as_nanos() / 500;
            }
            samples.sort_unstable();
            println!("{t} sum+{term} x{n} {} ns/call", samples[4]);
        }
    }
}
