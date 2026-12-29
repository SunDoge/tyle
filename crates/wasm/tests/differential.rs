use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;
#[test]
fn parity() {
    for src in [
        include_str!("../../../examples/sum.tyl"),
        "struct S{} impl S{fn a(self){}}fn main()->bool{type_info(S).methods.len()>2}",
        "fn main()->bool{let a=Vec::<i64>(1,2);a.content_eq(Vec::<i64>(1,2)) && a.get(2).is_none()}",
        include_str!("../../../examples/refs.tyl"),
        "struct S{a:i64,b:i64}fn bump(p:&mut S){p.a+=1;}fn main()->i64{let mut s=S{a:40,b:0};bump(&mut s);let mut v=s;v.b=1;v.a+v.b}",
        "struct P{x:i64}struct S{p:P}fn main()->i64{let mut s=S{p:P{x:0}};s.p=P{x:42};s.p.x}",
        "struct Pair{x:i64,y:i64} fn main()->i64{let p=Pair{x:1,y:2};let x=40;let q=Pair{x,..p};q.x+q.y}",
        include_str!("../../../examples/branches.tyl"),
        "fn main()->i64{let x=if true {42}else{1/0};x}",
        "fn f(a:i64,b:i64)->i64{a*10+b} fn main()->i64{f(b:2,a:4)}",
        r#"#[pure] fn valid(x:i64)->bool{0<x} struct S{#[json(default=1,validate=valid)] x:i64} fn main()->bool{json::decode(Vec::<S>,"[{},{}]").is_ok()}"#,
        r#"fn main()->bool{let x=Vec::<i64>(3,1).sort();"${x[0]:02x}"=="01"}"#,
        include_str!("../../../examples/numbers.tyl"),
        include_str!("../../../examples/pure.tyl"),
        include_str!("../../../examples/iterators.tyl"),
        include_str!("../../../examples/iterator.tyl"),
        include_str!("../../../examples/loops.tyl"),
        include_str!("../../../examples/search.tyl"),
        "fn main()->i64{let x=loop{break 1/0;};x}",
        "fn main()->i64{loop{}}",
        include_str!("../../../examples/gui.tyl"),
        include_str!("../../../examples/closures.tyl"),
        "fn main()->i64{return (0..10).filter(|x| x<5).map(|x|x*x).fold(1,|a,x|a+x);}",
        "fn main()->i64{let mut n=0;for i in 1..=10{if i==2{continue;}if i==6{break;}n=n+i;}return n;}",
        "fn main()->i64{return (1..=10).rev().sum();}",
        "fn main()->i64{let mut s=0; for i in 0..12 {s=s+i;}return s;}",
        "fn main()->i64{let mut s=0;for (k,v) in Map::<i64,i64>().put(2,3){s=s+k*v;}return s;}",
        include_str!("../../../examples/types.tyl"),
        include_str!("../../../examples/build.tyl"),
        include_str!("../../../examples/json.tyl"),
        include_str!("../../../examples/containers.tyl"),
        "fn main()->i64{return fact(10);}fn fact(n:i64)->i64{if n<2{return 1;}return n*fact(n-1);}",
        "fn main()->i64{return main();}",
        "fn main()->i64{return 1/0;}",
        "fn main()->i64{return -9223372036854775808/-1;}",
        "fn main()->i64{return 9223372036854775807*2;}",
        "fn main()->i64{return 9223372036854775807+1;}",
        "fn main()->i64{return -9223372036854775808-1;}",
        "fn main()->i64{return --9223372036854775808;}",
        "fn main()->bool{return \"你好\"+\"!\"==\"你好!\";}",
    ] {
        let m = compile(src.as_bytes()).unwrap();
        let n = m.slots_for_depth(16).unwrap();
        let prog = Program::compile(&m, n, 16).unwrap();
        let mut wasm = prog.instantiate(Runtime::default()).unwrap();
        let mut slots = vec![Slot::default(); n];
        let mut frames = [Frame::default(); 16];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        for fuel in (0..120).chain([1000, 100000]) {
            let expected = vm.call("main", &[], fuel);
            assert_eq!(wasm.call("main", &[], fuel), expected, "{src} fuel={fuel}");
            vm.runtime.collect(&[]);
            wasm.runtime().collect(&[]);
        }
    }
}

