//! Time only the warmed allocation loop, excluding collections and setup.
use std::{hint::black_box, time::Instant};
use tyle_vm::{Kind, Registry, Runtime};

const BATCH: usize = 256;

fn main() {
    let mut types = Registry::new("bench", 1);
    let row = types.declare("Row").unwrap();
    types.define(row, Kind::Array(tyle_vm::Type::Str)).unwrap();
    types.validate().unwrap();
    println!("payload,batch,rounds,total_ns");
    for payload in ["text64", "array4"] {
        let mut rt = Runtime::default();
        rt.heap.enable_incremental_gc();
        let text = "x".repeat(64);
        let fields: [_; 4] = std::array::from_fn(|_| rt.heap.text(&text).unwrap());
        let mut elapsed = 0;
        for round in 0..1040 {
            let start = Instant::now();
            match payload {
                "text64" => {
                    for _ in 0..BATCH {
                        black_box(rt.heap.text(black_box(&text)).unwrap());
                    }
                }
                _ => {
                    for _ in 0..BATCH {
                        black_box(rt.heap.array(&types, row, black_box(&fields)).unwrap());
                    }
                }
            }
            if round >= 16 {
                elapsed += start.elapsed().as_nanos();
            }
            assert!(rt.collect_if_needed(&fields));
        }
        assert_eq!(rt.heap.incremental_steps(), 1040);
        rt.collect(&fields);
        assert_eq!(rt.heap.live(), 4);
        println!("{payload},{BATCH},1024,{elapsed}");
    }
}
