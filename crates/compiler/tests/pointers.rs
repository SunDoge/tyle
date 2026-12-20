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
    let binding = HostPtr::<Box<dyn Draw>>::bind(types, "RustWidget").unwrap();
    assert_eq!(types.width(binding.ty()), 1);
    assert!(HostPtr::<i64>::bind(types, "Draw").is_err());
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.runtime.link(&module), Err(Trap::PermissionDenied));
    binding.grant(
        &mut vm.runtime,
        "RustWidget.draw",
        &[],
        Type::I64,
        1,
        |_, _, _| unreachable!(),
    );
    assert_eq!(vm.runtime.link(&module), Err(Trap::SignatureMismatch));
    binding.grant(
        &mut vm.runtime,
        "RustWidget.draw",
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
    let other = HostPtr::<i64>::bind(types, "RustWidget").unwrap();
    let wrong = other.borrow(&mut vm.runtime.heap, &35).unwrap();
    assert_eq!(
        vm.call("paint", &[wrong], 1000).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    vm.runtime.collect(&[]);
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
fn opaque_aliases_and_gc_roots() {
    let module = compile(
        br#"
        opaque Window;
        opaque Image;
        type Handle = Window;
        fn same(x:Handle,y:Window)->bool {return x == y;}
        fn kind(x:Handle)->bool {return type_of(x) == Window;}
        fn wrap(x:Handle)->Option<Handle> {return Option<Handle>::Some(x);}
        fn image(x:Image)->Image{return x;}
    "#,
    )
    .unwrap();
    let types = module.registry();
    let window = HostPtr::<i64>::bind(types, "Window").unwrap();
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
        "fn f(x:A)->B{x}",
        "fn f()->A{A{}}",
        "fn f(x:A)->i64{x.address}",
        "fn f(x:A)->i64{i64(x)}",
        "fn f()->A{A(42)}",
        "fn f(x:A)->A{x + 1}",
        "fn f(x:A)->i64{*x}",
        "fn f(x:ptr<A>)->ptr<A>{x}",
    ] {
        assert!(
            compile(format!("opaque A;opaque B;{body}").as_bytes()).is_err(),
            "{body}"
        );
    }
}

#[test]
fn ptr_is_an_ordinary_identifier() {
    compile(b"opaque Window; fn id(ptr:Window)->Window { ptr }").unwrap();
}

#[test]
fn opaque_identity_and_contracts() {
    use std::sync::Arc;
    let module = compile(
        br#"
        opaque Window;
        opaque Image;
        fn same(a:Window,b:Window)->bool { a == b }
        fn kind(a:Window)->bool { type_of(a) == Window }
        fn wrap(a:Window)->Option<Window> { Option<Window>::Some(a) }
    "#,
    )
    .unwrap();
    let types = module.registry();
    let window = HostPtr::<i64>::bind(types, "Window").unwrap();
    let image = HostPtr::<i64>::bind(types, "Image").unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let obj = Arc::new(5);
    let a = window.share(&mut vm.runtime.heap, obj.clone()).unwrap();
    let b = window.share(&mut vm.runtime.heap, obj.clone()).unwrap();
    assert_eq!(vm.runtime.heap.live(), 1);
    assert_eq!(Arc::strong_count(&obj), 2);
    assert_eq!(vm.call("same", &[a, b], 100), Ok(Value::Bool(true)));
    assert_eq!(vm.call("kind", &[a], 100), Ok(Value::Bool(true)));
    let c = window.share(&mut vm.runtime.heap, Arc::new(5)).unwrap();
    assert_eq!(vm.call("same", &[a, c], 100), Ok(Value::Bool(false)));
    let heap = &mut vm.runtime.heap;
    assert_ne!(a, image.share(heap, obj.clone()).unwrap());
    assert_eq!(window.borrow(heap, &5), Err(Trap::SignatureMismatch));
    assert_eq!(
        heap.host_object(types, window.ty(), 5),
        Err(Trap::SignatureMismatch)
    );
    assert_eq!(
        HostPtr::<bool>::bind(types, "Window")
            .unwrap()
            .share(heap, Arc::new(true)),
        Err(Trap::SignatureMismatch)
    );
    let wrapper = vm.call("wrap", &[a], 100).unwrap();
    vm.runtime.collect(&[wrapper]);
    let heap = &mut vm.runtime.heap;
    assert_eq!(window.share(heap, obj.clone()), Ok(a));
    window.revoke(heap, b).unwrap();
    assert_eq!(window.get(heap, a), Err(Trap::InvalidHandle));
    let fresh = window.share(heap, obj.clone()).unwrap();
    assert_ne!(fresh, a);
    vm.runtime.collect(&[]);
    assert_eq!(Arc::strong_count(&obj), 1);
    assert_ne!(window.share(&mut vm.runtime.heap, obj).unwrap(), fresh);
}

#[test]
fn opaque_borrow_and_external_keys() {
    let m = compile(b"opaque Window; fn id(w:Window)->Window{w}").unwrap();
    let types = m.registry();
    let ptr = HostPtr::<i64>::bind(types, "Window").unwrap();
    for storage in [Storage::Fixed, Storage::Pages(2)] {
        let mut h = Heap::new(Limits {
            storage,
            objects: 2,
            ..Limits::default()
        });
        let a = ptr.borrow(&mut h, &5).unwrap();
        assert_eq!(ptr.shared(&h, a), Err(Trap::SignatureMismatch));
        assert_eq!(ptr.shared_ref(&h, a), Err(Trap::SignatureMismatch));
        assert_ne!(a, ptr.borrow(&mut h, &5).unwrap());
        let mut h = Heap::new(Limits {
            storage,
            objects: 1,
            ..Limits::default()
        });
        let k = h.host_object(types, ptr.ty(), 42).unwrap();
        assert_eq!(h.host_object(types, ptr.ty(), 42), Ok(k));
        assert_eq!(h.host_object(types, ptr.ty(), 43), Err(Trap::HeapLimit));
        assert_eq!(ptr.get(&h, k), Err(Trap::SignatureMismatch));
    }
}

#[test]
fn opaque_methods_require_grants_and_dispatch_through_interfaces() {
    let module = compile(
        br#"
        impl Window {
            import fn width(self, scale:i64 = 2)->i64;
            fn double(self)->i64 { self.width() }
        }
        opaque Window;
        interface Sized { fn width(self, scale:i64)->i64; }
        fn via(w:Sized)->i64 { w.width(scale: 3) }
        fn run(w:Window)->i64 { w.double() + via(w) }
    "#,
    )
    .unwrap();
    let binding = HostPtr::<i64>::bind(module.registry(), "Window").unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(12).unwrap()];
    let mut frames = [Frame::default(); 12];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.runtime.link(&module), Err(Trap::PermissionDenied));
    binding.grant(
        &mut vm.runtime,
        "Window.width",
        &[Type::I64],
        Type::I64,
        1,
        |v, _, args| {
            let [Value::I64(scale)] = args else {
                return Err(Trap::SignatureMismatch);
            };
            Ok(Value::I64(v * scale))
        },
    );
    vm.runtime.link(&module).unwrap();
    let w = binding.borrow(&mut vm.runtime.heap, &7).unwrap();
    assert_eq!(vm.call("run", &[w], 1000), Ok(Value::I64(35)));
}

#[test]
fn imported_methods_require_immutable_opaque_receivers() {
    for source in [
        "impl W{import fn f(self);} struct W{}",
        "enum W{A} impl W{import fn f(self);}",
        "interface W{import fn f(self);}",
        "opaque W; impl W{import fn f(mut self);}",
        "opaque W; impl W{import fn f(self);fn f(self){}}",
        "opaque W; impl W{import fn f(self){} }",
        "opaque W; impl W{import fn f(self);} fn bad(w:W){w.f(1);}",
    ] {
        assert!(compile(source.as_bytes()).is_err(), "{source}");
    }
}
