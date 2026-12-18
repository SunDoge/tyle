use tyle::{
    Type, Value, Vm,
    signals::{self, ReactiveVm},
    vm::{Frame, Slot},
};

fn main() {
    let module = signals::compile(
        r#"
        import fn display(label:str)->bool;
        fn mount()->Signal<i64> {
            let count=signal(0);
            let doubled=computed([count] || count.get()*2);
            let _=effect([doubled] || {
                let _=display("Double: ${doubled.get()}");
            });
            count
        }
        fn increment(count:Signal<i64>) {
            batch([count] || {
                count.update([] |n| n+1);
                count.update([] |n| n+1);
            });
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(32).unwrap()];
    let mut frames = [Frame::default(); 32];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime
        .grant("display", &[Type::Str], Type::Bool, 10, |heap, args| {
            println!("{}", heap.as_str(args[0])?);
            Ok(Value::Bool(true))
        });
    let mut vm = ReactiveVm::new(vm, 32).unwrap();
    let count = vm.call("mount", &[], 10000).unwrap();
    let count = vm.persist(count).unwrap();
    vm.collect(&[]).unwrap();
    vm.call("increment", &[*count], 10000).unwrap();
}
