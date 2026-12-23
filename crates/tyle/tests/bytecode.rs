#![cfg(feature = "bytecode")]
use tyle::{
    Module, Type, Value, Vm,
    ir::{self, Function, Instruction, Op, Span},
    vm::{Frame, Slot},
};

fn run(module: &Module) {
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 100).unwrap(), Value::I64(42));
}

#[test]
fn load_without_source_compiler() {
    let ins = |op| Instruction {
        op,
        span: Span { start: 0, end: 1 },
    };
    let mut registry = tyle::Registry::default();
    registry.expose("main").unwrap();
    let ir = ir::verify_with(
        registry,
        Box::new([Function {
            name: "main".into(),
            params: 0,
            result: Type::I64,
            regs: Box::new([Type::I64]),
            code: Box::new([ins(Op::Const(0, Value::I64(42))), ins(Op::Return(0))]),
        }]),
    )
    .unwrap();
    let mut bytes = ir.to_bytecode().unwrap();
    let loaded = Module::from_bytecode(&bytes).unwrap();
    run(&loaded);
    #[tyle::import]
    trait Entry {
        fn main() -> i64;
    }
    let entry = Entry::new(&loaded).unwrap();
    drop(loaded);
    assert_eq!(entry.main().unwrap(), 42);
    for n in 0..bytes.len() {
        assert!(Module::from_bytecode(&bytes[..n]).is_err());
    }
    bytes.push(0);
    assert!(Module::from_bytecode(&bytes).is_err());
    bytes.pop();
    bytes[0] ^= 1;
    assert!(Module::from_bytecode(&bytes).is_err());
    bytes[0] ^= 1;
    // Final return operand precedes the two single-byte span offsets.
    let n = bytes.len();
    bytes[n - 3] = 1;
    assert!(matches!(
        Module::from_bytecode(&bytes),
        Err(ir::ImageError::Verification { .. })
    ));
}

#[cfg(feature = "compiler")]
#[test]
fn restore_named_types_and_methods() {
    let original = Module::compile(
        "
        struct Item { n: i64 }
        impl Item { fn get(self) -> i64 { self.n } }
        pub fn main() -> i64 { let x = Item { n: 42 }; x.get() }
    ",
    )
    .unwrap();
    let bytes = original.to_bytecode().unwrap();
    let loaded = Module::from_bytecode(&bytes).unwrap();
    let id = loaded.registry().lookup("Item").unwrap();
    assert_ne!(Some(id), original.registry().lookup("Item"));
    assert!(loaded.registry().methods(id).any(|m| m.name == "get"));
    assert_eq!(bytes, loaded.to_bytecode().unwrap());
    run(&loaded);
}

#[cfg(feature = "compiler")]
#[test]
fn preserve_json_defaults_and_validation() {
    let original = Module::compile(include_str!("../../../examples/standard.tyl")).unwrap();
    let loaded = Module::from_bytecode(&original.to_bytecode().unwrap()).unwrap();
    let mut slots = vec![Slot::default(); loaded.slots_for_depth(16).unwrap()];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&loaded, &mut slots, &mut frames);
    let value = vm.call("main", &[], 20_000).unwrap();
    assert_eq!(
        vm.runtime.heap.as_str(value).unwrap(),
        "localhost:443, localhost:8080"
    );
}

#[cfg(feature = "compiler")]
#[test]
fn large_generated_sdk_round_trips() {
    use std::fmt::Write;
    let mut source = String::new();
    for i in 0..8192 {
        writeln!(source, "pub fn method_{i}() -> i64 {{ 42 }}").unwrap();
    }
    writeln!(source, "pub fn main() -> i64 {{ method_{}() }}", 8191).unwrap();
    let module = Module::compile(&source).unwrap();
    run(&module);
    run(&Module::from_bytecode(&module.to_bytecode().unwrap()).unwrap());
}

#[cfg(feature = "compiler")]
#[test]
fn reference_permissions_and_projections_round_trip() {
    let original=Module::compile("struct S{x:i64} fn read(p:&i64)->i64{p.*} pub fn main()->i64{let mut s=S{x:41};let p=&mut s.x;p.*+=1;read(p)}").unwrap();
    let mut bytes = original.to_bytecode().unwrap();
    run(&Module::from_bytecode(&bytes).unwrap());
    bytes[4] = 1;
    assert!(Module::from_bytecode(&bytes).is_err());
}
