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

#[test]
fn host_extension_reads_address_syntax_and_grants_a_typed_import() {
    use std::sync::Arc;
    use tyle_compiler::extension::Expression;
    use tyle_vm::{Frame, Slot, Trap, Value, Vm};

    struct InspectOutput;
    impl Extension for InspectOutput {
        const ATTRIBUTE: &'static str = "inspect_output";
        type Artifact = (String, Type);
        fn extract(&self, f: FunctionView<'_>) -> Result<Self::Artifact, Diagnostic> {
            let Statement::Discard(call) = &f.body[1].kind else {
                panic!("expected discarded call")
            };
            let Expression::Call(name, args) = &call.kind else {
                panic!("expected host call")
            };
            assert!(matches!(
                args[0].kind,
                Expression::Address { writable: true, .. }
            ));
            Ok((name.to_string(), args[0].ty().unwrap()))
        }
    }
    let mut compiler = Compiler::default();
    compiler.register(InspectOutput).unwrap();
    let (module, artifacts) = compiler
        .compile(
            r#"
        import fn revise(out:&mut i64)->bool;
        #[inspect_output]
        fn main()->i64{
            let mut n=41;
            let _=revise(&mut n);
            n
        }
    "#,
        )
        .unwrap();
    let (name, ty) = artifacts.get::<InspectOutput>("main").unwrap();
    let module = Arc::new(module);
    let mut slots = vec![Slot::default(); module.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let shared = module.clone();
    vm.runtime
        .grant(name, &[*ty], Type::Bool, 5, move |heap, args| {
            let types = shared.registry();
            let out = args[0];
            assert_eq!(
                heap.write_ref(types, out, Value::Bool(true), &mut 100),
                Err(Trap::SignatureMismatch)
            );
            assert_eq!(
                heap.read_ref(types, Value::I64(0), &mut 0),
                Err(Trap::SignatureMismatch)
            );
            assert_eq!(heap.read_ref(types, out, &mut 0)?, Value::I64(41));
            heap.write_ref(types, out, Value::I64(42), &mut 100)?;
            Ok(Value::Bool(true))
        });
    assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(42)));
}

#[cfg(feature = "incremental")]
#[test]
fn incremental_extraction_has_fresh_annotations() {
    let mut compiler = Compiler::default();
    let calls = Rc::new(Cell::new(0));
    compiler.register(Observe(calls.clone())).unwrap();
    let mut project = tyle_compiler::Project::incremental();
    for prefix in ["", "// edit\n"] {
        let source =
            format!("{prefix}fn helper()->i64{{42}} #[observe] fn view()->i64{{helper()}}");
        let (_, artifacts) = compiler.compile_in(&mut project, source).unwrap();
        assert_eq!(artifacts.get::<Observe>("view").unwrap(), "i64");
    }
    assert_eq!(calls.get(), 2);
    assert_eq!(project.incremental_stats().checked, 2);
}

#[test]
fn vfs_preserves_extension_attributes() {
    let fs = tyle_compiler::vfs::MemoryFs::new();
    fs.insert(
        "main.tyl",
        r#"import "local/dep"; #[observe] fn run()->i64{dep::answer()}"#,
    )
    .unwrap();
    fs.insert("dep.tyl", "pub fn answer()->i64{42}").unwrap();
    let mut compiler = Compiler::default();
    let hits = Rc::new(Cell::new(0));
    compiler.register(Observe(hits.clone())).unwrap();
    let (_, artifacts) = compiler.compile_vfs(&fs, "main.tyl").unwrap();
    assert_eq!(artifacts.get::<Observe>("run").unwrap(), "i64");
    assert_eq!(hits.get(), 1);
}
