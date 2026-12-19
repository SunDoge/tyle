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

#[test]
fn config_defaults_and_updates() {
    assert_eq!(
        run(r#"
        enum Rule { Binary { name:str, locked:bool=true, deps:Vec<str> = [] } }
        struct Profile { jobs:u8=4, flag:bool=true, path:Option<str> = .None }
        fn binary(name:str, locked:bool=true, deps:Vec<str> = [])->Rule {
            Rule::Binary {name,locked,deps}
        }
        fn main()->bool {
            let base=Profile{flag:false};
            let p=Profile{jobs:8,..base};
            let a=Rule::Binary {name:"cli"};
            let b=binary("app",deps:["lib"]);
            match b {
                .Binary{name,locked,deps}=>locked && name=="app" && deps.len()==1 && !p.flag && p.jobs==8 && p.path.is_none()
            }
        }
    "#),
        Ok(Value::Bool(true))
    );
    assert_eq!(
        run("fn f(a:i64=1,b:i64,c:i64=3)->i64{a*100+b*10+c} fn main()->i64{f(b:2)}"),
        Ok(Value::I64(123))
    );
    assert_eq!(
        run("fn f(a:i64=1,b:i64,c:i64=3)->i64{a} fn main()->i64{f(c:1/0,b:9223372036854775807+1)}"),
        Err(Trap::DivisionByZero)
    );
}

#[test]
fn derived_equality_compares_payload_and_tag() {
    assert_eq!(
        run(r#"
        #[derive(Eq)] enum Action { Save{force:bool=false}, Open(str), Quit }
        #[derive(Eq)] struct Event { action:Action=.Quit, size:f64=0.0 }
        fn main()->bool {
            let a=Event{action:.Open("a"+"b")};
            let b=Event{action:.Open("ab"),size:-0.0};
            a==b && a!=Event{} && Event{}==Event{} && Action::Save{}!=Action::Save{force:true}
                && Action::Open("one")!=Action::Open("two") && a!=Event{size:2.0,..a}
        }
    "#),
        Ok(Value::Bool(true))
    );
}
#[test]
fn defaults_are_checked_before_use() {
    for src in [
        "struct Bad { x:u8=256 }",
        "enum E { X { a:bool=1 } }",
        "fn bad(name:str=1){}",
        "fn bad(x:i64=1/0){}",
        "fn bad(x:i64,y:i64=x){}",
        "fn f(a:i64,b:i64=1){} fn g(){f(b:2);}",
        "fn f(a:i64=1,b:i64=1){} fn g(){f(2,a:2);}",
        "struct S {x:i64,y:i64=0} fn f()->S{S{}}",
        "struct S {x:i64=0} fn f(s:S)->bool{s==s}",
        "#[derive(Eq)] struct S {x:Vec<i64>}",
        "#[derive(Eq)] enum E { Value(Cell<i64>) }",
        "enum E{A{x:i64=1}} fn f(e:E)->i64{match e{.A{}=>1}}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn generic_method_interface_and_trailing_defaults() {
    assert_eq!(
        run("fn choose<T>(a:T,b:bool=true)->T{a} fn main()->u8{choose(42)}"),
        Ok(Value::U8(42))
    );
    assert_eq!(
        run("
        interface Paint{fn paint(self,width:i64=40)->i64;}
        struct Canvas{} impl Canvas{fn paint(self,w:i64=2)->i64{w}}
        fn render(p:Paint)->i64{p.paint()}
        fn main()->i64{render(Canvas{})+Canvas{}.paint()}"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run(&include_str!("../../../examples/gui.tyl")
            .replace("visible: bool", "visible: bool=true")
            .replace("panel(true)", "panel()")),
        Ok(Value::I64(42))
    );
}

#[test]
fn optional_fields_and_escaping_callback() {
    assert_eq!(
        run(r#"
        #[derive(Eq)] struct Theme{ color:Option<str> = .None }
        #[trailing] fn button(label:str="Save", n:i64=1,handler:fn()->i64)->fn()->i64{handler}
        fn main()->bool{
            let click=button(n:2) [] || {42};
            Theme{}==Theme{} && Theme{}!=Theme{color:.Some("red")} && click()==42
        }
    "#),
        Ok(Value::Bool(true))
    );
}

#[test]
fn contextual_records_use_declared_types() {
    assert_eq!(
        run(r#"
        #[derive(Eq)] struct Options { width:u8=12, enabled:bool=true }
        struct Button { opts:Options, text:str="OK" }
        fn make(width:u8)->Button { .{opts:.{width}} }
        fn paint(b:Button, count:i64=1)->i64 { i64(b.opts.width)*count }
        fn main()->bool {
            let mut opts:Options=.{enabled:false};
            opts=.{width:20,..opts};
            let b:Button=.{opts:.{}};
            let xs:Vec<Options>=[.{},.{width:9}];
            let wrapped:Option<Options>=.Some(.{width:7});
            paint(count:2,b:.{opts:.{width:21}})==42 && b.opts==.{} &&
                make(20).opts!=opts && !opts.enabled && xs[1].width==9 &&
                wrapped.unwrap_or(.{}).width==7
        }
    "#),
        Ok(Value::Bool(true))
    );
}

#[test]
fn records_require_a_named_struct_and_unique_fields() {
    for (body, code) in [
        ("let p=.{x:1};", "E258"),
        ("let p:i64=.{};", "E258"),
        ("let p:Option<i64>=.{};", "E258"),
        ("let p:P=.{};", "E211"),
        ("let p:P=.{x:1,x:2};", "E211"),
        ("let p:P=.{bad:1};", "E211"),
        ("let p:P=.{x:false};", "E202"),
        ("let p:P=.{..Q{x:1}};", "E202"),
        ("f(p:.{x:2},p:.{x:3});", "E246"),
    ] {
        let src = format!(
            "struct P{{x:i64,y:i64=2}} struct Q{{x:i64}} fn f(p:P,b:bool=true){{}} fn g(){{{body}}}"
        );
        assert_eq!(compile(src.as_bytes()).err().unwrap().code, code, "{body}");
    }
}

#[test]
fn record_values_run_in_source_order_before_base() {
    assert_eq!(
        run("struct P{x:i64,y:i64=1} fn main()->P{.{y:1/0,x:9223372036854775807+1}}"),
        Err(Trap::DivisionByZero)
    );
    assert_eq!(
        run("struct P{x:i64,y:i64=1} fn main()->i64{let p:P=.{x:1,y:2,..P{x:1/0}};p.x}"),
        Err(Trap::DivisionByZero)
    );
}

#[test]
fn record_defaults_in_calls_fields_and_trailing_blocks() {
    assert_eq!(
        run(r#"
        struct Options {width:i64=20, active:bool=true}
        struct Button {opts:Options=.{width:22}}
        fn size<T>(value:T,opts:Options=.{width:19,active:false})->i64{opts.width}
        #[trailing] fn panel(opts:Options=.{},#[noescape] draw:fn()->i64)->i64{
            opts.width+draw()
        }
        fn main()->bool{
            let b:Button=.{};
            size(1)==19 && panel() { b.opts.width } == 42
        }
    "#),
        Ok(Value::Bool(true))
    );
    for src in [
        "struct S{x:i64} fn f(s:S=.{}){}",
        "struct S{x:i64} fn f(s:S=.{x:true}){}",
        "struct S{x:i64} fn f(x:i64,s:S=.{x}){}",
        "struct S{x:i64} fn f(s:S=.{x:1/0}){}",
        "struct S{x:i64} struct T{s:S=.{}}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn chained_record_defaults_are_bounded() {
    let mut source = String::from("struct S0{n:i64=1}");
    for i in 1..=50 {
        source.push_str(&format!("struct S{i}{{inner:S{}=.{{}}}}", i - 1));
    }
    source.push_str("fn make()->S50{.{}}");
    assert_eq!(compile(source.as_bytes()).err().unwrap().code, "E002");
}
