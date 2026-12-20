mod common;
use common::*;
fn main() {
    let start = std::time::Instant::now();
    let c = case();
    let p = tyle_wasm::Program::compile(&c.m, c.slots, DEPTH).unwrap();
    let mut instances = (0..c.count)
        .map(|_| p.instantiate(c.runtime()).unwrap())
        .collect::<Vec<_>>();
    c.measure(
        start,
        &mut instances,
        p.bytes,
        |vm| vm.runtime(),
        |vm, args| vm.call("main", args, FUEL),
    );
}
