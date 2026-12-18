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
        "fn f(c:Cell<Array<i64>>){let _=c.push(true);}",
        "fn f(c:Cell<Array<bool>>){let _=c.insert_unique(true);}",
        "fn f(c:Cell<i64>){let _=c.remove_value(1);}",
        "#[pure] fn f(c:Cell<Array<i64>>)->bool{c.insert_unique(1)}",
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

#[test]
fn array_edits_preserve_snapshots_and_rollback_across_collections() {
    let m=compile(br#"
        fn make()->Cell<Array<i64>>{
            let original=Array<i64>(1,2);
            let c=Cell<Array<i64>>(original);
            let _=c.push(3);
            let before=c.get();
            let _=c.push(4);
            if !c.remove_value(2) || c.remove_value(2) || c.insert_unique(3) {let _=1/0;}
            if !c.insert_unique(5) || original.len()!=2 || before.len()!=3 || before.get(1)!=2 {let _=1/0;}
            c
        }
        fn grow(c:Cell<Array<i64>>){
            let _=c.remove_value(1);
            for i in 6..256 {let _=c.push(i);}
        }
        fn read(c:Cell<Array<i64>>)->Array<i64>{c.get()}
    "#).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime.heap.enable_incremental_gc();
    let c = vm.call("make", &[], 10000).unwrap();
    let root = vm.persist(c).unwrap();
    let saved = vm.call("read", &[c], 10000).unwrap();
    let snapshot = vm.persist(saved).unwrap();
    let expected = [1, 3, 4, 5].map(Value::I64);
    for commit in [false, true] {
        vm.runtime.heap.begin_cell_edits().unwrap();
        vm.call("grow", &[*root], 100000).unwrap();
        vm.runtime.collect(&[]);
        vm.runtime.heap.finish_cell_edits(commit).unwrap();
        vm.runtime.collect(&[]);
        let now = vm.call("read", &[c], 10000).unwrap();
        assert_eq!(vm.runtime.heap.values(*snapshot).unwrap(), expected);
        let values = vm.runtime.heap.values(now).unwrap();
        if commit {
            assert_eq!(values.len(), 253);
            assert_eq!(values.last(), Some(&Value::I64(255)));
        } else {
            assert_eq!(values, expected);
        }
    }
    let mut fuel = 5;
    assert_eq!(
        vm.runtime.invoke(
            m.registry(),
            &Native::CellRemoveValue,
            &[c, Value::I64(3)],
            &mut fuel
        ),
        Err(Trap::OutOfFuel)
    );
    let now = vm.call("read", &[c], 10000).unwrap();
    assert_eq!(vm.runtime.heap.values(now).unwrap()[0], Value::I64(3));
}

#[test]
fn reused_struct_and_array_payloads_trace_references_and_bound_allocations() {
    let m = compile(
        br#"
        struct Row { title:str }
        fn make()->Cell<Row>{Cell<Row>(Row{title:"initial"})}
        fn write(c:Cell<Row>,s:str)->bool{c.set(Row{title:s});true}
        fn title(c:Cell<Row>)->str{c.get().title}
        fn rows()->Cell<Array<Row>>{
            let c=Cell<Array<Row>>(Array<Row>());
            for i in 0..128 {let _=c.push(Row{title:"row ${i}"});}
            c
        }
        fn last(c:Cell<Array<Row>>)->str{c.get().get(127).title}
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime.heap.enable_incremental_gc();
    let c = vm.call("make", &[], 10000).unwrap();
    let _root = vm.persist(c).unwrap();
    let old = vm.runtime.heap.text("old").unwrap();
    let new = vm.runtime.heap.text("new").unwrap();
    vm.call("write", &[c, old], 10000).unwrap();
    let snapshot = vm
        .runtime
        .invoke(m.registry(), &Native::CellGet, &[c], &mut 1000)
        .unwrap();
    let before = vm.runtime.heap.live();
    for _ in 0..100 {
        vm.call("write", &[c, new], 10000).unwrap();
    }
    assert_eq!(vm.runtime.heap.live(), before);
    assert_eq!(vm.runtime.heap.values(snapshot).unwrap()[1], old);
    vm.runtime.heap.begin_cell_edits().unwrap();
    vm.call("write", &[c, old], 10000).unwrap();
    vm.runtime.collect(&[]);
    vm.runtime.heap.finish_cell_edits(false).unwrap();
    vm.set_auto_gc(true);
    let rows = vm.call("rows", &[], 1_000_000).unwrap();
    vm.runtime.collect(&[rows]);
    let last = vm.call("last", &[rows], 10000).unwrap();
    assert_eq!(vm.runtime.heap.as_str(last), Ok("row 127"));
    assert_eq!(vm.call("title", &[c], 10000).unwrap(), new);
}
