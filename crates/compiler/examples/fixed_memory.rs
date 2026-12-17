//! cargo run --locked -p tyle-compiler --example fixed_memory
use tyle_vm::*;

fn main() {
    let module = tyle_compiler::compile(
        br#"
        fn path(base:str)->str {return base+"/main.tyl";}
    "#,
    )
    .unwrap();
    let mut storage = FixedBuffer::<65536>::new();
    let alloc = &storage;
    let runtime = Runtime::from_buffer(
        Limits {
            objects: 128,
            atoms: 8,
            ..Limits::default()
        },
        &alloc,
    )
    .unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, runtime);
    let root = vm.runtime.heap.text("src").unwrap();
    let used = storage.current_offset();
    for _ in 0..1000 {
        let path = vm.call("path", &[root], 100).unwrap();
        assert_eq!(vm.runtime.heap.as_str(path), Ok("src/main.tyl"));
        vm.runtime.collect_if_needed(&[root]);
    }
    assert_eq!(storage.current_offset(), used);
    println!("1000 calls, {} bytes reserved", vm.runtime.heap.reserved());
    drop(vm);
    storage.reset();
}
