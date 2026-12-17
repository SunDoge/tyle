use tyle_vm::*;
#[test]
fn trace_before_cleanup_and_reuse() {
    let src = "fn main()->i64{f(3)} fn f(x:i64)->i64{if x<1{return 1/0;} f(x-1)} fn ok()->i64{1}";
    let m = tyle_compiler::compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut trace = [TraceFrame::default(); 3];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.set_trace_buffer(&mut trace);
    for task in [false, true] {
        let e = if task {
            let mut t = vm.task("main", &[], 1000);
            loop {
                if let Some(Err(e)) = t.resume(2) {
                    break e;
                }
            }
        } else {
            vm.call("main", &[], 1000).unwrap_err()
        };
        assert_eq!(e.trap, Trap::DivisionByZero);
        assert_eq!(vm.trace().len(), 3);
        assert_eq!(vm.trace()[0].span, e.span);
        assert_eq!(vm.trace()[1].span.start, src.find("f(x-1)").unwrap());
        assert!(vm.trace_truncated());
        assert_eq!(vm.call("ok", &[], 10), Ok(Value::I64(1)));
        assert!(vm.trace().is_empty());
        assert!(!vm.trace_truncated());
    }
}
