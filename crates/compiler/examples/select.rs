//! The host supplies two capabilities. Both may suspend and either may win.
use tyle_vm::{Frame, HostResult, Slot, Step, Type, Value, Vm};

fn main() {
    let module = tyle_compiler::compile(
        br#"
        #[suspend] import fn read() -> str;
        #[suspend] import fn tick() -> i64;

        fn main() -> str {
            let message = spawn read();
            loop {
                select {
                    text = message => break text,
                    n = tick() => { yield n; },
                }
            }
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("read", &[], Type::Str, 1, |_, _, _| Ok(HostResult::Pending));
    vm.runtime
        .grant_suspend("tick", &[], Type::I64, 1, |_, _, _| {
            Ok(HostResult::Ready(Value::I64(1)))
        });
    let mut task = vm.task("main", &[], 500);
    // A real event loop would obtain the ID from the read callback.
    assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(1))))));
    let id = task.pending().next().unwrap();
    let text = task.text("hello").unwrap();
    task.complete(id, Ok(text)).unwrap();
    let Step::Returned(result) = task.next().unwrap().unwrap() else {
        panic!("expected a message")
    };
    println!("{}", task.runtime().heap.as_str(result).unwrap());
}
