use tyle_compiler::compile;
use tyle_vm::*;
const EXAMPLE: &str = include_str!("../../../examples/iterator.tyl");
fn run(src: &str, fuel: u64) -> Result<Value, Trap> {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e} in {src}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    Vm::new(&m, &mut slots, &mut frames)
        .call("main", &[], fuel)
        .map_err(|e| e.trap)
}
#[test]
fn concrete_and_interface_cursors() {
    assert_eq!(run(EXAMPLE, 5000), Ok(Value::I64(12)));
    let generic = EXAMPLE.replace(
        "fn total(it: Iterator<i64>)",
        "fn total<I: Iterator<i64>>(it: I)",
    );
    assert_eq!(run(&generic, 5000), Ok(Value::I64(12)));
    assert!(
        compile(
            generic
                .replace("Iterator<i64>", "Iterator<bool>")
                .as_bytes()
        )
        .is_err()
    );
    let src = EXAMPLE.replace(
        "total(counter)",
        r#"let mut result=0;
        for n in counter {
            if n==2 {continue;}
            if n==4 {break;}
            result=result+n;
        }
        result*10+counter.next().unwrap_or(0)"#,
    );
    assert_eq!(run(&src, 5000), Ok(Value::I64(41)));
}
#[test]
fn next_is_lazy_and_metered() {
    let src = EXAMPLE.replace(
        "let value = self.current;",
        "if self.current==2 {let _=1/0;} let value=self.current;",
    );
    for expression in [
        "counter.take(1).sum()",
        "counter.find(|n|n==1).unwrap_or(0)",
        "if counter.any(|n|n==1) {1} else {0}",
    ] {
        assert_eq!(
            run(&src.replace("total(counter)", expression), 5000),
            Ok(Value::I64(1))
        );
    }
    assert_eq!(run(&src, 5000), Err(Trap::DivisionByZero));
    assert_eq!(
        run(
            &EXAMPLE
                .replace("value + 1", "value")
                .replace(".take(4)", ""),
            5000
        ),
        Err(Trap::OutOfFuel)
    );
}
#[test]
fn mutation_and_iteration_must_be_well_typed() {
    for src in [
        EXAMPLE.replace("let mut counter", "let counter"),
        EXAMPLE.replace("next(mut self)", "next(self)"),
        EXAMPLE.replace("Iterator<i64>", "Iterator<bool>"),
        EXAMPLE.replace(".take(4)", ".rev()"),
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}")
    }
    for src in [
        "struct S{} impl S{fn next(self)->i64{1}} fn f(s:S){for n in s{}}",
        "struct S{} impl S{fn next(self,x:i64)->Option<i64>{Option<i64>::None}} fn f(s:S){for n in s{}}",
    ] {
        assert!(compile(src.as_bytes()).is_err());
    }
}

#[test]
fn prelude_iterator_and_generic_assertions() {
    let src = EXAMPLE.replacen(
        "interface Iterator<T> {\n    fn next(mut self) -> Option<T>;\n}",
        "#[implements(Iterator<i64>)]",
        1,
    );
    assert_eq!(run(&src, 5000), Ok(Value::I64(12)));
    assert!(
        compile(
            src.replace("implements(Iterator<i64>)", "implements(Iterator<bool>)")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn generic_interface_composition_and_dependent_bounds() {
    let src = r#"
    interface Reader<T>{ fn read(self)->T; }
    interface Source<T>:Reader<T>{ fn ready(self)->bool; }
    #[implements(Source<i64>)]
    struct Number{v:i64}
    impl Number{fn read(self)->i64{self.v} fn ready(self)->bool{true}}
    fn extract<T,S:Source<T>>(s:S)->T{s.read()}
    fn main()->i64{extract::<i64,Number>(Number{v:42})}
    "#;
    assert_eq!(run(src, 5000), Ok(Value::I64(42)));
    assert!(compile(src.replace("extract::<i64", "extract::<bool").as_bytes()).is_err());
}

#[test]
fn mutable_interface_receiver_preserves_updated_state() {
    let src = EXAMPLE.replace(
        "it.filter(|n| n != 3).take(4).sum()",
        r#"
        let mut cursor = it;
        let first = cursor.next().unwrap_or(0);
        let second = cursor.next().unwrap_or(0);
        first * 10 + second
    "#,
    );
    assert_eq!(run(&src, 5000), Ok(Value::I64(12)));
}
