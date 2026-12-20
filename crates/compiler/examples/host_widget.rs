//! Run with cargo run -p tyle-compiler --example host_widget
use tyle_vm::*;

trait Draw: Send + Sync {
    fn draw(&self, scale: i64) -> i64;
}
struct Button;
struct Label;
impl Draw for Button {
    fn draw(&self, scale: i64) -> i64 {
        21 * scale
    }
}
impl Draw for Label {
    fn draw(&self, scale: i64) -> i64 {
        10 + scale
    }
}

fn main() {
    let widgets: [Box<dyn Draw>; 2] = [Box::new(Button), Box::new(Label)];
    let module =
        tyle_compiler::compile(include_bytes!("../../../examples/host_widget.tyl")).unwrap();
    let widget = HostPtr::<Box<dyn Draw>>::bind(module.registry(), "RustWidget").unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    widget.grant(
        &mut vm.runtime,
        "RustWidget.draw",
        &[Type::I64],
        Type::I64,
        10,
        |object, _, args| {
            let [Value::I64(scale)] = args else {
                return Err(Trap::SignatureMismatch);
            };
            Ok(Value::I64(object.draw(*scale)))
        },
    );
    vm.runtime.link(&module).unwrap();
    for (object, expected) in widgets.iter().zip([42, 12]) {
        let handle = widget.borrow(&mut vm.runtime.heap, object).unwrap();
        let result = vm.call("paint", &[handle], 1000).unwrap();
        assert_eq!(result, Value::I64(expected));
        println!("{result:?}");
        widget.revoke(&mut vm.runtime.heap, handle).unwrap();
        vm.runtime.collect(&[]);
    }
}
