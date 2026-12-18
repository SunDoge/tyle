use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn exhausted_allocator_preserves_published_values_and_vm_state() {
    let m = compile(br#"fn join(x:str)->str{return x+x;}fn id(x:str)->str{return x;}"#).unwrap();
    let memory = &FixedBuffer::<2048>::new();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime = Runtime::new_in(
        Limits {
            storage: Storage::Pages(2),
            ..Limits::default()
        },
        &memory,
    );
    let big = vm.runtime.heap.text(&"a".repeat(1024)).unwrap();
    assert_eq!(
        vm.call("join", &[big], 4096).unwrap_err().trap,
        Trap::OutOfMemory
    );
    assert_eq!(vm.call("id", &[big], 4096), Ok(big));
    vm.runtime.collect(&[]);
    let small = vm.runtime.heap.text("s").unwrap();
    let result = vm.call("join", &[small], 20).unwrap();
    assert_eq!(vm.runtime.heap.as_str(result), Ok("ss"));
    assert_eq!(vm.runtime.heap.as_str(big), Err(Trap::InvalidHandle));
}

#[test]
fn json_schema_handles_escaping_nesting_and_collection() {
    let m = compile(
        br#"
        struct Inner { a:u64, b:str }
        struct Data { first:Inner, list:Array<Array<str>>, number:f32 }
        fn parse(s:str)->str{
            return match json::decode(Data,s){
                Result<Data,str>::Ok(v)=>v.first.b+v.list.get(0).get(1),
                Result<Data,str>::Err(_)=>"bad"
            };
        }
        fn floats(s:str)->bool{
            return match json::decode(f32,s){
                Result<f32,str>::Ok(_)=>true, Result<f32,str>::Err(_)=>false
            };
        }
        fn words(s:str)->Array<str>{
            return match json::decode(Array<str>,s){
                Result<Array<str>,str>::Ok(v)=>v, Result<Array<str>,str>::Err(_)=>Array<str>()
            };
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(1).unwrap()];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime = Runtime::new(Limits {
        storage: Storage::Pages(1),
        ..Limits::default()
    });
    for (s, want) in [
        (
            r#"{"list":[["]","a,b"]],"number":-1.5e+2,"first":{"\u0062":"🌍\n","a":18446744073709551615}}"#,
            "🌍\na,b",
        ),
        (
            r#"{"list":[["a","b"]],"number":1,"first":{"a":1,"a":2}}"#,
            "bad",
        ),
        (
            r#"{"list":[["a","b"]],"number":1,"first":{"a":1,"b":"\ud800"}}"#,
            "bad",
        ),
        (
            r#"{"list":[["a","b"]],"number":1,"first":{"a":1,"b":"ok"}}!"#,
            "bad",
        ),
    ] {
        let input = vm.runtime.heap.text(s).unwrap();
        let got = vm.call("parse", &[input], 10000).unwrap();
        vm.runtime.collect(&[got]);
        assert_eq!(vm.runtime.heap.as_str(got), Ok(want));
    }
    for s in [
        "-0", "-0.01", "1.25E+1", "1e-34", "0.0", "1e100", "null", "01", "1.", "-.2", "1.2e",
        "1e+", "1 2", "NaN", "+1", "",
    ] {
        let input = vm.runtime.heap.text(s).unwrap();
        let ok = serde_json::from_str::<f32>(s).is_ok_and(f32::is_finite);
        assert_eq!(
            vm.call("floats", &[input], 1000),
            Ok(Value::Bool(ok)),
            "{s}"
        );
    }
    let words = ["a".repeat(250), "b".repeat(800), "🦀\n\r\t\u{0}".to_owned()];
    let input = vm
        .runtime
        .heap
        .text(&serde_json::to_string(&words).unwrap())
        .unwrap();
    let got = vm.call("words", &[input], 10000).unwrap();
    vm.runtime.collect(&[got]);
    let values = vm.runtime.heap.values(got).unwrap();
    assert_eq!(values.len(), words.len());
    for (&v, s) in values.iter().zip(&words) {
        assert_eq!(vm.runtime.heap.as_str(v), Ok(s.as_str()));
    }
}

#[test]
fn tiny_or_overflowing_pools_fail_cleanly() {
    let buffer = &FixedBuffer::<4096>::new();
    let too_many = Limits {
        objects: usize::MAX,
        bytes: usize::MAX,
        ..Limits::default()
    };
    assert!(matches!(
        Runtime::from_buffer(too_many, &buffer),
        Err(Trap::HeapLimit)
    ));
    assert_eq!(buffer.current_offset(), 0);
    for page in [0, usize::MAX] {
        let mut h = Heap::new_in(
            Limits {
                storage: Storage::Pages(page),
                ..Limits::default()
            },
            &buffer,
        );
        assert_eq!(h.text("x"), Err(Trap::HeapLimit));
    }
}

#[test]
fn geometric_growth_respects_byte_and_object_limits() {
    let mut runtime = Runtime::new(Limits {
        bytes: 4096,
        objects: 256,
        storage: Storage::Pages(2),
        ..Limits::default()
    });
    let first = runtime.heap.text("original").unwrap();
    let mut accepted = 1;
    let payload = "x".repeat(127);
    while let Ok(value) = runtime.heap.text(&payload) {
        accepted += 1;
        assert!(runtime.heap.reserved() <= 4096);
        assert_eq!(runtime.heap.as_str(value), Ok(payload.as_str()));
    }
    assert!((4..256).contains(&accepted));
    assert_eq!(runtime.heap.text(&payload), Err(Trap::HeapLimit));
    assert!(runtime.heap.reserved() <= 4096);
    runtime.collect(&[first]);
    assert_eq!(runtime.heap.as_str(first), Ok("original"));
    assert!(runtime.heap.text("reuse").is_ok());
    assert!(runtime.heap.reserved() <= 4096);

    let mut objects = Heap::new(Limits {
        objects: 11,
        storage: Storage::Pages(2),
        ..Limits::default()
    });
    for _ in 0..11 {
        objects.text("").unwrap();
    }
    assert_eq!(objects.text(""), Err(Trap::HeapLimit));
}

#[test]
fn small_pages_do_not_require_one_reservation_per_page() {
    let module = compile(b"fn main() -> i64 { (0..1024).map(|i| i+1).collect().len() }").unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let runtime = Runtime::new(Limits {
        storage: Storage::Pages(2),
        ..Limits::default()
    });
    let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, runtime);
    vm.set_profiling(true);
    assert_eq!(vm.call("main", &[], 100_000), Ok(Value::I64(1024)));
    assert!(vm.profile().unwrap().heap_growths < 100);
    assert!(vm.runtime.heap.reserved() <= Limits::default().bytes);
}

#[test]
fn repeated_empty_arrays_share_storage_without_surviving_collection() {
    let module = compile(
        br#"
        fn strings()->Array<str> { Array<str>() }
        fn numbers()->Array<i64> { Array<i64>() }
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let strings = vm.call("strings", &[], 100).unwrap();
    let numbers = vm.call("numbers", &[], 100).unwrap();
    for _ in 0..64 {
        assert_eq!(vm.call("strings", &[], 100), Ok(strings));
        assert_eq!(vm.call("numbers", &[], 100), Ok(numbers));
    }
    assert_ne!(strings.ty(), numbers.ty());
    assert!(vm.runtime.heap.values(strings).unwrap().is_empty());
    vm.runtime.collect(&[numbers]);
    assert_eq!(vm.runtime.heap.values(strings), Err(Trap::InvalidHandle));
    assert!(vm.runtime.heap.values(numbers).unwrap().is_empty());
    let fresh = vm.call("strings", &[], 100).unwrap();
    assert_ne!(strings, fresh);
    assert!(vm.runtime.heap.values(fresh).unwrap().is_empty());
}

#[test]
fn bytecode_literals_reuse_storage_without_retaining_it_after_collection() {
    let module = compile(br#"fn alpha()->str{"alpha"} fn beta()->str{"beta"}"#).unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let alpha = vm.call("alpha", &[], 100).unwrap();
    let beta = vm.call("beta", &[], 100).unwrap();
    for _ in 0..64 {
        assert_eq!(vm.call("alpha", &[], 100), Ok(alpha));
        assert_eq!(vm.call("beta", &[], 100), Ok(beta));
    }
    assert_eq!(vm.runtime.heap.as_str(alpha), Ok("alpha"));
    assert_eq!(vm.runtime.heap.as_str(beta), Ok("beta"));
    assert_eq!(vm.call("alpha", &[], 1).unwrap_err().trap, Trap::OutOfFuel);
    vm.runtime.collect(&[]);
    assert_eq!(vm.runtime.heap.as_str(alpha), Err(Trap::InvalidHandle));
    let fresh = vm.call("alpha", &[], 100).unwrap();
    assert_ne!(fresh, alpha);
    assert_eq!(vm.runtime.heap.as_str(fresh), Ok("alpha"));
}
