//! A host event loop with one asynchronous capability. The VM stays on
//! the caller's thread. Only owned request data crosses the thread boundary.
use std::sync::mpsc;
use tyle_vm::{Frame, HostResult, Slot, Step, Trap, Type, Value, Vm};

fn main() {
    let module = tyle_compiler::compile(
        br#"
        #[suspend] import fn lookup(key: str) -> i64;
        fn load()->i64{return lookup("answer")+1;}
        fn main()->i64{return load();}
    "#,
    )
    .unwrap();
    let (send, receive) = mpsc::channel();
    let mut slots = [Slot::default(); 64];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime.grant_suspend(
        "lookup",
        &[Type::Str],
        Type::I64,
        5,
        move |heap, args, id| {
            let key = heap.as_str(args[0])?.to_owned();
            let sender = send.clone();
            std::thread::spawn(move || {
                let result = if key == "answer" {
                    Ok(Value::I64(41))
                } else {
                    Err(Trap::HostError)
                };
                let _ = sender.send((id, result));
            });
            Ok(HostResult::Pending)
        },
    );
    let mut task = vm.task("main", &[], 100);
    loop {
        if task.is_waiting() {
            let (id, result) = receive.recv().unwrap();
            task.complete(id, result).unwrap();
        }
        // Tiny slices demonstrate a host scheduling point even before I/O.
        match task.resume(2).unwrap().unwrap() {
            Step::TimeSliceExpired => std::thread::yield_now(),
            Step::Returned(Value::I64(n)) => {
                println!("{n}");
                break;
            }
            Step::Pending(_) | Step::Waiting => {}
            other => panic!("unexpected event {other:?}"),
        }
    }
}
