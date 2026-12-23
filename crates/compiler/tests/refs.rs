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
        "struct P{x:i64}impl P{fn bump(mut self){self=P{x:self.x+1};} fn read(self)->i64{self.x}}fn main()->i64{let p=Ref<P>(P{x:41});p.bump();p.read()}",
    );
}
#[test]
fn nested_update_keeps_siblings_and_evaluates_receiver_once() {
    check(
        "struct P{x:i64,y:i64}struct S{p:P}fn target(s:Ref<S>,n:Ref<i64>)->Ref<S>{n.set(n.get()+1);s}fn rhs(s:Ref<S>)->i64{s.p.y=20;1}fn main()->i64{let s=Ref<S>(S{p:P{x:20,y:0}});let n=Ref<i64>(0);target(s,n).p.x+=rhs(s);s.p.x+s.p.y+n.get()}",
    );
    check(
        "struct P{x:i64}struct S{p:Ref<P>}fn main()->i64{let p=Ref<P>(P{x:0});let s=S{p};s.p.x=42;p.x}",
    );
}
#[test]
fn plain_values_remain_immutable_and_references_are_explicit() {
    for src in [
        "fn f(p:P){p.x=1;}",
        "fn f(p:Ref<P>){p.x=false;}",
        "fn f(p:Ref<P>){p.y=1;}",
        "fn f(p:Ref<P>)->P{p}",
        "fn f(p:Cell<P>){}",
        "#[pure] fn f(p:Ref<P>)->i64{p.x}",
        "#[pure] fn f(p:Ref<P>){p.x=1;}",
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
        fn edit(u:Ref<User>) { u.name += "b"; u.age += 1; }
        fn main()->i64 {
            let mut u:Ref<User> = Ref(.{name:"a",age:20});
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
    let module=compile(b"struct P{x:i64}fn make()->Ref<P>{Ref(P{x:42})}fn fail(p:Ref<P>){p.x+=1/0;}fn read(p:Ref<P>)->i64{p.x}").unwrap();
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
