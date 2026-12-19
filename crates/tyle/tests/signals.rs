#![cfg(feature = "signals")]
use std::sync::{Arc, Mutex};
use tyle::{
    Module, Trap, Type, Value, Vm,
    signals::{self, ReactiveVm},
    vm::{Frame, Slot},
};

fn probe(source: &str, limit: usize, run: impl Fn(&mut ReactiveVm, &Mutex<Vec<i64>>)) {
    let source = format!("import fn emit(n:i64)->i64;\n{source}");
    with_module(signals::compile(&source).unwrap(), limit, run);
}

fn with_module(module: Module, limit: usize, run: impl FnOnce(&mut ReactiveVm, &Mutex<Vec<i64>>)) {
    let mut slots = vec![Slot::default(); module.slots_for_depth(48).unwrap()];
    let mut frames = [Frame::default(); 48];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let log = Arc::new(Mutex::new(vec![]));
    let events = log.clone();
    vm.runtime
        .grant("emit", &[Type::I64], Type::I64, 1, move |_, a| {
            let Value::I64(n) = a[0] else { unreachable!() };
            events.lock().unwrap().push(n);
            Ok(a[0])
        });
    vm.runtime.heap.enable_incremental_gc();
    vm.set_auto_gc(true);
    run(&mut ReactiveVm::new(vm, limit).unwrap(), &log);
}

#[test]
fn lazy_dynamic_dependencies_and_disposal() {
    probe(
        r#"
    fn main()->i64{
        let a=signal(1);
        let b=signal(5);
        let flag=signal_bool(true);
        let unused=computed([] || emit(999));
        let c=computed([a,b,flag] || {if flag.get(){return emit(a.get());}emit(b.get())});
        let e=effect([c] || {let _=emit(c.get()+c.get());});
        b.set(40);
        a.set(1);
        batch([a,flag,b] || {
            a.set(2);
            batch([flag,b] || {flag.set(false);b.set(6);});
            b.update([] |n| n+1);
        });
        a.set(42);
        let _=dispose(e);
        b.set(8);
        42
    }
    "#,
        32,
        |vm, log| {
            assert_eq!(vm.call("main", &[], 100_000), Ok(Value::I64(42)));
            assert_eq!(*log.lock().unwrap(), [1, 2, 7, 14]);
        },
    );
}

#[test]
fn diamond_invalidates_once_without_stale_values() {
    probe(
        r#"
    fn main()->i64{
        let a=signal(1);
        let b=computed([a] || a.get()+1);
        let c=computed([a] || a.get()*2);
        let d=computed([b,c] || b.get()+c.get());
        let _=effect([a,d] || {let _=emit(a.get()+d.get());});
        a.set(10);
        d.get()
    }
    "#,
        16,
        |vm, log| {
            assert_eq!(vm.call("main", &[], 100_000), Ok(Value::I64(31)));
            assert_eq!(*log.lock().unwrap(), [5, 41]);
        },
    );
}

#[test]
fn values_and_callbacks_survive_gc() {
    probe(
        r#"
    fn make()->Signal<str>{
        let s=signal_str("hello");
        let c=computed_str([s] || s.get()+"!");
        let _=effect([c] || {let _=emit(c.get().len());});
        s
    }
    fn change(s:Signal<str>)->str{
        s.set("good"+"bye");
        s.get()
    }
    "#,
        16,
        |vm, log| {
            let s = vm.call("make", &[], 100_000).unwrap();
            let guard = vm.persist(s).unwrap();
            for _ in 0..3 {
                vm.collect(&[]).unwrap();
                let out = vm.call("change", &[*guard], 100_000).unwrap();
                assert_eq!(vm.heap().as_str(out), Ok("goodbye"));
            }
            assert_eq!(*log.lock().unwrap(), [6, 8]);
        },
    );
}

