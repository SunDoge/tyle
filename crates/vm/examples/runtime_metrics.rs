//! Small, independently repeatable workloads. Timings exclude setup.
use std::{hint::black_box, time::Instant};
use tyle_vm::*;

fn average(mut f: impl FnMut() -> Value) -> u128 {
    let start = Instant::now();
    for _ in 0..50_000 {
        black_box(f());
    }
    start.elapsed().as_nanos() / 50_000
}

fn main() {
    let mut types = Registry::default();
    let map = types.declare("Table").unwrap();
    let array = types.declare("Items").unwrap();
    types.define(map, Kind::Map(Type::I64, Type::I64)).unwrap();
    types.define(array, Kind::Array(Type::I64)).unwrap();
    types.validate().unwrap();
    let mut rt = Runtime::default();
    let data: Vec<_> = (0..4096)
        .flat_map(|k| [Value::I64(k), Value::I64(k)])
        .collect();
    let table = rt.heap.map(&types, map, &data).unwrap();
    let items = rt.heap.array(&types, array, &data).unwrap();
    let key = Value::I64(4095);
    let mut get = |object, budget: &mut u64| {
        rt.invoke(&types, &Native::Get, &[object, key], budget)
            .unwrap()
    };
    for _ in 0..2 {
        assert_eq!(get(table, &mut 20000), key);
    }
    let mut budget = 32;
    assert_eq!(get(table, &mut budget), key);
    let map_ns = average(|| get(table, &mut 32));
    let vec_ns = average(|| get(items, &mut 1));
    println!("map_ns={map_ns} map_fuel={} vec_ns={vec_ns}", 32 - budget);

    let sig = Native::Host("echo".into(), Box::new([Type::I64]), Type::I64);
    let m = verify(Box::new([Function {
        name: "host".into(),
        params: 1,
        regs: Box::new([Type::I64, Type::I64]),
        result: Type::I64,
        code: [Op::Native(1, sig, Box::new([0])), Op::Return(1)]
            .into_iter()
            .map(|op| Instruction {
                op,
                span: Span::default(),
            })
            .collect(),
    }]))
    .unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant("echo", &[Type::I64], Type::I64, 1, |_, args| Ok(args[0]));
    assert_eq!(vm.call_index(0, &[key], 20), Ok(key));
    let host_ns = average(|| vm.call_index(0, &[black_box(key)], 20).unwrap());
    let mut times = Vec::with_capacity(1000);
    for _ in 0..1000 {
        for _ in 0..32 {
            vm.runtime.heap.text("short-lived payload").unwrap();
        }
        let start = Instant::now();
        let outcome = vm.runtime.gc_step(&[], 64);
        times.push(start.elapsed().as_nanos());
        assert!(matches!(outcome, GcStep::Swept { .. }));
    }
    times.sort_unstable();
    println!(
        "host_ns={host_ns} gc_p50_ns={} gc_p99_ns={} gc_max_ns={} heap_reserved_B={} vm_B={}",
        times[499],
        times[989],
        times[999],
        vm.runtime.heap.reserved(),
        size_of::<Vm>()
    );
}