#[test]
fn links_records_actions_and_absence() {
    let m = compile(include_bytes!("../../../examples/rule.tyl")).unwrap();
    let n = m.slots_for_depth(8).unwrap();
    let p = Program::compile(&m, n, 8).unwrap();
    assert!(p.instantiate(Runtime::default()).is_err());
    for present in [true, false] {
        let setup = || {
            let mut rt = Runtime::default();
            let types = m.registry();
            let t = types.lookup("CppInfo").unwrap();
            if present {
                let root = rt.heap.text("sdk").unwrap();
                let provider = rt.pack(types, t, 0, &[root]).unwrap();
                rt.provide(types, provider).unwrap();
            } else {
                rt.allow_missing(types, t).unwrap();
            }
            rt.allow_actions();
            rt.enable_recording();
            rt
        };
        let mut wasm = p.instantiate(setup()).unwrap();
        let mut slots = vec![Slot::default(); n];
        let mut frames = [Frame::default(); 8];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        vm.runtime = setup();
        for fuel in 0..100 {
            let result = vm.call("main", &[], fuel);
            assert_eq!(wasm.call("main", &[], fuel), result, "fuel={fuel}");
            assert_eq!(wasm.runtime().actions(), vm.runtime.actions());
            assert_eq!(wasm.runtime().records(), vm.runtime.records());
            vm.runtime.collect(&[]);
            wasm.runtime().collect(&[]);
        }
        assert_eq!(vm.call("main", &[], 200), Ok(Value::Bool(present)));
        assert_eq!(vm.runtime.actions().is_empty(), !present);
    }
}

#[test]
fn typed_import_precharge_and_signature() {
    let m =
        compile(b"import fn increment(x:i64)->i64;fn main()->i64{return increment(41);}").unwrap();
    let n = m.slots_for_depth(4).unwrap();
    let program = Program::compile(&m, n, 4).unwrap();
    let mut bad = Runtime::default();
    bad.grant("increment", &[Type::Bool], Type::I64, 7, |_, _| {
        Ok(Value::I64(42))
    });
    assert_eq!(bad.link(&m), Err(Trap::SignatureMismatch));
    let setup = || {
        let mut rt = Runtime::default();
        rt.grant("increment", &[Type::I64], Type::I64, 7, |_, args| {
            let Value::I64(x) = args[0] else {
                return Err(Trap::HostError);
            };
            Ok(Value::I64(x + 1))
        });
        rt.enable_recording();
        rt
    };
    let mut slots = vec![Slot::default(); n];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime = setup();
    let mut wasm = program.instantiate(setup()).unwrap();
    for fuel in 0..15 {
        let result = vm.call("main", &[], fuel);
        assert_eq!(wasm.call("main", &[], fuel), result);
        if fuel < 12 {
            assert_eq!(result.unwrap_err().trap, Trap::OutOfFuel)
        } else {
            assert_eq!(result, Ok(Value::I64(42)))
        }
    }
    assert_eq!(wasm.runtime().records(), vm.runtime.records());
}
#[test]
fn aggregate_abi_and_resource_limits() {
    let m=compile(b"struct Node{n:i64}enum Data{A(Node),B}fn make()->Data{return Data::A(Node{n:9});}fn take(d:Data)->i64{return match d{Data::A(v)=>v.n,Data::B=>0};}").unwrap();
    for capacity in [1, m.slots_for_depth(1).unwrap()] {
        let p = Program::compile(&m, capacity, 1).unwrap();
        let setup = || {
            Runtime::new(Limits {
                objects: 1,
                storage: Storage::Fixed,
                ..Limits::default()
            })
        };
        let mut wasm = p.instantiate(setup()).unwrap();
        let mut slots = vec![Slot::default(); capacity];
        let mut frames = [Frame::default()];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        vm.runtime = setup();
        if capacity == 1 {
            assert_eq!(vm.call("make", &[], 100), wasm.call("make", &[], 100));
            assert_eq!(vm.call("make", &[], 100).unwrap_err().trap, Trap::SlotLimit);
            continue;
        }
        let a = vm.call("make", &[], 100).unwrap();
        let b = wasm.call("make", &[], 100).unwrap();
        assert_eq!(vm.call("take", &[a], 100), Ok(Value::I64(9)));
        assert_eq!(wasm.call("take", &[b], 100), Ok(Value::I64(9)));
        assert_eq!(
            vm.call("take", &[b], 100).unwrap_err().trap,
            Trap::InvalidHandle
        );
        assert_eq!(vm.call("make", &[], 100), wasm.call("make", &[], 100));
        assert_eq!(vm.call("make", &[], 100).unwrap_err().trap, Trap::HeapLimit);
    }
}