#[test]
fn only_the_changed_row_is_evaluated_after_mount() {
    probe(
        r#"
    fn mount()->Signal<i64>{
        let first=signal(0);
        let _=effect([first] || {let _=emit(first.get());});
        for i in 1..1000 {
            let s=signal(i);
            let _=effect([s] || {let _=emit(s.get());});
        }
        first
    }
    fn change(first:Signal<i64>)->i64{
        first.update([] |n| n+1);
        first.get()
    }
    "#,
        2048,
        |vm, log| {
            let first = vm.call("mount", &[], 10_000_000).unwrap();
            assert_eq!(*log.lock().unwrap(), (0..1000).collect::<Vec<_>>());
            log.lock().unwrap().clear();
            vm.collect(&[first]).unwrap();
            let first = vm.persist(first).unwrap();
            for n in 1..=1000 {
                if vm.heap().compaction_pending() {
                    vm.collect(&[]).unwrap();
                }
                assert_eq!(vm.call("change", &[*first], 1_000_000), Ok(Value::I64(n)));
            }
            assert_eq!(*log.lock().unwrap(), (1..=1000).collect::<Vec<_>>());
        },
    );
}

#[test]
fn traps_do_not_leave_an_active_observer_or_batch() {
    probe(
        r#"
        fn bad(){let s=signal(1);let _=effect([s] || {s.set(2);});}
        fn interrupted(){batch([] || {let _=1/0;});}
        fn exhausted(){let _=effect([] || {loop{}});}
        fn good()->f64{
            let s=signal_f64(1.5);
            let c=computed_f64([s] || s.get()*2.0);
            let _=effect([] || {let _=emit(42);});
            c.get()
        }
    "#,
        16,
        |vm, log| {
            for (name, trap) in [
                ("bad", Trap::PermissionDenied),
                ("interrupted", Trap::DivisionByZero),
                ("exhausted", Trap::OutOfFuel),
            ] {
                assert_eq!(vm.call(name, &[], 10_000).unwrap_err().trap, trap);
            }
            assert_eq!(vm.call("good", &[], 10_000), Ok(Value::F64(3.)));
            assert_eq!(*log.lock().unwrap(), [42]);
        },
    );
}

#[test]
fn node_budget_is_recovered_after_collection() {
    probe("fn make()->i64{signal(42).get()}", 1, |vm, _| {
        assert_eq!(vm.call("make", &[], 1000), Ok(Value::I64(42)));
        assert_eq!(
            vm.call("make", &[], 1000).unwrap_err().trap,
            Trap::HeapLimit
        );
        vm.collect(&[]).unwrap();
        assert_eq!(vm.call("make", &[], 1000), Ok(Value::I64(42)));
    });
}

#[test]
fn reject_type_mismatches_and_read_only_writes() {
    for source in [
        "fn main(){signal(1).set(true);}",
        "fn main(){computed([] || 2).set(3);}",
        "fn main()->Signal<str>{signal(1)}",
    ] {
        assert!(signals::compile(source).is_err(), "{source}");
    }
}

#[test]
fn derived_cycle_and_interleaved_tasks_fail_closed() {
    probe(
        r#"
        fn child(){}
        fn spawn(){task child();}
        fn read(c:Computed<i64>)->i64 { c.get() }
        fn cycle()->i64{
            let c=computed([] || 1);
            let looped=Computed<i64>{key:c.key,calculate:[c] || read(c)};
            looped.get()
        }
        fn good()->i64{computed([] || 42).get()}
    "#,
        16,
        |vm, _| {
            assert_eq!(
                vm.call("cycle", &[], 10_000).unwrap_err().trap,
                Trap::HostError
            );
            assert_eq!(
                vm.call("spawn", &[], 10_000).unwrap_err().trap,
                Trap::TaskLimit
            );
            assert_eq!(vm.call("good", &[], 10_000), Ok(Value::I64(42)));
        },
    );
}

