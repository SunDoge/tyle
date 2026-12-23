mod support;
use tyle_compiler::compile;
use tyle_vm::Value;

fn check(src: &str) {
    assert_eq!(support::run_main::<48>(src, 20000), Ok(Value::I64(42)));
}
#[test]
fn aliases_fields_and_methods() {
    check(include_str!("../../../examples/refs.tyl"));
    check(
        "struct P{x:i64}impl P{fn bump(&mut self){self.x+=1;} fn read(self)->i64{self.x}}fn main()->i64{let p=Ref(P{x:41});p.bump();p.read()}",
    );
}
#[test]
fn nested_update_keeps_siblings_and_evaluates_receiver_once() {
    check(
        "struct P{x:i64,y:i64}struct S{p:P}fn target(s:&mut S,n:&mut i64)->&mut S{n.set(n.get()+1);s}fn rhs(s:&mut S)->i64{s.p.y=20;1}fn main()->i64{let s=Ref(S{p:P{x:20,y:0}});let n=Ref(0);target(s,n).p.x+=rhs(s);s.p.x+s.p.y+n.get()}",
    );
    check(
        "struct P{x:i64}struct S{p:&mut P}fn main()->i64{let p=Ref(P{x:0});let s=S{p};s.p.x=42;p.x}",
    );
}
#[test]
fn plain_values_remain_immutable_and_references_are_explicit() {
    for src in [
        "fn f(p:P){p.x=1;}",
        "fn f(p:&mut P){p.x=false;}",
        "fn f(p:&mut P){p.y=1;}",
        "fn f(p:&mut P)->P{p}",
        "fn f(p:Cell<P>){}",
        "#[pure] fn f(p:&mut P)->i64{p.x}",
        "#[pure] fn f(p:&mut P){p.x=1;}",
    ] {
        let src = format!("struct P{{x:i64}} {src}");
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn snapshot_and_handle_rebinding_are_distinct() {
    check(
        r#"
        struct User { name:str, age:i64 }
        fn edit(u:&mut User) { u.name += "b"; u.age += 1; }
        fn main()->i64 {
            let mut u:&mut User = Ref(.{name:"a",age:20});
            let alias = u;
            let before = u.get();
            edit(u);
            u=Ref(User{name:"new",age:1});
            if alias.name=="ab" && before.name=="a" { before.age+alias.age+u.age } else {0}
        }
    "#,
    );
}

#[test]
fn a_trapping_rhs_does_not_publish_a_field_update() {
    use tyle_vm::{Frame, Slot, Trap, Vm};
    let module=compile(b"struct P{x:i64}fn make()->&mut P{Ref(P{x:42})}fn fail(p:&mut P){p.x+=1/0;}fn read(p:&mut P)->i64{p.x}").unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let p = vm.call("make", &[], 10000).unwrap();
    let _pin = vm.persist(p).unwrap();
    assert_eq!(
        vm.call("fail", &[p], 10000).unwrap_err().trap,
        Trap::DivisionByZero
    );
    assert_eq!(vm.call("read", &[p], 10000), Ok(Value::I64(42)));
}

#[test]
fn field_updates_keep_snapshots_and_rhs_alias_effects() {
    check(
        "struct P{x:i64,y:i64}
        fn rhs(p:&mut P)->i64{p.x=99;p.y=20;1}
        fn main()->i64{let mut a=P{x:20,y:1};let old=a;
           let b=&mut a;b.x+=rhs(b);b.x+b.y+old.y}",
    );
    check(
        "struct P{x:i64,y:i64} struct Outer{p:P}
        fn update(p:&mut P){p.x+=1;}
        fn main()->i64{let mut s=Outer{p:P{x:40,y:1}};update(&mut s.p);s.p.x+s.p.y}",
    );
    check(
        "struct P{x:i64,y:i64}
        fn escape()->&mut P{let mut p=P{x:0,y:1};let a=&mut p;a.x=41;a}
        fn main()->i64{let p=escape();p.x+p.y}",
    );
}

#[test]
fn local_references_and_scalar_projections_use_no_heap() {
    use tyle_vm::*;
    for (setup, field) in [("let b=&mut a;", "b.x"), ("let b=&mut a.x;", "b.*")] {
        let source = format!(
            "struct S{{x:i64,y:i64}} fn main()->i64{{let mut a=S{{x:0,y:2}};{setup}for i in 0..40 {{{field}+=1;}}a.x+a.y}}"
        );
        let m = compile(source.as_bytes()).unwrap();
        let f = m.function("main").unwrap();
        assert!(
            !f.code
                .iter()
                .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _))),
            "{:?}",
            f.code
        );
        let mut slots = [Slot::default(); 128];
        let mut frames = [Frame::default(); 4];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        assert_eq!(vm.call("main", &[], 2000), Ok(Value::I64(42)));
        assert_eq!(vm.runtime.heap.live(), 0);
    }
}