#[test]
fn runtime_reductions_preserve_budget_and_traps() {
    let src = br#"
        fn ints(start:i64,bound:i64,step:i64,seed:i64)->i64{
            let mut i=start; let mut sum=seed;
            while i<bound {sum=i+sum; i=step+i;}
            return sum;
        }
        fn floats(start:f64,bound:f64,step:f64,seed:f64)->f64{
            let mut i=start; let mut sum=seed;
            while i<bound {sum=sum+i; i=i+step;}
            return sum;
        }
        fn changing(n:i64)->i64{
            let mut i=1;let mut s=2;
            while i<n {s=s+i; i=i+s;}
            return s;
        }
    "#;
    let m = compile(src).unwrap();
    let n = m.slots_for_depth(1).unwrap();
    let p = Program::compile(&m, n, 1).unwrap();
    let mut wasm = p.instantiate(Runtime::default()).unwrap();
    let mut slots = vec![Slot::default(); n];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut compare = |name: &str, args: &[Value]| {
        for fuel in (0..125).chain([10000]) {
            let expected = wasm.call(name, args, fuel);
            let got = vm.call(name, args, fuel);
            match (expected, got) {
                (Ok(Value::F64(a)), Ok(Value::F64(b))) => assert_eq!(a.to_bits(), b.to_bits()),
                _ => assert_eq!(expected, got, "{name} {args:?} fuel {fuel}"),
            }
        }
    };
    for values in [
        [0, 10, 1, 3],
        [-7, 13, 2, 1],
        [2, 0, 3, 1],
        [1, 12, 0, 0],
        [1, 9, 1, i64::MAX - 9],
        [i64::MAX - 1, i64::MAX, 2, 0],
        [0, 1000, 1, 0],
    ] {
        compare("ints", &values.map(Value::I64));
    }
    for values in [
        [0.25, 10., 1., 0.125],
        [-1.5, 1.5, 0.125, 0.],
        [-0., 2., 0., -0.],
        [0., 1., f64::NAN, 0.],
        [0., 10., 1., f64::NAN],
    ] {
        compare("floats", &values.map(Value::F64));
    }
    compare("changing", &[Value::I64(100)]);
}

#[test]
fn guarded_projections_preserve_all_fuel_boundaries() {
    let m = compile(
        br#"
    fn a(n:i64,bound:i64,k:i64)->i64{
        return (0..n).filter(|x| x<bound).map(|x| x*k).sum();
    }
    fn b(n:i64,bound:i64,k:i64)->i64{
        return (-3..n).filter(|x| bound<x).map(|x| x+2).sum();
    }
    fn c(n:i64,bound:i64,k:i64)->i64{
        return (0..n).filter(|i| i!=3).map(|x| x*x).sum();
    }
    fn d(n:i64,bound:i64,k:i64)->i64{
        return (0..n).filter(|x| x==bound).sum();
    }
    fn e(n:i64,bound:i64,k:i64)->i64{
        return (0..n).map(|x| x-k).sum();
    }
    "#,
    )
    .unwrap();
    let n = m.slots_for_depth(1).unwrap();
    let p = Program::compile(&m, n, 1).unwrap();
    let mut wasm = p.instantiate(Runtime::default()).unwrap();
    let mut slots = vec![Slot::default(); n];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for name in ["a", "b", "c", "d", "e"] {
        for args in [
            [13, 5, 2],
            [11, 10, i64::MAX],
            [9, -1, i64::MIN],
            [7, 0, 3],
            [0, 5, 0],
        ] {
            let args = args.map(Value::I64);
            for fuel in 0..220 {
                assert_eq!(
                    vm.call(name, &args, fuel),
                    wasm.call(name, &args, fuel),
                    "{name} {args:?} {fuel}"
                );
            }
        }
    }
}