#[test]
fn script_storage_rolls_back_partial_propagation_on_fuel_exhaustion() {
    let m = signals::compile(
        r#"
        fn setup()->Signal<i64>{
            let s=signal(1);
            let c=computed([s] || s.get()*2);
            let _=effect([c] || {let _=c.get();});
            s
        }
        fn write(s:Signal<i64>)->i64{s.set(10);s.get()}
        fn read(s:Signal<i64>)->i64{s.get()}
    "#,
    )
    .unwrap();
    assert!(m.functions().iter().any(|f| &*f.name == "rxInvalidate"));
    with_module(m, 8, |vm, _| {
        let s = vm.call("setup", &[], 10000).unwrap();
        let s = vm.persist(s).unwrap();
        let mut failures = 0;
        for fuel in (1..5000).step_by(19) {
            match vm.call("write", &[*s], fuel) {
                Ok(Value::I64(10)) => break,
                Err(err) if err.trap == Trap::OutOfFuel => failures += 1,
                other => panic!("{other:?}"),
            }
            assert_eq!(vm.call("read", &[*s], 1000), Ok(Value::I64(1)));
        }
        assert!(failures > 5);
        assert_eq!(vm.call("read", &[*s], 1000), Ok(Value::I64(10)));
    });
}

#[test]
fn disposed_and_collected_handles_do_not_alias_new_nodes() {
    probe(
        r#"
        fn make()->ptr<RxEffect>{
            let s=signal(7);
            effect([s] || {let _=emit(s.get());})
        }
        fn remove(e:ptr<RxEffect>)->bool{dispose(e)}
    "#,
        2,
        |vm, log| {
            let e = vm.call("make", &[], 10000).unwrap();
            let e = vm.persist(e).unwrap();
            assert_eq!(vm.call("remove", &[*e], 10000), Ok(Value::Bool(true)));
            vm.collect(&[]).unwrap();
            vm.call("make", &[], 10000).unwrap();
            assert_eq!(vm.call("remove", &[*e], 10000), Ok(Value::Bool(false)));
            assert_eq!(*log.lock().unwrap(), [7, 7]);
        },
    );
}

#[test]
fn a_single_dependency_can_change_disappear_or_become_multiple() {
    probe(
        r#"
        fn main(){
            let a=signal(1);
            let b=signal(10);
            let mode=Cell<i64>(0);
            let _=effect([a,b,mode] || {
                if mode.get()==0 {let _=emit(a.get());}
                if mode.get()==1 {let _=emit(b.get());}
                if mode.get()==2 {let _=emit(b.get()+a.get());}
                if mode.get()==3 {let _=emit(99);}
            });
            mode.set(1);
            a.set(2);
            a.set(3);
            mode.set(2);
            b.set(20);
            a.set(4);
            mode.set(0);
            b.set(30);
            mode.set(3);
            a.set(5);
            a.set(6);
        }
    "#,
        8,
        |vm, log| {
            vm.call("main", &[], 100000).unwrap();
            assert_eq!(*log.lock().unwrap(), [1, 10, 23, 24, 4, 99]);
        },
    );
}

#[test]
fn shared_subscribers_keep_order_after_disposal_and_rollback() {
    probe(
        r#"
        fn setup()->Signal<i64>{
            let s=signal(0);
            let _=effect([s] || {let _=emit(s.get()+10);});
            let _=effect([s] || {let _=emit(s.get()+20);});
            s
        }
        fn abort(s:Signal<i64>){
            batch([s] || {
                let _=effect([s] || {let _=emit(s.get()+30);});
                s.set(1);
                let _=1/0;
            });
        }
        fn change(s:Signal<i64>){
            let e=effect([s] || {let _=emit(s.get()+40);});
            batch([s,e] || {
                s.set(2);
                let _=dispose(e);
                s.set(3);
            });
            s.set(4);
        }
    "#,
        8,
        |vm, log| {
            let s = vm.call("setup", &[], 100000).unwrap();
            assert_eq!(
                vm.call("abort", &[s], 100000).unwrap_err().trap,
                Trap::DivisionByZero
            );
            vm.collect(&[s]).unwrap();
            vm.call("change", &[s], 100000).unwrap();
            assert_eq!(*log.lock().unwrap(), [10, 20, 40, 13, 23, 14, 24]);
        },
    );
}

