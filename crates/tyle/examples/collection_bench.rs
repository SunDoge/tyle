//! Time insertion, duplicate probes and a snapshot in one script call.
use std::time::Instant;
use tyle::{
    Module, Value, Vm,
    vm::{Frame, Slot},
};

fn main() {
    let m = Module::compile(
        r#"
        fn run(n:i64,stride:i64)->i64{
            let xs=Cell<Vec<i64>>(Vec<i64>());
            for i in 0..n {
                let item=i*stride;
                let _=xs.insert_unique(item-item/n*n);
            }
            for i in 0..n {
                if xs.insert_unique(i) {return -1;}
            }
            let snap=xs.get();
            if snap.get(1)!=stride {return -1;}
            snap.len()
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    println!("size,stride,round,elapsed_ns");
    for n in [1024, 4096, 8192] {
        for stride in [1, 683] {
            for round in 0..=6 {
                vm.runtime.collect(&[]);
                let start = Instant::now();
                let v = vm
                    .call("run", &[Value::I64(n), Value::I64(stride)], 200_000_000)
                    .unwrap();
                let ns = start.elapsed().as_nanos();
                assert_eq!(v, Value::I64(n));
                if round > 0 {
                    println!("{n},{stride},{round},{ns}");
                }
            }
        }
    }
}
