use tyle_compiler::compile;
use tyle_vm::*;
fn run(src: &str) -> Result<Value, Trap> {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e} in {src}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(32).unwrap()];
    let mut frames = [Frame::default(); 32];
    Vm::new(&m, &mut slots, &mut frames)
        .call("main", &[], 5000)
        .map_err(|e| e.trap)
}
#[test]
fn labels_reorder_inputs_after_evaluation() {
    let f = "fn f(a:i64,b:i64,c:i64)->i64{a*100+b*10+c}";
    for call in ["f(1,2,3)", "f(1,c:3,b:2,)", "f(c:3,a:1,b:2)"] {
        assert_eq!(
            run(&format!("{f} fn main()->i64{{{call}}}")),
            Ok(Value::I64(123))
        );
    }
    assert_eq!(
        run(&format!(
            "{f} fn main()->i64{{f(c:1/0,b:9223372036854775807+1,a:0)}}"
        )),
        Err(Trap::DivisionByZero)
    );
    for call in [
        "f(1,a:2,c:3)",
        "f(a:1,2,3)",
        "f(1,b:2,b:3)",
        "f(a:1,d:2,c:3)",
        "f(a:1,b:2)",
        "f(a=1,b=2,c=3)",
        "f(a:1,b:true,c:3)",
    ] {
        assert!(
            compile(format!("{f} fn main()->i64{{{call}}}").as_bytes()).is_err(),
            "{call}"
        );
    }
}
#[test]
fn generic_method_and_gui_labels() {
    assert_eq!(
        run("fn pick<T>(a:T,b:bool)->T{a} fn main()->u8{pick(b:true,a:42)}"),
        Ok(Value::U8(42))
    );
    assert_eq!(
        run(&include_str!("../../../examples/gui.tyl")
            .replace("panel(true)", "panel(visible:true)")),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run(
            "struct S{x:i64} impl S{fn add(self,a:i64,b:i64)->i64{self.x+a*10+b}} fn main()->i64{S{x:1}.add(b:1,a:4)}"
        ),
        Ok(Value::I64(42))
    );
}

#[test]
fn interface_uses_declared_labels_and_not_concrete_parameter_names() {
    let src = "interface Paint{fn paint(self,width:i64,height:i64)->i64;}
        struct Canvas{} impl Canvas{fn paint(self,w:i64,h:i64)->i64{w*10+h}}
        fn render(p:Paint)->i64{p.paint(height:2,width:4)}
        fn main()->i64{render(p:Canvas{})}";
    assert_eq!(run(src), Ok(Value::I64(42)));
    assert!(compile(src.replace("height:2", "h:2").as_bytes()).is_err());
}
#[test]
fn labels_in_interpolation_and_task_calls() {
    assert_eq!(
        run(r#"fn work(a:i64,b:i64){let _=a/b;}
        fn f(a:i64,b:i64)->i64{a/b}
        fn main()->bool{task work(b:2,a:0); "${f(b:2,a:84):04x}"=="002a"}"#),
        Ok(Value::Bool(true))
    );
    for src in [
        "fn main()->i64{math::abs(x:1)}",
        "fn run(f:fn(i64)->i64)->i64{f(x:1)}",
    ] {
        assert!(compile(src.as_bytes()).is_err());
    }
}
#[test]
fn label_for_explicit_noescape_callback() {
    let src = "fn apply(a:i64,#[noescape] body:fn(i64)->i64)->i64{body(a)} fn main()->i64{apply(a:21,body:|n|n*2)}";
    assert_eq!(run(src), Ok(Value::I64(42)));
    assert!(compile(src.replace("body:|n|", "other:|n|").as_bytes()).is_err());
}
