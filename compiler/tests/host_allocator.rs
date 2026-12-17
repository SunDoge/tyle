// Keep the allocator counter in a dedicated process. Include the very first
// invocation and the slow paths, not just a pre-warmed scalar workload.
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;
use tyle_vm::*;
#[global_allocator]
static SYSTEM: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn no_global(region: &Region<'_, System>) {
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );
}

#[test]
fn host_memory_only() {
    let m = tyle_compiler::compile(
        br#"
        struct Item { name:str, x:u32 }
        struct Bundle { items:Array<Item>, flag:bool }
        import fn echo(x:str)->str;
        fn load(s:str)->str{
            return match json::decode(Bundle,s){
                Result<Bundle,str>::Ok(b)=>b.items.get(0).name,
                Result<Bundle,str>::Err(e)=>e
            };
        }
        enum Status {Ready,Waiting{count:Option<u8>}}
        fn statuses()->i64{
            let r=try {
                let table=json::decode(Map<str,Status>,"{\"z\":{\"Waiting\":{}},\"a\":\"Ready\"}")?;
                let ordered=table.keys();
                match table.get(ordered.get(0)){
                    Status::Waiting{count:Option<u8>::None}=>1,
                    _=>0,
                }
            };
            return match r{ Result<i64,str>::Ok(n)=>n,_=>0 };
        }
        fn work(x:str)->str{
            let wide=Array<str>(x,x,x,x,x,x);
            let key=wide.get(5).intern();
            let m=Map<atom,str>().put(key,x+"!");
            let a=Array<i64>(1,2,3,4,5,6);
            let _=build::action("compile",m.get(key));
            let _=type_info(Item).fields;
            let _=type_info(Bundle).variants;
            if a.get(5)==6{return echo(m.get(key));}
            return "";
        }
        fn render()->str{let xs=Array<i64>(3,1).sort();return "${json::encode(xs).unwrap_or("")}:${xs.get(0):04x}";}
        fn fail()->i64{let _=build::action("rollback","x");return 1/0;}
    "#,
    )
    .unwrap();
    let limits = Limits {
        objects: 96,
        atoms: 8,
        storage: Storage::Pages(4),
        ..Limits::default()
    };
    let mut slots = vec![Slot::default(); m.slots_for_depth(3).unwrap()];
    let mut frames = [Frame::default(); 3];
    let mut arena = FixedBuffer::<131072>::new();
    for fixed in [true, false] {
        arena.reset();
        let alloc = &arena;
        let region = Region::new(SYSTEM);
        let mut trace = [TraceFrame::default(); 4];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        vm.set_trace_buffer(&mut trace);
        vm.runtime = if fixed {
            Runtime::from_buffer(limits, &alloc).unwrap()
        } else {
            Runtime::new_in(limits, &alloc)
        };
        no_global(&region);
        vm.runtime
            .grant("echo", &[Type::Str], Type::Str, 1, |_, args| Ok(args[0]));
        vm.runtime.allow_actions();
        vm.runtime.enable_recording();
        let region = Region::new(SYSTEM);
        let input = vm
            .runtime
            .heap
            .text(r#"{"flag":true,"items":[{"x":4294967295,"name":"\uD83C\uDF0D\n\""}]}"#)
            .unwrap();
        let invalid = vm
            .runtime
            .heap
            .text(r#"{"items":[{"name":"\uDEAD"}]}"#)
            .unwrap();
        let roots = [input, invalid];
        let start = arena.current_offset();
        let mut retained = Value::Bool(false);
        for _ in 0..12 {
            let rendered = vm.call("render", &[], 5000).unwrap();
            assert_eq!(vm.runtime.heap.as_str(rendered), Ok("[1,3]:0001"));
            assert_eq!(vm.call("statuses", &[], 5000), Ok(Value::I64(1)));
            let name = vm.call("load", &[input], 5000).unwrap();
            assert_eq!(vm.runtime.heap.as_str(name), Ok("🌍\n\""));
            let bad = vm.call("load", &[invalid], 5000).unwrap();
            assert_eq!(
                vm.runtime.heap.as_str(bad),
                Ok("invalid JSON or schema mismatch")
            );
            retained = vm.call("work", &[name], 5000).unwrap();
            assert_eq!(
                vm.call("fail", &[], 500).unwrap_err().trap,
                Trap::DivisionByZero
            );
            assert_eq!(vm.trace().len(), 1);
            vm.runtime.collect(&[input, invalid, retained]);
            assert_eq!(vm.runtime.heap.as_str(retained), Ok("🌍\n\"!"));
        }
        assert!(vm.runtime.heap.reserved() <= arena.current_offset());
        if fixed {
            assert_eq!(start, arena.current_offset());
        }
        assert_eq!(
            vm.runtime.heap.bytes(&[0; 131073]),
            Err(if fixed {
                Trap::HeapLimit
            } else {
                Trap::OutOfMemory
            })
        );
        assert_eq!(vm.runtime.heap.as_str(retained), Ok("🌍\n\"!"));
        vm.runtime.collect(&roots);
        assert_eq!(vm.runtime.heap.as_str(retained), Err(Trap::InvalidHandle));
        no_global(&region);
        assert_eq!(vm.runtime.action_iter().count(), 12);
        assert_eq!(vm.runtime.record_iter().count(), 12);
        no_global(&region);
        // Explicit host inspection materializes owned strings, outside VM calls.
        assert_eq!(vm.runtime.actions().len(), 12);
        assert!(
            vm.runtime
                .actions()
                .iter()
                .all(|a| a.name == "compile" && a.input == "🌍\n\"!")
        );
        assert_eq!(vm.runtime.records().len(), 12);
        assert!(vm.runtime.records()[0].contains("echo"));
    }
    let tiny = &FixedBuffer::<24>::new();
    assert!(matches!(
        Runtime::from_buffer(limits, &tiny),
        Err(Trap::HeapLimit)
    ));
    let mut denied = Runtime::new_in(limits, &tiny);
    assert_eq!(denied.heap.text("x"), Err(Trap::OutOfMemory));
    let separate = &FixedBuffer::<4096>::new();
    let mut rt = Runtime::new_in(limits, &separate);
    let v = rt.heap.text("kept").unwrap();
    assert_eq!(denied.heap.as_str(v), Err(Trap::InvalidHandle));
    assert_eq!(rt.heap.as_str(v), Ok("kept"));
}
