use tyle_compiler::compile;
use tyle_vm::*;

trait Draw: Send + Sync {
    fn draw(&self, scale: i64) -> i64;
}
impl Draw for i64 {
    fn draw(&self, scale: i64) -> i64 {
        self * scale
    }
}
impl Draw for bool {
    fn draw(&self, scale: i64) -> i64 {
        i64::from(*self) + scale
    }
}

#[test]
fn dynamic_dispatch_requires_matching_grant_and_live_receiver() {
    let objects: [Box<dyn Draw>; 2] = [Box::new(21i64), Box::new(true)];
    let module = compile(include_bytes!("../../../examples/host_widget.tyl")).unwrap();
    let types = module.registry();
    let binding = HostPtr::<Box<dyn Draw>>::bind(types, "ptr<RustWidget>").unwrap();
    assert_eq!(types.width(binding.ty()), 1);
    assert!(HostPtr::<i64>::bind(types, "RustWidget").is_err());
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.runtime.link(&module), Err(Trap::PermissionDenied));
    binding.grant(
        &mut vm.runtime,
        "host_draw",
        &[],
        Type::I64,
        1,
        |_, _, _| unreachable!(),
    );
    assert_eq!(vm.runtime.link(&module), Err(Trap::SignatureMismatch));
    binding.grant(
        &mut vm.runtime,
        "host_draw",
        &[Type::I64],
        Type::I64,
        10,
        |object, _, args| {
            let [Value::I64(scale)] = args else {
                return Err(Trap::SignatureMismatch);
            };
            Ok(Value::I64(object.draw(*scale)))
        },
    );
    vm.runtime.link(&module).unwrap();
    vm.runtime.enable_recording();
    let other = HostPtr::<i64>::bind(types, "ptr<RustWidget>").unwrap();
    let wrong = other.borrow(&mut vm.runtime.heap, &35).unwrap();
    assert_eq!(
        vm.call("paint", &[wrong], 1000).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    for (object, result) in objects.iter().zip([42, 3]) {
        let value = binding.borrow(&mut vm.runtime.heap, object).unwrap();
        assert!(std::ptr::eq(
            binding.get(&vm.runtime.heap, value).unwrap(),
            object
        ));
        assert!(matches!(
            binding.get(&Heap::default(), value),
            Err(Trap::InvalidHandle)
        ));
        assert_eq!(vm.runtime.heap.host_key(value), Err(Trap::InvalidHandle));
        vm.runtime.collect(&[value]);
        assert_eq!(vm.call("paint", &[value], 1000), Ok(Value::I64(result)));
        binding.revoke(&mut vm.runtime.heap, value).unwrap();
        assert_eq!(
            vm.call("paint", &[value], 1000).unwrap_err().trap,
            Trap::InvalidHandle
        );
        assert_eq!(
            binding.revoke(&mut vm.runtime.heap, value),
            Err(Trap::InvalidHandle)
        );
        vm.runtime.collect(&[]);
        let fresh = binding.borrow(&mut vm.runtime.heap, object).unwrap();
        assert_ne!(fresh, value);
        assert!(matches!(
            binding.get(&vm.runtime.heap, value),
            Err(Trap::InvalidHandle)
        ));
    }
    assert_eq!(
        vm.runtime
            .record_iter()
            .filter(|row| row.contains("handle:"))
            .count(),
        2
    );
}

#[test]
fn typed_pointer_values_and_gc_roots() {
    let module = compile(
        br#"
        opaque Window;
        opaque Image;
        type Handle = ptr<Window>;
        fn same(x:Handle,y:ptr<Window>)->bool {return x == y;}
        fn kind(x:Handle)->bool {return type_of(x) == ptr<Window>;}
        fn wrap(x:Handle)->Option<Handle> {return Option<Handle>::Some(x);}
        fn image(x:ptr<Image>)->ptr<Image>{return x;}
    "#,
    )
    .unwrap();
    let types = module.registry();
    let window = HostPtr::<i64>::bind(types, "ptr<Window>").unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let x = window.borrow(&mut vm.runtime.heap, &5).unwrap();
    let y = window.borrow(&mut vm.runtime.heap, &5).unwrap();
    assert_eq!(vm.call("same", &[x, x], 100), Ok(Value::Bool(true)));
    assert_eq!(vm.call("same", &[x, y], 100), Ok(Value::Bool(false)));
    assert_eq!(vm.call("kind", &[x], 100), Ok(Value::Bool(true)));
    assert_eq!(
        vm.call("image", &[x], 100).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    let wrapped = vm.call("wrap", &[x], 100).unwrap();
    vm.runtime.collect(&[wrapped]);
    assert_eq!(window.get(&vm.runtime.heap, x), Ok(&5));
    assert_eq!(window.get(&vm.runtime.heap, y), Err(Trap::InvalidHandle));
    vm.runtime.collect(&[]);
    assert_eq!(window.get(&vm.runtime.heap, x), Err(Trap::InvalidHandle));
}

#[test]
fn no_script_construction_dereference_or_cast() {
    for body in [
        "fn f(x:ptr<A>)->ptr<B>{return x;}",
        "fn f(x:ptr<A>)->i64{return i64(x);}",
        "fn f()->ptr<A>{return ptr<A>(42);}",
        "fn f(x:ptr<A>)->ptr<A>{return x + 1;}",
        "fn f(x:ptr<A>)->i64{return *x;}",
        "fn f(x:ptr<A>)->i64{return x.address;}",
        "fn f(x:ptr<A,B>)->i64{return 0;}",
        "fn f(x:ptr<Unknown>)->i64{return 0;}",
    ] {
        assert!(
            compile(format!("opaque A;opaque B;{body}").as_bytes()).is_err(),
            "{body}"
        );
    }
}

#[test]
fn verifier_rejects_foreign_pointer_target() {
    let mut other = Registry::new("other", 1);
    let foreign = other.declare("Widget").unwrap();
    other.define(foreign, Kind::Opaque).unwrap();
    let mut types = Registry::new("test", 1);
    let ptr = types.declare("ptr<Widget>").unwrap();
    types.define(ptr, Kind::Ptr(foreign)).unwrap();
    assert_eq!(
        verify_with(types, Box::new([])).unwrap_err().message,
        "invalid pointer target"
    );
}
