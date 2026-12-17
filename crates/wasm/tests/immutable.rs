use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;

#[test]
fn dynamic_text_data_and_traps() {
    for src in [
        r#"fn f(s:str)->bool{return "pre"+s+"!"=="pre猫!";}"#,
        r#"fn f(s:str)->bool{return "pre!"!="pre"+s+"!";}"#,
        r#"fn f(s:str)->i64{let m=Map<str,i64>().put("a",3).put("a",4).put("猫",5);return m.get(s);}"#,
    ] {
        let m = compile(src.as_bytes()).unwrap();
        assert!(matches!(
            m.functions()[0].code[0].op,
            Op::Native(_, Native::TextCases(_), _)
        ));
        let n = m.slots_for_depth(1).unwrap();
        let mut slots = vec![Slot::default(); n];
        let mut frames = [Frame::default()];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        let program = Program::compile(&m, n, 1).unwrap();
        let mut wasm = program.instantiate(Runtime::default()).unwrap();
        for s in ["", "a", "猫", "aa", "\0"] {
            let arg = vm.runtime.heap.text(s).unwrap();
            let other = wasm.runtime().heap.text(s).unwrap();
            assert_eq!(
                vm.call("f", &[other], 100).unwrap_err().trap,
                Trap::InvalidHandle
            );
            for fuel in 0..40 {
                assert_eq!(
                    vm.call("f", &[arg], fuel),
                    wasm.call("f", &[other], fuel),
                    "{src} {s} {fuel}"
                );
            }
            let got = vm.call("f", &[arg], 100);
            if src.contains("Map") {
                match s {
                    "a" => assert_eq!(got, Ok(Value::I64(4))),
                    "猫" => assert_eq!(got, Ok(Value::I64(5))),
                    _ => assert_eq!(got.unwrap_err().trap, Trap::Bounds),
                }
            } else {
                assert_eq!(
                    got,
                    Ok(Value::Bool(if src.contains("!=") {
                        !s.is_empty()
                    } else {
                        s == "猫"
                    }))
                );
            }
            vm.runtime.collect(&[]);
            assert_eq!(
                vm.call("f", &[arg], 100).unwrap_err().trap,
                Trap::InvalidHandle
            );
        }
    }
}
#[test]
fn never_discard_a_possible_lookup_failure() {
    let m = compile(br#"fn f(s:str)->i64{let unused=Map<str,i64>().put("a",1).get(s);return 42;}"#)
        .unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let arg = vm.runtime.heap.text("missing").unwrap();
    assert_eq!(vm.call("f", &[arg], 100).unwrap_err().trap, Trap::Bounds);
}
#[test]
fn provider_rebinding_and_recording() {
    let m = compile(
        br#"struct P{n:i64}
 fn f()->i64{return match dep::get(P){Result<P,str>::Ok(p)=>p.n,Result<P,str>::Err(_)=>0};}"#,
    )
    .unwrap();
    let types = m.registry();
    let p = types.lookup("P").unwrap();
    let mut slots = [Slot::default(); 64];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for n in [7, 11, 22] {
        let v = vm.runtime.pack(types, p, 0, &[Value::I64(n)]).unwrap();
        vm.runtime.provide(types, v).unwrap();
        for _ in 0..3 {
            assert_eq!(vm.call("f", &[], 200), Ok(Value::I64(n)));
        }
        assert_eq!(vm.call("f", &[], 1).unwrap_err().trap, Trap::OutOfFuel);
        vm.runtime.collect(&[]);
        assert_eq!(vm.call("f", &[], 200), Ok(Value::I64(n)));
    }
    vm.runtime.allow_missing(types, p).unwrap();
    assert_eq!(vm.call("f", &[], 200), Ok(Value::I64(0)));
    vm.runtime.enable_recording();
    for _ in 0..2 {
        assert_eq!(vm.call("f", &[], 200), Ok(Value::I64(0)));
    }
    assert_eq!(vm.runtime.records().len(), 2);
    vm.runtime = Runtime::default();
    assert_eq!(
        vm.call("f", &[], 200).unwrap_err().trap,
        Trap::PermissionDenied
    );
}

#[test]
fn nested_trailing_layout_branches_and_budgets() {
    let m = compile(include_bytes!("../examples/common/layout.tyl")).unwrap();
    let n = m.slots_for_depth(2).unwrap();
    let mut slots = vec![Slot::default(); n];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let program = Program::compile(&m, n, 2).unwrap();
    let mut wasm = program.instantiate(Runtime::default()).unwrap();
    for width in [0, 320, 639, 640, 641, 1200, i64::MIN, i64::MAX] {
        let args = [Value::I64(width)];
        for fuel in 0..60 {
            assert_eq!(
                vm.call("main", &args, fuel),
                wasm.call("main", &args, fuel),
                "{width} {fuel}"
            );
        }
        let expected = if width < 640 {
            width.checked_sub(16).ok_or(Trap::Overflow)
        } else {
            Ok((width - 48) / 2)
        };
        assert_eq!(
            vm.call("main", &args, 100).map_err(|e| e.trap),
            expected.map(Value::I64)
        );
    }
}
