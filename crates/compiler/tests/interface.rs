use tyle_compiler::compile;
use tyle_vm::*;
fn run(s: &str) -> Value {
    let m = compile(s.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 16])
        .call("main", &[], 10000)
        .unwrap()
}
#[test]
fn widgets() {
    assert_eq!(
        run(include_str!("../../../examples/interface.tyl")),
        Value::I64(42)
    );
}
#[test]
fn invalid() {
    for s in [
        "interface A{}",
        "interface A:B{} interface B:A{}",
        "interface A{fn f(self)->i64;} interface B{fn f(self)->bool;} interface C:A+B{}",
        "interface A{fn f(self)->i64;} #[implements(A)] struct S{}",
        "interface A{fn f(self)->i64;} struct S{} impl S{fn f(self)->bool{return false;}} fn g(s:S)->A{return s;}",
        "interface A{fn f(self)->i64;} fn accept<T:A>(x:T)->T{return x;} fn main()->i64{return accept(1);}",
        "interface A{fn f(self)->i64;} fn accept<T:A>(x:T)->T{return x;} fn main()->i64{return accept::<i64>(1);}",
        "interface A{fn f(self)->i64;} fn g(a:A)->i64{return a.unknown();}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
}

#[test]
fn method_signatures_and_assertion() {
    let src = "interface Paint{fn paint(self, x:i64)->void;}
        #[implements(Paint)] struct Canvas{}
        impl Canvas{ fn paint(self, value:i64)->void{let _=10/value;} }
        fn render(p:Paint)->void{p.paint(2);return;}
        fn main()->bool{render(Canvas{});return implements(Canvas,Paint);}";
    assert_eq!(run(src), Value::Bool(true));
    assert!(compile(src.replace("value:i64", "value:bool").as_bytes()).is_err());
}

#[test]
fn reflection_and_structural_assignment() {
    let src = "interface A{fn value(self)->i64;}
        interface B{fn value(self)->i64;}
        enum E{One,Two}
        impl E{fn value(self)->i64{return match self{.One=>1,.Two=>2};}}
        #[pure] fn supports(t:type)->bool{return implements(t,A);}
        fn test(x:A)->B{return x;}
        fn main()->i64{let x=E::Two; if supports(i64){return 0;}
            if supports(E){return test(x).value()+x.value();}return -1;}";
    assert_eq!(run(src), Value::I64(4));
}

#[test]
fn namespaced() {
    assert_eq!(
        run("module ui{interface A{fn draw(self)->i64;}
        #[implements(A)] struct S{}
        impl S{fn draw(self)->i64{return 7;}}
        fn take(x:A)->i64{return x.draw();}}
        fn main()->i64{return ui::take(ui::S{});}"),
        Value::I64(7)
    );
}

#[test]
fn multiple_bounds_and_method_results() {
    let src = "interface Values{fn values(self)->Array<i64>;}
        interface Ready{fn ready(self)->bool;}
        struct S{}
        impl S{
            fn values(self)->Array<i64>{return Array<i64>(1,2,3);}
            fn ready(self)->bool{return true;}
        }
        fn total<T: Values + Ready>(x:T)->i64{
            if x.ready(){return x.values().iter().sum();}
            return 0;
        }
        fn main()->i64{return total::<S>(S{});}";
    assert_eq!(run(src), Value::I64(6));
    let bad = src.replace("fn ready(self)->bool{return true;}", "");
    assert_eq!(compile(bad.as_bytes()).unwrap_err().code, "E235");
}

#[test]
fn dispatch_evaluates_inputs_once() {
    let m = compile(
        br#"interface A{fn value(self, x:i64)->i64;}
        struct S{}
        struct T{}
        impl S{fn value(self,x:i64)->i64{return x;}}
        impl T{fn value(self,x:i64)->i64{return x+1;}}
        fn source()->A{yield 1;return T{};}
        fn argument()->i64{yield 2;return 41;}
        fn main()->i64{return source().value(argument());}"#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 100];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(
        vm.task("main", &[], 500).collect::<Vec<_>>(),
        [
            Ok(Step::Yielded(Some(Value::I64(1)))),
            Ok(Step::Yielded(Some(Value::I64(2)))),
            Ok(Step::Returned(Value::I64(42)))
        ]
    );
}
