use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;

#[test]
fn callback_arguments_and_staged_types_match_across_backends() {
    let source = br#"
        #[pure] fn number<T>(x:T)->type{return T;}
        type Width = number(3.0);
        struct UI { width:Width, compact:bool }
        #[trailing] fn window(width:Width, #[noescape] body:fn(UI,Width)->Width)->Width {
            let ui=UI {width:width,compact:width<640.0};
            return body(ui,16);
        }
        #[pure] fn identity<T>(x:T)->T {return x;}
        fn layout(w:Width)->Width {
            return window(w) |ui, padding| {
                let inner=ui.width-padding;
                match ui.compact {
                    true=>identity(inner),
                    false=>inner/2.0,
                }
            };
        }
    "#;
    let m = compile(source).unwrap();
    assert!(m.function("window").is_none());
    let count = m.slots_for_depth(4).unwrap();
    let mut slots = vec![Slot::default(); count];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let program = Program::compile(&m, count, 4).unwrap();
    let mut wasm = program.instantiate(Runtime::default()).unwrap();
    for (width, expected) in [(320., 304.), (640., 312.), (1200., 592.)] {
        let args = [Value::F64(width)];
        for fuel in 0..64 {
            assert_eq!(
                vm.call("layout", &args, fuel),
                wasm.call("layout", &args, fuel),
                "{width} {fuel}"
            );
        }
        assert_eq!(vm.call("layout", &args, 100), Ok(Value::F64(expected)));
        assert_eq!(wasm.call("layout", &args, 100), Ok(Value::F64(expected)));
    }
    assert_eq!(
        vm.call("layout", &[Value::I64(320)], 100).unwrap_err().trap,
        Trap::SignatureMismatch
    );
}
