//! cargo run -q -p tyle --example bindings
use tyle::{
    Module, Tyle, Vm,
    vm::{Frame, Slot},
};

#[derive(Tyle)]
struct Request {
    base: i64,
    label: String,
}

#[tyle::export]
fn score(req: Request) -> i64 {
    req.base.saturating_add(req.label.chars().count() as i64)
}

fn main() {
    let source = [
        Request::declaration(),
        score::declaration(),
        include_str!("../../../examples/bindings.tyl").into(),
    ]
    .join("\n");
    let module = Module::compile(source).unwrap();
    let run = module.function::<(Request,), i64>("run").unwrap();
    let mut frames = [Frame::default(); 8];
    let mut slots = vec![Slot::default(); module.slots_for_depth(frames.len()).unwrap()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    score::grant(&module, &mut vm.runtime, 10).unwrap();
    vm.runtime.link(&module).unwrap();
    let req = Request {
        base: 40,
        label: "你好".into(),
    };
    let answer = run.call(&mut vm, (req,), 1000).unwrap();
    assert_eq!(answer, 42);
    println!("{answer}");
}
