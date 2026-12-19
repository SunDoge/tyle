use tyle_compiler::compile;
use tyle_vm::*;

fn single_frame(src: &str, args: &[Value]) -> Result<Value, Trap> {
    let module = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); module.frame_size(0).unwrap()];
    Vm::new(&module, &mut slots, &mut [Frame::default()])
        .call("run", args, 2_000_000)
        .map_err(|e| e.trap)
}

#[test]
fn deep_sum_with_one_frame() {
    assert_eq!(
        single_frame(
            "fn run(n:i64, acc:i64)->i64 {
        if n < 1 { return acc; }
        run(n-1, acc+n)
    }",
            &[Value::I64(100_000), Value::I64(0)]
        ),
        Ok(Value::I64(5_000_050_000))
    );
}

#[test]
fn parallel_arguments_and_multiple_sites() {
    let src = "fn run(n:i64, a:i64, b:i64, c:i64)->i64 {
        if n == 0 { return a*100+b*10+c; }
        if n == 1 { return run(0,b,a,a); }
        return run(n-1,b,c,a);
    }";
    assert_eq!(
        single_frame(src, &[2, 1, 2, 3].map(Value::I64)),
        Ok(Value::I64(322))
    );
}

#[test]
fn wide_parameter_swap() {
    let src = "struct Pair { x:i64, y:i64 }
    fn run(n:i64, a:Pair, b:Pair)->i64 {
        if n == 0 { return a.x*10+b.y; }
        return run(n-1,b,a);
    }
    fn main()->i64 { run(999, .{x:1,y:2}, .{x:3,y:4}) }";
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(2).unwrap()];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 100_000), Ok(Value::I64(32)));
}

#[test]
fn fuel_limits_void_and_value_recursion_and_vm_is_reusable() {
    let m = compile(b"fn spin(){spin();} fn again()->i64{return again();} fn id(x:i64)->i64{x}")
        .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(1).unwrap()];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for name in ["spin", "again"] {
        assert_eq!(vm.call(name, &[], 100).unwrap_err().trap, Trap::OutOfFuel);
        assert_eq!(vm.call("id", &[Value::I64(7)], 1), Ok(Value::I64(7)));
    }
}

#[test]
fn non_tail_and_mutual_recursion_keep_their_frames() {
    for src in [
        "fn run()->i64{return run()+1;}",
        "fn run()->i64{return next();} fn next()->i64{return run();}",
    ] {
        assert_eq!(single_frame(src, &[]), Err(Trap::StackLimit));
    }
}

#[test]
fn swapped_roots_survive_collection_and_slicing() {
    let m = compile(
        br#"
        fn run(n:i64, a:str, b:str)->bool {
            if n==0 { return a=="RIGHT" && b=="LEFT"; }
            let _="temp ${n}";
            run(n-1, b, a)
        }
        fn main()->bool { run(999, "left".to_uppercase(), "right".to_uppercase()) }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(2).unwrap()];
    let mut frames = [Frame::default(); 2];
    let runtime = Runtime::new(Limits {
        objects: 48,
        ..Limits::default()
    });
    let mut vm = Vm::with_runtime(&m, &mut slots, &mut frames, runtime);
    let mut task = vm.task("main", &[], 10_000_000);
    loop {
        match task.resume(3).unwrap().unwrap() {
            Step::TimeSliceExpired => continue,
            Step::Returned(Value::Bool(true)) => break,
            other => panic!("{other:?}"),
        }
    }
}