#[test]
fn layered_invalidation_handles_wide_diamonds_and_repeated_batched_writes() {
    probe(
        r#"
        fn attach(s:Signal<i64>,offset:i64){
            let left=computed([s] || s.get()*2);
            let right=computed([s] || s.get()*3);
            let total=computed([left,right] || left.get()+right.get());
            let _=effect([total,offset] || {let _=emit(total.get()+offset);});
        }
        fn setup()->Signal<i64>{
            let s=signal(0);
            batch([s] || {
                for i in 0..64 {attach(s,i);}
            });
            s
        }
        fn change(s:Signal<i64>){
            batch([s] || {s.set(1);s.set(2);});
        }
    "#,
        512,
        |vm, log| {
            let s = vm.call("setup", &[], 10_000_000).unwrap();
            assert_eq!(*log.lock().unwrap(), (0..64).collect::<Vec<_>>());
            log.lock().unwrap().clear();
            vm.collect(&[s]).unwrap();
            vm.call("change", &[s], 10_000_000).unwrap();
            assert_eq!(*log.lock().unwrap(), (10..74).collect::<Vec<_>>());
        },
    );
}

#[test]
fn owned_workspace_keeps_closures_and_rolls_back_multi_call_edits() {
    use tyle::{Closure, Failure, Host, extension::Compiler};
    let (mut workspace, _) = Host::new()
        .compile_reactive_with(
            &Compiler::default(),
            r#"
        pub fn mount()->fn(i64)->i64{
            let n=signal(0);
            [n] |delta| {
                n.set(n.get()+delta);
                n.get()
            }
        }
        pub fn fail()->i64{1/0}
    "#,
            8,
        )
        .unwrap();
    let handle = workspace
        .transaction(|session| {
            let f: Closure<(i64,), i64> = session.call("mount", (), 10_000)?;
            session.persist(f)
        })
        .unwrap();
    let rejected = workspace.transaction(|session| -> Result<_, Failure> {
        session.invoke(&handle, (7,), 10_000)?;
        session.call::<i64>("fail", (), 100)
    });
    assert_eq!(rejected.unwrap_err().trap, Trap::DivisionByZero);
    for expected in 1..=2000 {
        let n = workspace
            .transaction(|session| session.invoke(&handle, (1,), 500_000))
            .unwrap();
        assert_eq!(n, expected);
    }
}

#[test]
fn incremental_workspace_keeps_persisted_values_across_maintenance() {
    use tyle::{Closure, Host, extension::Compiler, signals::ReactiveHeap};
    let (mut workspace, _) = Host::new()
        .bind("step", 1, |n: i64| n + 1)
        .compile_reactive_with_heap(
            &Compiler::default(),
            r#"
            pub fn mount()->fn()->str {
                let n=signal(0);
                [n] || {
                    n.set(step(n.get()));
                    "count ${n.get()}"
                }
            }
            "#,
            8,
            ReactiveHeap {
                limits: tyle::vm::Limits {
                    bytes: 512 << 10,
                    objects: 2048,
                    ..Default::default()
                },
                incremental: true,
            },
        )
        .unwrap();
    let handle = workspace
        .transaction(|s| {
            let f: Closure<(), String> = s.call("mount", (), 10_000)?;
            s.persist(f)
        })
        .unwrap();
    for i in 1..=5000 {
        workspace.compact_if_pending();
        let text = workspace
            .transaction(|s| s.invoke(&handle, (), 500_000))
            .unwrap();
        assert_eq!(text, format!("count {i}"));
    }
}