#[test]
fn scalar_field_store_preserves_gc_edges_snapshots_and_rollback() {
    use tyle_vm::*;
    let module = compile(
        br#"
        struct S{label:str,x:i64}
        fn make()->&mut S{Ref(S{label:"keep",x:40})}
        fn inc(p:&mut S)->i64{p.x+=1;p.x}
        fn read(p:&S)->i64{p.x}
        fn value(p:&mut S)->i64{p.x}
        fn label(p:&mut S)->str{p.label}
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let p = vm.call("make", &[], 1000).unwrap();
    let snapshot = vm
        .runtime
        .invoke(module.registry(), &Native::RefGet, &[p], &mut 1000)
        .unwrap();
    vm.call("inc", &[p], 1000).unwrap();
    vm.call("inc", &[p], 1000).unwrap();
    assert_eq!(vm.runtime.heap.values(snapshot).unwrap()[2], Value::I64(40));
    vm.runtime.heap.begin_cell_edits().unwrap();
    vm.call("inc", &[p], 1000).unwrap();
    let before = vm.runtime.heap.live();
    for _ in 0..100 {
        vm.call("inc", &[p], 1000).unwrap();
    }
    assert_eq!(vm.runtime.heap.live(), before);
    vm.runtime.collect(&[p]);
    vm.runtime.heap.finish_cell_edits(false).unwrap();
    assert_eq!(vm.call("value", &[p], 1000), Ok(Value::I64(42)));
    let label = vm.call("label", &[p], 1000).unwrap();
    assert_eq!(vm.runtime.heap.as_str(label), Ok("keep"));
}

#[test]
fn reject_forged_field_operations() {
    use tyle_vm::*;
    let source = b"struct S{x:i64,b:bool} fn main()->i64{let mut a=S{x:0,b:false};a.x=1;a.x}";
    for index in [1, usize::MAX] {
        let (types, mut ir) = compile(source).unwrap().into_ir();
        let field = ir[0]
            .code
            .iter_mut()
            .find_map(|i| {
                if let Op::SetField(_, k, _) = &mut i.op {
                    Some(k)
                } else {
                    None
                }
            })
            .unwrap();
        *field = index;
        assert!(verify_with(types, ir).is_err());
    }
    let (types, mut ir) = compile(source).unwrap().into_ir();
    let (target, src) = ir[0]
        .code
        .iter()
        .find_map(|i| match i.op {
            Op::SetField(dst, _, src) => Some((dst, src)),
            _ => None,
        })
        .unwrap();
    ir[0].code[0].op = Op::Const(src, Value::I64(1));
    ir[0].code[1].op = Op::SetField(target, 0, src);
    assert_eq!(
        verify_with(types, ir).unwrap_err().message,
        "uninitialized register"
    );
    let m = compile(b"struct S{x:i64}fn f(s:&S)->i64{s.x}").unwrap();
    let t = m.function("f").unwrap().regs[0];
    assert_eq!(
        Native::RefStoreField(0).signature(m.registry(), &[t, Type::I64]),
        None
    );
    assert_eq!(
        Native::RefLoadField(usize::MAX).signature(m.registry(), &[t]),
        None
    );
}

#[test]
fn direct_calls_and_forwarded_aliases_need_no_heap() {
    use tyle_vm::*;
    for body in [
        "fn inc(p:&mut P){p.x+=1;}",
        "fn update(p:&mut P){p.x+=1;} fn inc(p:&mut P){update(p);}",
        "fn same(p:&mut P)->&mut P{p} fn inc(p:&mut P){same(p).x+=1;}",
        "fn add(a:&mut P,b:&mut P){a.x+=1;b.x+=a.x-42;} fn inc(p:&mut P){add(p,p);}",
    ] {
        let src = format!(
            "struct P{{x:i64}} {body} fn main()->i64{{let mut p=P{{x:41}};inc(&mut p);p.x}}"
        );
        let m = compile(src.as_bytes()).unwrap();
        let f = m.function("main").unwrap();
        assert!(
            !f.code
                .iter()
                .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _) | Op::Call(..))),
            "{body}: {:?}",
            f.code
        );
        let mut slots = [Slot::default(); 128];
        let mut frames = [Frame::default(); 1];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(42)));
        assert_eq!(vm.runtime.heap.live(), 0);
    }
}

#[test]
fn returned_local_stays_alive_and_unknown_calls_keep_handles() {
    use tyle_vm::*;
    let src = "fn same(p:&mut i64)->&mut i64{p} fn make()->&mut i64{let mut n=41;same(&mut n)} fn main()->i64{let n=make();n.*+=1;n.*}";
    check(src);
    for (code, name) in [
        (src, "make"),
        (
            "import fn keep(p:&mut i64);fn caller(){let mut x=1;keep(&mut x);}",
            "caller",
        ),
    ] {
        let m = compile(code.as_bytes()).unwrap();
        assert!(
            m.function(name)
                .unwrap()
                .code
                .iter()
                .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _)))
        );
    }
}

#[test]
fn loop_call_and_traps_keep_control_flow_and_source_spans() {
    use tyle_vm::*;
    let src =
        "fn inc(p:&mut i64){p.*+=1;} fn main()->i64{let mut n=0;for i in 0..42{inc(&mut n);} n}";
    check(src);
    let m = compile(src.as_bytes()).unwrap();
    assert!(
        !m.function("main")
            .unwrap()
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _)))
    );
    let src = "fn fail(p:&mut i64){p.*+=1/0;}fn main()->i64{let mut n=1;fail(&mut n);n}";
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 4];
    let failure = Vm::new(&m, &mut slots, &mut frames)
        .call("main", &[], 1000)
        .unwrap_err();
    assert_eq!(failure.trap, Trap::DivisionByZero);
    assert!(failure.span.start < src.find("fn main").unwrap());
}