#[test]
fn deferred_callbacks_and_fuel_boundaries() {
    use std::sync::{Arc, Mutex};
    let m = Arc::new(compile(include_bytes!("../../../examples/defer.tyl")).unwrap());
    let setup = || {
        let mut rt = Runtime::default();
        let events = Arc::new(Mutex::new(vec![]));
        let log = events.clone();
        let owner = m.clone();
        let void = m.registry().lookup("void").unwrap();
        rt.grant("release", &[Type::I64], void, 5, move |h, a| {
            log.lock().unwrap().push(a[0]);
            h.pack(owner.registry(), void, 0, &[])
        });
        (rt, events)
    };
    let n = m.slots_for_depth(8).unwrap();
    let program = Program::compile(&m, n, 8).unwrap();
    let (rt, a) = setup();
    let mut wasm = program.instantiate(rt).unwrap();
    let (rt, b) = setup();
    let mut slots = vec![Slot::default(); n];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::with_runtime(&m, &mut slots, &mut frames, rt);
    // Wasmi has no in-call GC. Start each fuel comparison with both heaps clean.
    for fuel in 0..80 {
        vm.runtime.collect(&[]);
        wasm.runtime().collect(&[]);
        assert_eq!(
            vm.call("main", &[], fuel),
            wasm.call("main", &[], fuel),
            "fuel {fuel}"
        );
        assert_eq!(
            std::mem::take(&mut *a.lock().unwrap()),
            std::mem::take(&mut *b.lock().unwrap()),
            "fuel {fuel}"
        );
    }
}

#[test]
fn fused_arithmetic_and_map_reads_match_wasm_at_every_fuel_boundary() {
    use Value::{F64 as F, I64 as I};
    for (src, args) in [
        (
            "fn run(n:i64,x:i64,y:i64)->i64{(x+n)*3-x*2+y}",
            [I(1), I(i64::MAX / 2), I(42)],
        ),
        (
            "fn run(n:i64,x:i64,y:i64)->i64{let c=Ref(x);c.set(n+y);(c.get()+x)*3-y*2}",
            [I(7), I(2), I(11)],
        ),
        (
            "struct P{x:i64,y:i64} fn run(n:i64,x:i64,y:i64)->i64{let c=Ref(P{x:x,y:y});c.set(P{x:y,y:n});let p=c.get();p.x+p.y}",
            [I(7), I(2), I(11)],
        ),
        (
            include_str!("../../../experiments/jit/workloads/affine.tyl"),
            [I(9), F(-0.25), F(1.125)],
        ),
        (
            include_str!("../../../experiments/jit/workloads/branch.tyl"),
            [I(13), I(13), I(127)],
        ),
        (
            include_str!("../../../experiments/jit/workloads/branch.tyl"),
            [I(7), I(i64::MAX / 4), I(i64::MAX)],
        ),
        (
            include_str!("../../../experiments/jit/workloads/mixed.tyl"),
            [I(9), I(-42), I(127)],
        ),
        (
            include_str!("../../../experiments/jit/workloads/calls.tyl"),
            [I(7), I(i64::MAX - 4), I(1)],
        ),
        (
            "fn run(n:i64,x:i64,y:i64)->i64{let d=Map::<i64,i64>().put(x,y);let mut a=0;let mut i=0;while i<n{a=a+d[i&x];i=i+1;}a}",
            [I(4), I(0), I(42)],
        ),
        (
            "fn run(n:i64,x:i64,y:i64)->i64{Map::<i64,i64>().put(x,y)[n]}",
            [I(1), I(0), I(42)],
        ),
    ] {
        let m = compile(src.as_bytes()).unwrap().compact_ir();
        let n = m.slots_for_depth(2).unwrap();
        let p = Program::compile(&m, n, 2).unwrap();
        let mut wasm = p.instantiate(Runtime::default()).unwrap();
        let mut slots = vec![Slot::default(); n];
        let mut frames = [Frame::default(); 2];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        for fuel in 0..220 {
            assert_eq!(
                vm.call("run", &args, fuel),
                wasm.call("run", &args, fuel),
                "{src} fuel={fuel}"
            );
            vm.runtime.collect(&[]);
            wasm.runtime().collect(&[]);
        }
    }
}
