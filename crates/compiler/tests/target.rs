use tyle_compiler::{Target, Width, compile, compile_for_target};
use tyle_vm::{Frame, Slot, Trap, Type, Value, Vm};

fn call(target: Target, src: &str) -> Result<Value, Trap> {
    let module = compile_for_target(src.as_bytes(), target).unwrap();
    let mut frames = [Frame::default(); 8];
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    Vm::new(&module, &mut slots, &mut frames)
        .call("main", &[], 1000)
        .map_err(|e| e.trap)
}

#[test]
fn target_resolves_before_type_checking() {
    for pointer in [Width::W32, Width::W64] {
        let t = Target { pointer };
        assert_eq!(
            call(t, "fn main()->type {let n:usize=1usize;type_of(n)}"),
            Ok(Value::Type(t.usize_type()))
        );
        assert_eq!(
            call(t, "fn main()->type {type_of(isize(-1))}"),
            Ok(Value::Type(t.isize_type()))
        );
        assert_eq!(
            call(t, "fn main()->bool {type_of(-1isize)==isize}"),
            Ok(Value::Bool(true))
        );
        assert_eq!(
            compile_for_target(b"fn main()->usize {4294967296usize}", t).is_ok(),
            pointer == Width::W64
        );
        assert_eq!(
            call(t, "fn main()->usize {4294967295usize + 1usize}"),
            if pointer == Width::W32 {
                Err(Trap::Overflow)
            } else {
                Ok(Value::U64(4294967296))
            }
        );
        assert_eq!(
            call(t, "fn main()->isize {-2147483648isize / -1isize}"),
            if pointer == Width::W32 {
                Err(Trap::Overflow)
            } else {
                Ok(Value::I64(2147483648))
            }
        );
    }
}
#[test]
fn host_default_and_spans() {
    assert_eq!(Target::HOST.pointer.bits() as u32, usize::BITS);
    assert_eq!(
        call(Target::HOST, "fn main()->type {usize}"),
        Ok(Value::Type(if usize::BITS == 64 {
            Type::U64
        } else {
            Type::U32
        }))
    );
    let src = "fn main()->usize {4294967296usize}";
    let err = compile_for_target(
        src.as_bytes(),
        Target {
            pointer: Width::W32,
        },
    )
    .err()
    .unwrap();
    assert_eq!(&src[err.span.start..err.span.end], "4294967296usize");
    assert!(compile(b"fn main()->usize {-1usize}").is_err());
    assert!(compile(b"fn main()->isize {1usize}").is_err());
    assert!(compile(b"fn usize() {}").is_err());
    assert!(compile(b"fn main()->bool {type_of(Vec::<usize>())==Vec::<usize>}").is_ok());
}
