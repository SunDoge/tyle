//! One-shot scripts with no host bindings. Each suite chooses its own limits.
use tyle_vm::{Frame, Slot, Trap, Value, Vm};

#[track_caller]
pub fn run_main<const DEPTH: usize>(source: &str, fuel: u64) -> Result<Value, Trap> {
    let module =
        tyle_compiler::compile(source.as_bytes()).unwrap_or_else(|e| panic!("{e} in {source}"));
    let mut slots = vec![Slot::default(); module.slots_for_depth(DEPTH).unwrap()];
    let mut frames = [Frame::default(); DEPTH];
    Vm::new(&module, &mut slots, &mut frames)
        .call("main", &[], fuel)
        .map_err(|e| e.trap)
}
