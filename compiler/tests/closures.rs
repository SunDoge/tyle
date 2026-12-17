use tyle_compiler::compile;
use tyle_vm::*;
fn run(src: &str) -> i64 {
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(32).unwrap()];
    let mut frames = [Frame::default(); 32];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let Value::I64(n) = vm.call("main", &[], 10000).unwrap() else {
        panic!()
    };
    n
}
#[test]
fn snapshots_aliases_and_multiple_sites() {
    assert_eq!(
        run(r#"
 fn make(x:i64)->fn(i64)->i64{return [x] |y| x+y;}
 fn apply(f:fn(i64)->i64, x:i64)->i64{return f(x);}
 fn main()->i64{
   let mut n=10;
   let first=[n] || n;
   let second=[v=n+1] || {return v;};
   n=99;
   return apply(make(first()),second()) + make(1)(20);
 }"#),
        42
    );
}
#[test]
fn reject_implicit_capture_and_alias_mutation() {
    for body in [
        "[] || x",
        "[x,x] || x",
        "[x] || {x=1;return x;}",
        "[x] |x| x",
        "[missing] || 1",
        "[=] || x",
        "[&x] || x",
        "|| x",
    ] {
        assert!(
            compile(format!("fn main()->i64{{let mut x=1;let f={body};return f();}}").as_bytes())
                .is_err(),
            "{body}"
        );
    }
}

#[test]
fn captured_adapters_and_temporary_blocks() {
    assert_eq!(
        run(r#"
 #[trailing] fn now(#[noescape] body:fn(i64)->i64)->i64{return body(2);}
 fn main()->i64{
   let x=3;
   let f=[x] |n:i64| n*x;
   let xs=Array<i64>(1,2,3);
   let y=xs.iter().map(f).map([x] |n| n+x).filter([] |n| 6<n).fold(0,[] |a,b| a+b);
   return y + now() |v| {v+x};
 }"#),
        26
    );
}
#[test]
fn gui_and_nested() {
    assert_eq!(
        run(r#"
 #[trailing] fn button(label:str, handler:fn()->i64)->fn()->i64{return handler;}
 fn main()->i64{
   let id=41;
   let click=button("Save") [id] || {id+1};
   let twice=[click] || click();
   return twice();
 }"#),
        42
    );
    assert!(
        compile(b"fn f(a:fn()->i64)->i64{return a();}fn main()->i64{return f() [] || 42;}")
            .is_err()
    );
}
#[test]
fn capture_effects_evaluate_once_in_order() {
    let m = compile(
        br#"
 import fn tick()->i64;
 fn main()->i64{
   let f=[a=tick(),b=tick()] || a*10+b;
   let n=(0..0).map([x=tick()] |v| x+v).sum();
   return f()+f()+n;
 }"#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut count = 0;
    vm.runtime.grant("tick", &[], Type::I64, 1, move |_, _| {
        count += 1;
        Ok(Value::I64(count))
    });
    assert_eq!(vm.call("main", &[], 2000), Ok(Value::I64(24)));
    assert_eq!(vm.call("tick", &[], 100), Ok(Value::I64(4)));
}

#[test]
fn verifier_checks_capture_shapes_and_dispatcher() {
    let src = b"fn make(x:i64)->fn()->i64{return [x] || x;}";
    for index in 0..3 {
        let (types, mut ir) = compile(src).unwrap().into_ir();
        let ty = types.lookup("fn()->i64").unwrap();
        let mut changed = false;
        for inst in ir.iter_mut().flat_map(|f| f.code.iter_mut()) {
            match &mut inst.op {
                Op::Native(_, Native::Close(_, site), _) if index == 0 => {
                    *site = usize::MAX;
                    changed = true;
                }
                Op::Native(_, Native::Capture(_, field), _) if index == 1 => {
                    *field = usize::MAX;
                    changed = true;
                }
                _ => {}
            }
        }
        if index == 2 {
            let Kind::Closure {
                dispatch: Some(id), ..
            } = types.descriptor(ty).unwrap().kind
            else {
                panic!()
            };
            ir[id].params = 0;
            changed = true;
        }
        assert!(changed);
        assert!(verify_with(types, ir).is_err());
    }
}
#[test]
fn different_sites_cannot_read_each_others_environment() {
    let m = compile(
        b"fn one(x:i64)->fn()->i64{return [x] || x;}fn two(y:i64)->fn()->i64{return [y] || y+1;}",
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let a = vm.call("one", &[Value::I64(40)], 100).unwrap();
    let b = vm.call("two", &[Value::I64(42)], 100).unwrap();
    let read = |vm: &mut Vm, v| {
        vm.runtime
            .invoke(m.registry(), &Native::Capture(0, 0), &[v], &mut 100)
    };
    assert!(matches!(
        (read(&mut vm, a), read(&mut vm, b)),
        (Ok(_), Err(Trap::InvalidVariant)) | (Err(Trap::InvalidVariant), Ok(_))
    ));
}
#[test]
fn nested_environment_and_revoked_pointer() {
    let m = compile(
        br#"
        opaque Obj;
        struct Item{p:ptr<Obj>,x:str}
        fn make(p:ptr<Obj>)->fn()->ptr<Obj> {
            let item=Item{p:p,x:"ok"};
            let inner=[item] || item.p;
            return [inner] || inner();
        }
        fn run(f:fn()->ptr<Obj>)->ptr<Obj>{return f();}
    "#,
    )
    .unwrap();
    let binding = HostPtr::<i64>::bind(m.registry(), "ptr<Obj>").unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(12).unwrap()];
    let mut frames = [Frame::default(); 12];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let p = binding.borrow(&mut vm.runtime.heap, &123).unwrap();
    let f = vm.call("make", &[p], 1000).unwrap();
    vm.runtime.collect(&[f]);
    assert_eq!(vm.call("run", &[f], 1000), Ok(p));
    binding.revoke(&mut vm.runtime.heap, p).unwrap();
    assert_eq!(
        vm.call("run", &[f], 1000).unwrap_err().trap,
        Trap::InvalidHandle
    );
    vm.runtime.collect(&[]);
    assert_eq!(vm.runtime.heap.live(), 0);
}
#[test]
fn effects_and_limits() {
    assert!(compile(b"#[no_suspend] fn run(f:fn()->i64)->i64{return f();}fn make()->fn()->i64{return [] || { yield 1;return 2; };}").is_err());
    assert!(compile(b"#[pure] fn run(f:fn()->i64)->i64{return f();}").is_err());
    let m = compile(
        b"fn make(x:i64)->fn()->i64{return [x] || x;}fn run(f:fn()->i64)->i64{return f();}",
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let f = vm.call("make", &[Value::I64(42)], 100).unwrap();
    assert_eq!(vm.call("run", &[f], 2).unwrap_err().trap, Trap::OutOfFuel);
    assert_eq!(vm.call("run", &[f], 100), Ok(Value::I64(42)));
    vm.runtime = Runtime::new(Limits {
        objects: 0,
        ..Limits::default()
    });
    assert_eq!(
        vm.call("make", &[Value::I64(1)], 100).unwrap_err().trap,
        Trap::HeapLimit
    );
}
#[test]
fn empty_environment_needs_no_heap() {
    let m = compile(b"fn run()->i64{let f=[] |x:i64| x+1;return f(41);}").unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let rt = Runtime::new(Limits {
        objects: 0,
        bytes: 0,
        ..Limits::default()
    });
    let mut vm = Vm::with_runtime(&m, &mut slots, &mut frames, rt);
    assert_eq!(vm.call("run", &[], 100), Ok(Value::I64(42)));
    assert_eq!(vm.runtime.heap.live(), 0);
}

#[test]
fn empty_body_infers_void_and_unlisted_names_get_a_diagnostic() {
    assert_eq!(run("fn main()->i64{let f=[] || {};f();return 42;}"), 42);
    let err = compile(b"fn main()->i64{let n=0;let f=[] || n;return f();}").unwrap_err();
    assert_eq!(err.code, "E240");
}

#[test]
fn nested_signatures_and_generic_inference() {
    assert_eq!(
        run(r#"
        type Add = fn(i64) -> i64;
        fn apply<T>(f:fn(T)->T, x:T)->T { return f(x); }
        fn main()->i64 {
            let make:fn(i64)->Add = [] |n| [n] |x:i64| x+n;
            let pass:fn(Add)->Add = [] |f| f;
            return apply(pass(make(2)),40);
        }
    "#),
        42
    );
    let m = compile(b"fn f(xs:Array<fn(i64,bool)->fn()->i64>)->i64{return 1;}").unwrap();
    assert!(
        m.registry()
            .lookup("Array<fn(i64,bool)->fn()->i64>")
            .is_some()
    );
}

#[test]
fn noescape_is_independent_of_call_syntax() {
    assert_eq!(
        run(r#"
        fn apply(#[noescape] f:fn(i64)->i64)->i64 {return f(2);}
        #[trailing] fn visit(#[noescape] body:fn()->void)->void {body();}
        fn main()->i64 {
            let mut n=39;
            visit(|| {n=n+1;});
            return apply(|x| x+n);
        }
    "#),
        42
    );
    for src in [
        "fn f(#[noescape] b:fn()->i64)->fn()->i64{return b;}",
        "fn f(#[noescape] b:fn()->i64)->i64{let x=b;return x();}",
        "fn f(#[noescape] b:fn()->i64)->i64{return b();}fn main()->i64{return f(){42};}",
        "fn f(#[noescape] b:i64)->i64{return b;}",
        "fn f(#[noescape] b:fn()->i64,x:i64)->i64{return b();}",
        "fn f(b:fn()->i64)->i64{return b();}fn main()->i64{return f(|| 42);}",
        "fn f(b:fn(i64)->)->i64{return 0;}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
