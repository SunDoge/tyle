use tyle_compiler::{compile, compile_named};
use tyle_vm::*;
fn with_vm<R>(src: &str, f: impl FnOnce(&VerifiedModule, &mut Vm) -> R) -> R {
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    f(&m, &mut Vm::new(&m, &mut slots, &mut frames))
}
#[test]
fn nominal_modules_aliases_and_reflection() {
    let src = r#"
 module a { struct Point { x:i64 } fn new(n:i64)->Point{return Point{x:n};} }
 module b { struct Point { x:i64 } }
 type A=a::Point;
 fn main()->bool{let p=a::new(1);if type_of(p)==b::Point{return false;}return type_of(p)==A;}
 fn fields()->str{return type_info(A).fields;}
 enum Choice{Yes(i64),No}
 fn variants()->str{return type_info(Choice).variants;}
 "#;
    with_vm(src, |m, vm| {
        assert_eq!(vm.call("main", &[], 100), Ok(Value::Bool(true)));
        for (function, text) in [("fields", "x"), ("variants", "Yes")] {
            let v = vm.call(function, &[], 100).unwrap();
            let value: serde_json::Value =
                serde_json::from_str(vm.runtime.heap.as_str(v).unwrap()).unwrap();
            assert_eq!(value[0]["name"], text);
        }
        let second = compile(src.as_bytes()).unwrap();
        let t = m.registry().lookup("a::Point").unwrap();
        let u = second.registry().lookup("a::Point").unwrap();
        assert_ne!(t, u);
        assert_eq!(
            m.registry().external_id(t),
            second.registry().external_id(u)
        );
        let third = compile_named(src.as_bytes(), "main", 2).unwrap();
        assert_ne!(
            m.registry().external_id(t),
            third
                .registry()
                .external_id(third.registry().lookup("a::Point").unwrap())
        );
    });
}
#[test]
fn schema_and_narrowing() {
    let src = r#"
 struct User {age:i64}
 fn decode<T>(schema:Type<T>,data:str)->Result<T,str>{return json::decode(schema,data);}
 fn load(t:type,data:str)->i64{
 if t==User{
 return match decode::<User>(t,data){Result::<User,str>::Ok(u)=>u.age,Result::<User,str>::Err(_)=>-1};
 }
 return -2;
 }
 fn main()->i64{return load(User,"{\"age\":20}");}
 "#;
    with_vm(src, |m, vm| {
        assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(20)));
        let bad = vm.runtime.heap.text("{}").unwrap();
        assert_eq!(
            vm.call(
                "load",
                &[Value::Type(m.registry().lookup("User").unwrap()), bad],
                1000
            ),
            Ok(Value::I64(-1))
        );
        assert_eq!(
            vm.call("decode<User>", &[Value::Type(Type::Bool), bad], 1000)
                .unwrap_err()
                .trap,
            Trap::SignatureMismatch
        );
    });
    assert!(compile(src.replace("t==User", "true").as_bytes()).is_err());
    assert!(compile(b"fn x()->Type<i64>{return bool;}").is_err());
    assert!(compile(b"fn x()->bool{let t:Type<bool>=i64;return true;}").is_err());
}
#[test]
fn heap_limits_handles_and_roots() {
    for storage in [Storage::Fixed, Storage::Pages(2)] {
        let mut runtime = Runtime::new(Limits {
            bytes: 4096,
            objects: 4,
            atoms: 1,
            atom_bytes: 3,
            storage,
        });
        let types = Registry::default();
        let a = runtime.heap.text("abc").unwrap();
        let b = runtime
            .invoke(&types, &Native::Intern, &[a], &mut 10000)
            .unwrap();
        assert_eq!(
            runtime.invoke(&types, &Native::Intern, &[a], &mut 10000),
            Ok(b)
        );
        let c = runtime.heap.text("d").unwrap();
        assert_eq!(
            runtime.invoke(&types, &Native::Intern, &[c], &mut 10000),
            Err(Trap::AtomLimit)
        );
        let _ = runtime.heap.text("e").unwrap();
        assert_eq!(runtime.heap.text("f"), Err(Trap::HeapLimit));
        runtime.collect(&[a]);
        assert_eq!(runtime.heap.live(), 2);
        assert_eq!(runtime.heap.as_str(b), Ok("abc"));
        let _ = runtime.heap.text("new").unwrap();
        assert_eq!(runtime.heap.as_str(c), Err(Trap::InvalidHandle));
        assert_eq!(Heap::default().as_str(a), Err(Trap::InvalidHandle));
        assert!(runtime.heap.reserved() <= 4096);
    }
    with_vm("opaque Host;fn id(x:Host)->Host{return x;}", |m, vm| {
        let host = m.registry().lookup("Host").unwrap();
        let v = vm.runtime.heap.host_object(m.registry(), host, 42).unwrap();
        assert_eq!(vm.call("id", &[v], 10), Ok(v));
        assert_eq!(vm.runtime.heap.host_key(v), Ok(42));
        vm.runtime.collect(&[]);
        assert_eq!(
            vm.call("id", &[v], 10).unwrap_err().trap,
            Trap::InvalidHandle
        );
    });
}
#[test]
fn collections_and_tracing() {
    with_vm(
        r#"fn main()->Vec<str>{let m=Map::<str,i64>().put("z",1).put("a",2).put("z",3);return m.keys();}
 fn byte()->u8{return "中文".bytes()[0];}
 fn check_bytes()->bool{return b"abc"=="abc".bytes();}"#,
        |_, vm| {
            let v = vm.call("main", &[], 10000).unwrap();
            vm.runtime.collect(&[v]);
            let h = &vm.runtime.heap;
            assert_eq!(
                h.values(v)
                    .unwrap()
                    .iter()
                    .map(|v| h.as_str(*v).unwrap())
                    .collect::<Vec<_>>(),
                ["z", "a"]
            );
            assert_eq!(vm.call("byte", &[], 10000), Ok(Value::U8(228)));
            assert_eq!(vm.call("check_bytes", &[], 10000), Ok(Value::Bool(true)));
            vm.runtime.collect(&[]);
            assert_eq!(vm.runtime.heap.live(), 0);
        },
    );
}
#[test]
fn capabilities_and_rollback() {
    with_vm(include_str!("../../../examples/rule.tyl"), |m, vm| {
        assert_eq!(vm.runtime.link(m), Err(Trap::PermissionDenied));
        let t = m.registry().lookup("CppInfo").unwrap();
        let s = vm.runtime.heap.text("lib").unwrap();
        let p = vm.runtime.pack(m.registry(), t, 0, &[s]).unwrap();
        vm.runtime.provide(m.registry(), p).unwrap();
        assert_eq!(vm.runtime.link(m), Err(Trap::PermissionDenied));
        vm.runtime.allow_actions();
        vm.runtime.enable_recording();
        vm.runtime.link(m).unwrap();
        vm.runtime.collect(&[]);
        assert_eq!(vm.call("main", &[], 10000), Ok(Value::Bool(true)));
        assert_eq!(
            vm.runtime.actions(),
            [Action {
                name: "compile".into(),
                input: "lib/input.cpp".into()
            }]
        );
        assert_eq!(vm.runtime.records().len(), 1);
    });
    with_vm(
        "fn main()->i64{let x=build::action(\"write\",\"file\");return 1/0;}",
        |_, vm| {
            vm.runtime.allow_actions();
            assert_eq!(
                vm.call("main", &[], 1000).unwrap_err().trap,
                Trap::DivisionByZero
            );
            assert!(vm.runtime.actions().is_empty());
        },
    );
}

