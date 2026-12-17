use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;

const SRC: &[u8] = b"import fn add(n:i64)->i64;
    fn constant()->i64{return add(41);}
    fn dynamic(x:i64)->i64{return add(x);}";
fn setup(counter: Arc<AtomicUsize>) -> Runtime<'static> {
    let mut rt = Runtime::default();
    rt.grant("add", &[Type::I64], Type::I64, 5, move |_, a| {
        counter.fetch_add(1, Ordering::Relaxed);
        let Value::I64(n) = a[0] else {
            return Err(Trap::SignatureMismatch);
        };
        Ok(Value::I64(n.checked_add(1).ok_or(Trap::Overflow)?))
    });
    rt
}
#[test]
fn dispatch_checks_rebinding_and_side_effects() {
    let m = compile(SRC).unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let counter = Arc::new(AtomicUsize::new(0));
    vm.runtime = setup(counter.clone());
    for _ in 0..12 {
        assert_eq!(vm.call("constant", &[], 100), Ok(Value::I64(42)));
    }
    assert_eq!(counter.load(Ordering::Relaxed), 12);
    assert_eq!(
        vm.call("dynamic", &[Value::Bool(true)], 100)
            .unwrap_err()
            .trap,
        Trap::SignatureMismatch
    );
    vm.runtime
        .grant("add", &[Type::I64], Type::I64, 200, |_, _| {
            Ok(Value::I64(0))
        });
    assert_eq!(
        vm.call("constant", &[], 100).unwrap_err().trap,
        Trap::OutOfFuel
    );
    assert_eq!(vm.call("constant", &[], 300), Ok(Value::I64(0)));
    vm.runtime.grant("add", &[Type::I64], Type::I64, 1, |_, _| {
        Ok(Value::Bool(true))
    });
    assert_eq!(
        vm.call("constant", &[], 300).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    vm.runtime
        .grant("add", &[Type::Bool], Type::I64, 1, |_, _| Ok(Value::I64(1)));
    assert_eq!(
        vm.call("constant", &[], 300).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    vm.runtime = setup(counter);
    vm.call("constant", &[], 100).unwrap();
    vm.runtime.enable_recording();
    vm.call("constant", &[], 100).unwrap();
    assert_eq!(vm.runtime.records().len(), 1);
    vm.runtime = Runtime::default();
    assert_eq!(
        vm.call("constant", &[], 300).unwrap_err().trap,
        Trap::PermissionDenied
    );
}
#[test]
fn forwarded_calls_match_wasm_at_each_boundary() {
    let m = compile(SRC).unwrap();
    for (depth, size) in [(1, 32), (4, 2), (4, 32)] {
        let mut slots = vec![Slot::default(); size];
        let mut frames = vec![Frame::default(); depth];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        let p = Program::compile(&m, size, depth).unwrap();
        let a = Arc::new(AtomicUsize::new(0));
        let b = Arc::new(AtomicUsize::new(0));
        vm.runtime = setup(a.clone());
        let mut wasm = p.instantiate(setup(b.clone())).unwrap();
        for (name, args) in [
            ("constant", &[][..]),
            ("dynamic", &[Value::I64(4)]),
            ("dynamic", &[Value::I64(i64::MAX)]),
        ] {
            for fuel in (0..16).rev() {
                assert_eq!(
                    vm.call(name, args, fuel),
                    wasm.call(name, args, fuel),
                    "{name} {fuel} {depth} {size}"
                );
                assert_eq!(a.load(Ordering::Relaxed), b.load(Ordering::Relaxed));
            }
        }
    }
}

#[test]
fn forwarded_return_checks_foreign_handles() {
    let m = compile(SRC).unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let foreign = Runtime::default().heap.text("foreign").unwrap();
    let mut first = true;
    vm.runtime
        .grant("add", &[Type::I64], Type::I64, 1, move |_, _| {
            if std::mem::take(&mut first) {
                Ok(Value::I64(42))
            } else {
                Ok(foreign)
            }
        });
    assert_eq!(vm.call("constant", &[], 100), Ok(Value::I64(42)));
    assert_eq!(
        vm.call("constant", &[], 100).unwrap_err().trap,
        Trap::InvalidHandle
    );
}
