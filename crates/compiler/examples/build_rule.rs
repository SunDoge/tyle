//! The host authorizes one provider and collects declarations. Nothing executes.
use tyle_vm::*;
fn main() {
    let module =
        tyle_compiler::compile_script(include_bytes!("../../../examples/rule.tyl")).unwrap();
    let types = module.registry();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let cpp = types.lookup("CppInfo").unwrap();
    let path = vm.runtime.heap.text("sdk/include").unwrap();
    let provider = vm.runtime.pack(types, cpp, 0, &[path]).unwrap();
    vm.runtime.provide(types, provider).unwrap();
    vm.runtime.allow_actions();
    vm.runtime.enable_recording();
    vm.runtime.link(&module).unwrap();
    assert_eq!(vm.call("main", &[], 10_000), Ok(Value::Bool(true)));
    for declaration in vm.runtime.actions() {
        println!("{} {}", declaration.name, declaration.input);
    }
    vm.runtime.collect(&[]);
}
