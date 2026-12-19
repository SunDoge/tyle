use std::{cell::Cell, rc::Rc};
use tyle_compiler::{
    Diagnostic,
    extension::{Compiler, Extension, FunctionView, Statement},
};
use tyle_vm::Type;

struct Observe(Rc<Cell<usize>>);
impl Extension for Observe {
    const ATTRIBUTE: &'static str = "observe";
    type Artifact = String;
    fn extract(&self, f: FunctionView<'_>) -> Result<String, Diagnostic> {
        self.0.set(self.0.get() + 1);
        let [stmt] = f.body else {
            panic!("expected one expression")
        };
        let Statement::Tail(e) = &stmt.kind else {
            panic!("expected implicit return")
        };
        assert_eq!(e.ty(), Some(f.result.ty));
        assert_eq!(f.module.function(f.name).unwrap().result, f.result.ty);
        Ok(f.module.registry().name(f.result.ty).to_owned())
    }
}
struct Config;
impl Extension for Config {
    const ATTRIBUTE: &'static str = "config";
    type Artifact = String;
    fn extract(&self, f: FunctionView<'_>) -> Result<String, Diagnostic> {
        if f.params.is_empty() && f.result.ty == Type::Bool {
            Ok(f.name.to_owned())
        } else {
            Err(Diagnostic {
                code: "CFG01",
                message: "expected fn() -> bool".into(),
                span: f.span,
            })
        }
    }
}

#[test]
fn host_scoped_typed_outputs_and_checked_bodies() {
    let mut compiler = Compiler::default();
    let calls = Rc::new(Cell::new(0));
    compiler.register(Observe(calls.clone())).unwrap();
    compiler.register(Config).unwrap();
    let source = r##"
        // #[observe] fn ignored() {}
        #[observe] pub fn a()->i32 {42}
        #[config] fn enabled()->bool {true}
        #[observe] fn b()->str {"#[config] fn c() {}"}
    "##;
    assert_eq!(
        tyle_compiler::compile(source.as_bytes())
            .err()
            .unwrap()
            .code,
        "E105"
    );
    let (m, mut artifacts) = compiler.compile(source).unwrap();
    assert_eq!(calls.get(), 2);
    assert_eq!(m.function("a").unwrap().result, Type::I32);
    assert_eq!(artifacts.get::<Observe>("a").unwrap(), "i32");
    assert_eq!(artifacts.get::<Observe>("b").unwrap(), "str");
    assert!(artifacts.take::<Observe>("enabled").is_none());
    assert_eq!(artifacts.take::<Config>("enabled").unwrap(), "enabled");
    assert!(artifacts.get::<Config>("enabled").is_none());
    let (_, empty) = compiler.compile("fn a(){}").unwrap();
    assert!(empty.get::<Observe>("a").is_none());
}

#[test]
fn invalid_programs_do_not_run_extensions() {
    let mut compiler = Compiler::default();
    let calls = Rc::new(Cell::new(0));
    compiler.register(Observe(calls.clone())).unwrap();
    for source in [
        "#[observe] fn ok()->i64 {0} fn bad()->bool {0}",
        "#[observe] fn a()->i64 {true}",
        "#[observe] #[observe] fn a(){}",
        "#[observe] #[pure] fn a(){}",
        "#[pure] #[observe] fn a(){}",
        "#[observe] struct A {x:i64}",
        "#[observe] fn id<T>(x:T)->T{x}",
        "#[observe] import fn x();",
        "#[observe(x)] fn x(){}",
        "#[observe]",
        "fn x(){#[observe] let a=1;}",
    ] {
        assert!(compiler.compile(source).is_err(), "{source}");
    }
    assert_eq!(calls.get(), 0);
}

#[test]
fn reject_attribute_conflicts_and_preserve_original_byte_offsets() {
    struct Reserved;
    impl Extension for Reserved {
        const ATTRIBUTE: &'static str = "pure";
        type Artifact = ();
        fn extract(&self, _: FunctionView<'_>) -> Result<(), Diagnostic> {
            unreachable!()
        }
    }
    let mut compiler = Compiler::default();
    compiler.register(Config).unwrap();
    assert_eq!(compiler.register(Config).unwrap_err().code, "E270");
    assert_eq!(compiler.register(Reserved).unwrap_err().code, "E270");
    let source = "// 测试\n#[config] pub fn bad(x:i64)->bool {true}";
    let error = compiler.compile(source).err().unwrap();
    assert_eq!(error.code, "CFG01");
    assert_eq!(&source[error.span.start..error.span.end], "bad");
}
