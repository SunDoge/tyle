mod common;
use common::*;
use tyle_vm::*;
fn main() {
    let start = std::time::Instant::now();
    let c = case();
    let mut spaces = (0..c.count)
        .map(|_| {
            (
                vec![Slot::default(); c.slots],
                vec![Frame::default(); DEPTH],
            )
        })
        .collect::<Vec<_>>();
    let mut instances = spaces
        .iter_mut()
        .map(|(slots, frames)| {
            let mut vm = Vm::new(&c.m, slots, frames);
            vm.runtime = c.runtime();
            vm
        })
        .collect::<Vec<_>>();
    c.measure(
        start,
        &mut instances,
        0,
        |vm| &mut vm.runtime,
        |vm, args| vm.call("main", args, FUEL),
    );
}
