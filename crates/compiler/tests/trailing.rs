use tyle_compiler::compile;
use tyle_vm::*;
fn result(src: &str) -> Value {
    let m = compile(src.as_bytes()).unwrap();
    assert!(m.function("panel").is_none());
    let mut slots = vec![Slot::default(); m.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    Vm::new(&m, &mut slots, &mut frames)
        .call("main", &[], 1000)
        .unwrap()
}
#[test]
fn gui_blocks_are_lazy_and_lexically_scoped() {
    assert_eq!(
        result(include_str!("../../../examples/gui.tyl")),
        Value::I64(42)
    );
    assert_eq!(
        result(
            "fn main()->i64{let mut n=1; let y=panel(4){n=n+1;n};return y+n;}#[trailing] fn panel(n:i64,#[noescape] body:fn()->i64)->i64{return n+body()+body();}"
        ),
        Value::I64(12)
    );
    assert_eq!(
        result(
            "#[trailing] fn panel(#[noescape] body:fn()->i64)->i64{return body();}fn main()->i64{return panel() {let x=1;if x==1{return 9;} 2};}"
        ),
        Value::I64(9)
    );
}
#[test]
fn explicit_marker_only() {
    for s in [
        "fn foo(x:i64)->i64{return x;}fn main()->i64{return foo() {42};}",
        "fn foo(body:Fn<i64>)->i64{return body();}",
        "#[trailing] fn foo(x:i64)->i64{return x;}",
        "#[trailing] fn foo(#[noescape] body:fn()->i64,x:i64)->i64{return body();}",
        "#[trailing] fn foo(#[noescape] body:fn()->i64)->i64{return body();}fn main()->i64{return foo(2);}",
        "#[trailing] fn foo(#[noescape] body:fn()->i64)->i64{return body();}fn main()->i64{return foo() {true};}",
        "#[trailing] fn foo(#[noescape] body:fn()->i64)->i64{return body;}",
        "fn main()->i64{return (0..3).map { |x| x*x }.sum();}",
        "fn main()->i64{return (0..3).fold(0) { a,x -> a+x };}",
        "fn main()->i64{return (0..3).filter { |x| x<2 }.sum();}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
}

#[test]
fn statements_and_captures_preserve_source_order() {
    let src = "#[trailing] fn panel(#[noescape] body:fn()->i64)->i64{return body();}
      fn main()->i64{let mut n=1;let _=panel() { n=n+1; n };return n+panel(){n=9;n};}";
    assert_eq!(result(src), Value::I64(11));
    let src = "#[trailing] fn panel(#[noescape] body:fn()->i64)->i64{return body();}
      fn main()->i64{let mut n=0;for i in 0..4{let _=panel() {n=n+i;n};}return n;}";
    assert_eq!(result(src), Value::I64(6));
}

#[test]
fn parameter_types_flow_from_trailing_signatures() {
    assert_eq!(
        result(include_str!("../../../examples/window.tyl")),
        Value::I64(608)
    );
    let src = r#"
        #[trailing] fn twice(#[noescape] body:fn(i64,bool)->i64)->i64 {
            return body(1,true)+body(2,false);
        }
        #[trailing] fn inner(#[noescape] body:fn(i64)->i64)->i64 {return body(10);}
        fn main()->i64 {
            let n = 5;
            return twice() |x, first| {
                if first {return inner() |y| {x+y+n};}
                x
            };
        }"#;
    assert_eq!(result(src), Value::I64(18));
    let src =
        "#[trailing] fn run(#[noescape] body:fn(i64,i64)->i64)->i64{return body(1,body(2,3));}
        fn main()->i64{return run() |x,y| {x*10+y};}";
    assert_eq!(result(src), Value::I64(33));
}
#[test]
fn reject_incompatible_callback_signatures() {
    for call in [
        "foo() {1}",
        "foo() |x,y| {1}",
        "foo() { |x| x }",
        "foo() |x| {x=true;1}",
        "foo() |x| {x+1}",
        "foo() |x| {x}",
    ] {
        let src = format!(
            "#[trailing] fn foo(#[noescape] body:fn(bool)->i64)->i64{{return body(true);}}fn main()->i64{{return {call};}}"
        );
        assert!(compile(src.as_bytes()).is_err(), "{call}");
    }
    for src in [
        "fn foo()->i64{return 1;}fn main()->i64{return foo() |x| {x};}",
        "#[trailing] fn f(#[noescape] body:fn(bool)->i64)->i64{return body(1);}",
        "#[trailing] fn f(#[noescape] body:fn(bool)->i64)->i64{return body();}",
        "#[trailing] fn f(#[noescape] body:fn(i64,i64)->i64)->i64{return body(1,2);}fn main()->i64{return f() |x,x| {x};}",
        "#[trailing] fn f(#[noescape] body:fn(Type<i64>)->i64)->i64{return body(f64);}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn concrete_methods_accept_typed_trailing_blocks() {
    let source = r#"
        struct Panel { value: i64 }
        impl Panel {
            fn add(self, n: i64) -> Panel { return Panel { value: self.value + n }; }
            #[trailing]
            fn show(self, offset: i64, #[noescape] body: fn(i64) -> i64) -> i64 {
                return body(self.value + offset);
            }
        }
        fn main() -> i64 {
            let p = Panel { value: 10 };
            let extra = 7;
            return p.add(20).show(5) |value| { value + extra };
        }
    "#;
    assert_eq!(result(source), Value::I64(42));
    assert!(compile(source.replace("#[trailing]", "").as_bytes()).is_err());
    let explicit = source.replace(
        ".show(5) |value| { value + extra }",
        ".show(5, |value| { value + extra })",
    );
    assert_eq!(result(&explicit), Value::I64(42));
    assert_eq!(result(&explicit.replace("#[trailing]", "")), Value::I64(42));
}

#[test]
fn trailing_method_defaults_and_labels_skip_the_receiver() {
    let src = r#"
        struct Panel { value: i64 }
        impl Panel {
            #[trailing]
            fn show(self, a:i64 = 2, b:i64 = 3, #[noescape] body:fn(i64)->i64)->i64 {
                body(self.value + a * 10 + b)
            }
        }
        fn main()->i64 {
            let p=Panel { value: 1 };
            p.show(b: 4) |v| { v }
        }
    "#;
    assert_eq!(result(src), Value::I64(25));
    assert_eq!(result(&src.replace("b: 4", "")), Value::I64(24));
    assert_eq!(result(&src.replace("b: 4", "b: 5, a: 3")), Value::I64(36));
    assert!(compile(src.replace("b: 4", "self: p").as_bytes()).is_err());
}

#[test]
fn block_calls_are_self_delimiting_statements() {
    let src = r#"
        #[trailing] fn panel(#[noescape] body:fn()->void) { body(); }
        struct Row { id:i64 }
        impl Row {
            #[trailing] fn show(self, #[noescape] body:fn(i64)->void) { body(self.id); }
        }
        fn main()->i64 {
            let mut n=0;
            let row=Row {id:2};
            panel() {
                row.show() |x| { n=n+x; }
                panel() { n=n+1; }
            }
            if true { panel() { n=n+4; } }
            if false { panel() {} } else { panel() { n=n+8; } }
            for i in 0..2 { panel() { n=n+1; } }
            panel() { if true { n=n+16; } else { row.show() |_| {} } }
            panel() { if false { panel() {} } else { n=n+32; } };
            n
        }
    "#;
    assert_eq!(result(src), Value::I64(65));
}

#[test]
fn implicit_block_terminator_preserves_value_rules() {
    let header = "#[trailing] fn get(#[noescape] body:fn()->i64)->i64 { body() }";
    assert_eq!(
        result(&format!("{header} fn main()->i64 {{ get() {{ 42 }} }}")),
        Value::I64(42)
    );
    for body in [
        "get() { 1 } 42",
        "if true { get() { 1 } } 42",
        "let n=get() { 1 } n",
        "return get() { 1 }",
        "if true { get() { 1 } } else {}",
        "if true {} else { get() { 1 } }",
    ] {
        assert!(
            compile(format!("{header} fn main()->i64 {{ {body} }}").as_bytes()).is_err(),
            "{body}"
        );
    }
    assert!(compile(b"fn plain(){} fn main(){ plain() plain(); }").is_err());
}

#[test]
fn expression_continuations_take_priority_over_block_terminators() {
    let header = "#[trailing] fn get(#[noescape] body:fn()->i64)->i64 { body() }";
    for expr in [
        "get() { 43 }\n- 1",
        "if true { get() { 43 } } else { get() { 0 } }\n- 1",
        "if false { get() { 1 } } else if true { get() { 43 } } else { get() { 0 } } - 1",
    ] {
        assert_eq!(
            result(&format!("{header} fn main()->i64 {{ {expr} }}")),
            Value::I64(42)
        );
    }
    let panel = "#[trailing] fn panel(#[noescape] body:fn()->void) { body(); }";
    for next in ["(42)", "-42", "[42].len()"] {
        let src = format!("{panel} fn main()->i64 {{ panel() {{}}\n{next} }}");
        assert!(compile(src.as_bytes()).is_err(), "{src}");
        assert!(
            compile(src.replace("}\n", "};\n").as_bytes()).is_ok(),
            "{src}"
        );
    }
}
