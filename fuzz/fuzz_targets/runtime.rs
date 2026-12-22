#![no_main]
use libfuzzer_sys::fuzz_target;
use tyle_vm::{GcStep, Runtime, VerifiedModule};

fuzz_target!(|input: &[u8]| {
    // Start with a real image so mutations can reach past the header.
    static IMAGE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let mut bytes = IMAGE
        .get_or_init(|| {
            tyle_compiler::compile(b"fn main()->i64 { 42 }")
                .unwrap()
                .to_bytecode()
                .unwrap()
        })
        .clone();
    let mut rt = Runtime::default();
    let root = rt.heap.text("root").unwrap();
    let mut keep = vec![root];
    for pair in input.chunks_exact(2).take(512) {
        let index = usize::from(pair[0]) % bytes.len();
        bytes[index] ^= pair[1];
        match pair[0] % 8 {
            0 => rt.heap.disable_incremental_gc(),
            1 => rt.heap.enable_incremental_gc(),
            2 => rt.collect(&keep),
            3 => keep.truncate(1),
            4 => {
                if rt.gc_step(&keep, usize::from(pair[1])) == GcStep::FullRequired {
                    rt.collect(&keep);
                }
            }
            _ => {
                let value = rt.heap.text("payload").unwrap();
                if pair[1] % 2 == 0 {
                    keep.push(value);
                }
            }
        }
    }
    rt.collect(&keep);
    assert_eq!(rt.heap.as_str(root), Ok("root"));
    for value in &keep[1..] {
        assert_eq!(rt.heap.as_str(*value), Ok("payload"));
    }
    if let Ok(module) = VerifiedModule::from_bytecode(&bytes)
        && let Ok(saved) = module.to_bytecode()
    {
        VerifiedModule::from_bytecode(&saved).unwrap();
    }
});
