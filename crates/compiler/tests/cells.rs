use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn aliases_and_closures_share_the_same_cell() {
    let m = compile(include_bytes!("../../../examples/cells.tyl")).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let result = Vm::new(&m, &mut slots, &mut [Frame::default(); 8])
        .call("main", &[], 10000)
        .unwrap();
    assert_eq!(result, Value::I64(42));
}

#[test]
fn check_cell_types_and_effects() {
    for source in [
        "fn f(){let _=Cell<i64>();}",
        "fn f(){let _=Cell<i64>(true);}",
        "fn f(c:Cell<i64>){c.set(false);}",
        "fn f(c:Cell<i64>)->bool{c.get()}",
        "fn f(c:Cell<i64>)->i64{c.get(1)}",
        "#[pure] fn f(c:Cell<i64>)->i64{c.get()}",
        "#[pure] fn f(c:Cell<i64>){c.set(1);}",
        "#[pure] fn f()->Cell<i64>{Cell<i64>(1)}",
    ] {
        assert!(compile(source.as_bytes()).is_err(), "{source}");
    }
    let (types, mut ir) = compile(b"fn f(c:Cell<i64>,x:i64){c.set(x);}")
        .unwrap()
        .into_ir();
    let args = ir[0]
        .code
        .iter_mut()
        .find_map(|i| match &mut i.op {
            Op::Native(_, Native::CellSet, args) => Some(args),
            _ => None,
        })
        .unwrap();
    args[1] = args[0];
    assert!(verify_with(types, ir).is_err());
}

#[test]
fn trace_edits_across_gc_and_collect_unrooted_cycles() {
    let m = compile(
        br#"
    fn make(s:str)->Cell<str>{Cell<str>(s)}
    fn read(c:Cell<str>)->str{c.get()}
    fn write(c:Cell<str>,s:str){c.set(s);}
    fn cycle()->Cell<fn()->i64>{
        let c=Cell<fn()->i64>([] || 1);
        c.set([c] || {let _=c.get();42});
        c
    }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let old = vm.runtime.heap.text("old").unwrap();
    let weak = vm.persist(old).unwrap().downgrade();
    let c = vm.call("make", &[old], 10000).unwrap();
    let _root = vm.persist(c).unwrap();
    vm.runtime.heap.enable_incremental_gc();
    vm.runtime.heap.begin_cell_edits().unwrap();
    for s in ["one", "two"] {
        let v = vm.runtime.heap.text(s).unwrap();
        vm.call("write", &[c, v], 10000).unwrap();
        vm.runtime.collect(&[]);
    }
    vm.runtime.heap.finish_cell_edits(false).unwrap();
    assert_eq!(vm.call("read", &[c], 10000).unwrap(), old);
    let new = vm.runtime.heap.text("new").unwrap();
    vm.call("write", &[c, new], 10000).unwrap();
    for _ in 0..16 {
        for _ in 0..96 {
            vm.runtime.heap.text("garbage").unwrap();
        }
        vm.runtime.collect_if_needed(&[]);
    }
    assert!(vm.runtime.heap.incremental_steps() > 0);
    let cycle = vm.call("cycle", &[], 10000).unwrap();
    let dead = vm.persist(cycle).unwrap().downgrade();
    vm.runtime.collect(&[]);
    assert_eq!(dead.get(&vm), None);
    assert_eq!(weak.get(&vm), None);
    assert_eq!(vm.call("read", &[c], 10000).unwrap(), new);
}
