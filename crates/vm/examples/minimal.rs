mod common;
use tyle_vm::*;
fn main() {
    let m = common::sum();
    let mut slots = [Slot::default(); 4];
    let mut frames = [Frame::default(); 1];
    let result = Vm::new(&m, &mut slots, &mut frames).call("main", &[], 98);
    assert!(matches!(result, Ok(Value::I64(45))));
}
