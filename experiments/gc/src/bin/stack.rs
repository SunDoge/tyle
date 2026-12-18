//! Exercise automatic GC with a deep stack of live numeric parameters.
use tyle_compiler::compile;
use tyle_vm::{Frame, Slot, Value, Vm};

fn main() {
    println!("params,depth,frame_size,collections,gc_ns,call_ns");
    for count in [0, 96] {
        let params = (0..count)
            .map(|i| format!(", n{i}:i64"))
            .collect::<String>();
        let args = (0..count).map(|i| format!(", n{i}")).collect::<String>();
        let src = format!(
            r#"
        fn walk(depth:i64, s:str{params}) -> str {{
            if depth > 0 {{ return walk(depth - 1, s{args}); }}
            for i in 0..4000 {{
                let parts = "abcdefgh,ijklmnop".split(",");
                let _ = parts.get(0) + parts.get(1);
            }}
            s
        }}"#
        );
        let module = compile(src.as_bytes()).unwrap();
        let mut frames = [Frame::default(); 64];
        let mut slots = vec![Slot::default(); module.slots_for_depth(64).unwrap()];
        let mut times = Vec::new();
        let mut calls = Vec::new();
        let mut steps = 0;
        for i in 0..25 {
            let mut vm = Vm::new(&module, &mut slots, &mut frames);
            vm.runtime.heap.enable_incremental_gc();
            vm.set_auto_gc(true);
            vm.set_profiling(true);
            let s = vm.runtime.heap.text("kept").unwrap();
            let mut input = vec![Value::I64(48), s];
            input.resize(count + 2, Value::I64(7));
            let start = std::time::Instant::now();
            let result = vm.call("walk", &input, 100_000_000);
            let elapsed = start.elapsed();
            assert_eq!(result.unwrap(), s);
            assert_eq!(vm.runtime.heap.as_str(s), Ok("kept"));
            let profile = vm.profile().unwrap();
            steps = profile.collections;
            assert!(steps > 100);
            if i >= 4 {
                calls.push(elapsed.as_nanos());
                times.push(profile.collection_time.as_nanos());
            }
        }
        times.sort_unstable();
        calls.sort_unstable();
        println!(
            "{count},49,{},{steps},{},{}",
            module.frame_size(0).unwrap(),
            times[10],
            calls[10]
        );
    }
}
