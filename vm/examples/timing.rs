mod common;
use std::{hint::black_box, time::Instant};
use tyle_vm::*;
fn main() {
    let m = common::sum();
    let mut slots = [Slot::default(); 4];
    let mut frames = [Frame::default(); 1];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let start = Instant::now();
    let result = vm.call("main", &[], 98);
    let first = start.elapsed().as_nanos();
    assert_eq!(result, Ok(Value::I64(45)));
    const N: u128 = 100_000;
    let start = Instant::now();
    for _ in 0..N {
        assert_eq!(black_box(vm.call("main", &[], 98)), Ok(Value::I64(45)));
    }
    println!(
        "first_ns={first} repeat_ns={} slot_B={} frame_B={}",
        start.elapsed().as_nanos() / N,
        size_of::<Slot>(),
        size_of::<Frame>()
    );
}
