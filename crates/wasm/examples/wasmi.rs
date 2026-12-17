mod common;
use common::*;
fn main() {
    let start = std::time::Instant::now();
    let c = case();
    let p = tyle_wasm::Program::compile(&c.m, c.slots, DEPTH).unwrap();
    let mut instances = (0..c.count)
        .map(|_| p.instantiate(c.runtime()).unwrap())
        .collect::<Vec<_>>();
    let inputs = instances
        .iter_mut()
        .map(|vm| c.inputs(vm.runtime()))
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
                reserved += vm.runtime().heap.reserved();
                vm.runtime()
                    .collect_if_needed(roots.as_ref().map_or(&[][..], |a| a));
            }
            reserved
        },
        p.bytes,
    );
}
