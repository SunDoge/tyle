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
    let inputs = instances
        .iter_mut()
        .map(|vm| c.inputs(&mut vm.runtime))
        .collect::<Vec<_>>();
    c.report(
        start,
        |i| {
            let mut reserved = 0;
            for (vm, roots) in instances.iter_mut().zip(&inputs) {
                let args = roots
                    .as_ref()
                    .map_or(&[][..], |a| std::slice::from_ref(&a[i % 2]));
                let v = vm.call("main", args, FUEL).unwrap();
                assert_eq!(v, c.expected(i));
                reserved += vm.runtime.heap.reserved();
                vm.runtime
                    .collect_if_needed(roots.as_ref().map_or(&[][..], |a| a));
            }
            reserved
        },
        0,
    );
}