#[test]
fn staged_selection_and_specialization_limits() {
    with_vm(include_str!("../../../examples/constants.tyl"), |_, vm| {
        assert_eq!(vm.call("main", &[], 10), Ok(Value::I64(42)))
    });
    for src in [
        "#[pure] fn fall()->type{return fall();}type X=fall();fn main()->X{return 1;}",
        "#[pure] fn wait()->type{while true{}return type;}type T=wait();",
        "type T=1;",
        "struct X<T>{a:X<T>}fn f(x:X<bool>)->bool{return true;}",
        "fn f<T>(x:T)->T{return x;}fn main()->i64{return f::<bool>(1);}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}")
    }
    let src = format!(
        "fn main(x:{}i64{})->bool{{return true;}}",
        "Vec<".repeat(33),
        ">".repeat(33)
    );
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E002");
    with_vm(
        r#"struct User{n:i64}
 fn decode<T>(schema:Type<T>,s:str)->Result<T,str>{return json::decode(schema,s);}
 fn main()->i64{return match decode(User,"{\"n\":4}"){Result::<User,str>::Ok(u)=>u.n,Result::<User,str>::Err(_)=>0};}"#,
        |_, vm| assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(4))),
    );
}

#[test]
fn aliases_and_bad_inputs() {
    with_vm("type A=B;type B=i64;fn main()->A{return 3;}", |_, vm| {
        assert_eq!(vm.call("main", &[], 10), Ok(Value::I64(3)))
    });
    for src in [
        "type A=B;type B=A;",
        "module a{}import a.;",
        "fn f()->str{return \"\\",
        "struct T{v:Missing}",
        "enum V{X(i64),X}",
        "fn main()->str{return \"\\uD800\";}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn page_accounting_and_compaction() {
    for storage in [Storage::Fixed, Storage::Pages(4)] {
        let mut rt = Runtime::new(Limits {
            storage,
            bytes: 8192,
            objects: 16,
            atoms: 4,
            atom_bytes: 8,
        });
        let _ = rt.heap.text("dead allocation").unwrap();
        let a = rt.heap.text("keep").unwrap();
        let _ = rt.heap.text("another allocation").unwrap();
        let b = rt.heap.bytes(&[0xff, 0x80]).unwrap();
        let reserved = rt.heap.reserved();
        for _ in 0..50 {
            rt.collect(&[a, b]);
            assert_eq!(rt.heap.as_str(a), Ok("keep"));
            assert_eq!(rt.heap.as_bytes(b), Ok(&[0xff, 0x80][..]));
            assert_eq!(rt.heap.reserved(), reserved);
            let _ = rt.heap.text("reuse").unwrap();
        }
        assert_eq!(rt.heap.bytes(&[0; 8193]), Err(Trap::HeapLimit));
    }
}

#[test]
fn scheduled_gc_preserves_roots_and_rejects_stale_handles() {
    let mut rt = Runtime::default();
    rt.heap.disable_incremental_gc();
    let root = rt.heap.text("root").unwrap();
    let old = rt.heap.text("temporary").unwrap();
    assert!(!rt.collect_if_needed(&[root]));
    rt.heap.bytes(&[0; 16384]).unwrap();
    assert!(rt.collect_if_needed(&[root]));
    assert!(!rt.collect_if_needed(&[root]));
    assert_eq!(rt.heap.as_str(root), Ok("root"));
    rt.heap.text("new").unwrap();
    assert_eq!(rt.heap.as_str(old), Err(Trap::InvalidHandle));
    for _ in 0..32 {
        rt.heap.text("trash").unwrap();
    }
    assert!(rt.collect_if_needed(&[root]));
    assert_eq!(rt.heap.as_str(root), Ok("root"));
    rt.collect(&[]);
    assert_eq!(rt.heap.live(), 0);
}
