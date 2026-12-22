use tyle_compiler::{Project, bundle::Bundle};
use tyle_vm::{Frame, Slot, Value, Vm};

fn shake(src: &str, roots: &[&str]) -> Bundle {
    let mut project = Project::default();
    Bundle::file(&mut project, src.as_bytes())
        .unwrap()
        .tree_shake(&mut project, roots)
        .unwrap()
}

#[test]
fn folded_calls_and_callbacks_keep_their_source_dependencies() {
    let b = shake(
        r#"
        #[pure] fn twice(n:i64)->i64{n*2}
        fn apply(f:fn(i64)->i64,v:i64)->i64{ f(v) }
        fn add_two(n:i64)->i64{n+2}
        #[pure] fn dead(n:i64)->i64{n+1}
        fn main()->i64{apply(add_two,twice(20))}
        #[test] fn not_for_release()->bool{dead(1)==2}
    "#,
        &[],
    );
    let src = b.single_source().unwrap();
    assert!(src.contains("fn twice") && src.contains("fn add_two"));
    assert!(!src.contains("dead") && !src.contains("#[test]"));
    let m = b.compile(&mut Project::default(), true).unwrap();
    let mut slots = [Slot::default(); 256];
    let mut stack = [Frame::default(); 32];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut stack).call("main", &[], 1000),
        Ok(Value::I64(42))
    );
}

#[test]
fn dead_host_imports_are_removed_from_source_and_linkage() {
    let src = include_str!("../../../examples/inspect.tyl");
    let b = shake(src, &["main"]);
    let text = b.single_source().unwrap();
    assert!(text.contains("translate") && text.contains("image"));
    for unused in ["upload", "private.txt", "unused"] {
        assert!(!text.contains(unused));
    }
    let module = b.compile(&mut Project::default(), true).unwrap();
    assert_eq!(module.functions().len(), 4);
}

#[test]
fn direct_native_operations_and_recursive_calls_survive() {
    let b = shake(
        r#"
        #[suspend] import fn fetch(n:i64)->i64;
        import fn release(n:i64);
        #[suspend] import fn ignore(n:i64)->i64;
        fn f(x:i64)->i64{ if x<1{return 0;} f(x-1)+1 }
        fn dead_a()->i64{dead_b()}
        fn dead_b()->i64{dead_a()}
        fn main()->i64{defer release(1); select {x=fetch(1)=>f(x),else=>0}}
    "#,
        &[],
    );
    let src = b.single_source().unwrap();
    assert!(src.contains("fn fetch") && src.contains("fn release") && src.contains("fn f("));
    assert!(!src.contains("ignore") && !src.contains("dead_"));
}
