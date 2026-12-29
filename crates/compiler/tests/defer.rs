use std::sync::{Arc, Mutex};
use tyle_compiler::compile;
use tyle_vm::*;

fn exercise(src: &str, check: impl FnOnce(&mut Vm, &Mutex<Vec<i64>>)) {
    let module = Arc::new(compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e} in {src}")));
    let mut slots = vec![Slot::default(); module.slots_for_depth(64).unwrap()];
    let mut frames = [Frame::default(); 64];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let events = Arc::new(Mutex::new(vec![]));
    let log = events.clone();
    let owner = module.clone();
    let void = module.registry().lookup("void").unwrap();
    vm.runtime
        .grant("release", &[Type::I64], void, 5, move |h, a| {
            let Value::I64(n) = a[0] else { panic!() };
            log.lock().unwrap().push(n);
            if n < 0 {
                return Err(Trap::HostError);
            }
            h.pack(owner.registry(), void, 0, &[])
        });
    check(&mut vm, &events)
}

#[test]
fn capture_and_lifo() {
    exercise(include_str!("../../../examples/defer.tyl"), |vm, events| {
        assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
        assert_eq!(*events.lock().unwrap(), [3, 2, 1]);
    });
}
#[test]
fn exits_and_tail_evaluation() {
    exercise(
        r#"
    import fn release(id:i64);
    fn side()->i64{release(5); 42}
    fn main()->i64{
        defer release(0);
        'outer: for i in 1..4 {
            defer release(i);
            loop {
                defer release(i*10);
                if i==1 {continue 'outer;}
                break 'outer;
            }
        }
        let x=loop{defer release(4);break 2;};
        let y=if x==2 {defer release(6);side()}else{0};
        release(7);
        y
    }"#,
        |vm, events| {
            assert_eq!(vm.call("main", &[], 5000), Ok(Value::I64(42)));
            assert_eq!(*events.lock().unwrap(), [10, 1, 20, 2, 4, 5, 6, 7, 0]);
        },
    );
}
#[test]
fn propagate_to_function_and_try() {
    exercise(
        r#"
    import fn release(id:i64);
    fn fail()->Result<i64,str>{
        defer release(3);
        let _=Result::<i64,str>::Err("bad")?;
        Result::<i64,str>::Ok(0)
    }
    fn main()->bool{
        defer release(1);
        let r:Result<i64,str>=try {defer release(2);fail()?};
        release(4);
        r.is_err()
    }"#,
        |vm, events| {
            assert_eq!(vm.call("main", &[], 5000), Ok(Value::Bool(true)));
            assert_eq!(*events.lock().unwrap(), [3, 2, 4, 1]);
        },
    );
}
#[test]
fn traps_limits_cancellation_and_reuse() {
    exercise(
        r#"
    import fn release(id:i64);
    fn spin(){defer release(1);loop{}}
    fn suspend(){defer release(2);yield;release(99);}
    fn crash()->i64{defer release(3);defer release(-1);1/0}
    fn bad(){defer release(4);defer release(-1);}
    fn overflow(n:i64){defer release(n);overflow(n+1);}
    fn ok()->i64{defer release(5);42}
    "#,
        |vm, events| {
            let trap = |e: Result<Value, Failure>| e.unwrap_err().trap;
            assert_eq!(trap(vm.call("spin", &[], 500)), Trap::OutOfFuel);
            {
                let mut task = vm.task("suspend", &[], 500);
                assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
                assert_eq!(*events.lock().unwrap(), [1]);
            }
            assert_eq!(trap(vm.call("crash", &[], 500)), Trap::DivisionByZero);
            assert_eq!(trap(vm.call("bad", &[], 500)), Trap::HostError);
            assert_eq!(*events.lock().unwrap(), [1, 2, -1, 3, -1, 4]);
            events.lock().unwrap().clear();
            assert_eq!(
                trap(vm.call("overflow", &[Value::I64(0)], 5000)),
                Trap::DeferLimit
            );
            assert_eq!(
                *events.lock().unwrap(),
                (0..MAX_DEFERRED as i64).rev().collect::<Vec<_>>()
            );
            events.lock().unwrap().clear();
            for fuel in 0..40 {
                let result = vm.call("ok", &[], fuel);
                let seen = std::mem::take(&mut *events.lock().unwrap());
                assert!(seen.is_empty() || seen == [5]);
                if fuel < 5 {
                    assert!(seen.is_empty())
                }
                if result.is_ok() {
                    assert_eq!(seen, [5])
                }
            }
            assert_eq!(vm.call("ok", &[], 500), Ok(Value::I64(42)));
        },
    );
}
#[test]
fn invalid_targets() {
    for s in [
        "fn f(){} fn g(){defer f();}",
        "import fn f()->i64;fn g(){defer f();}",
        "#[suspend] import fn f();fn g(){defer f();}",
        "import fn f();#[pure] fn g(){defer f();}",
        "import fn f(n:i64);fn g(){defer f(false);}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
}

#[test]
fn interleaved_frames_and_group_cancel() {
    exercise(
        r#"
        import fn release(id:i64);
        fn child(id:i64){defer release(id);yield id;}
        fn main()->i64{spawn child(1);spawn child(2);42}
    "#,
        |vm, events| {
            {
                let mut task = vm.task("main", &[], 5000);
                for n in [1, 2] {
                    assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(n))))));
                }
            }
            assert_eq!(std::mem::take(&mut *events.lock().unwrap()), [2, 1]);
            let results = vm
                .task("main", &[], 5000)
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(results.last(), Some(&Step::Returned(Value::I64(42))));
            assert_eq!(*events.lock().unwrap(), [1, 2]);
        },
    );
}

#[test]
fn pending_import_fails_before_rollback() {
    exercise(
        r#"
        import fn release(id:i64);
        #[suspend] import fn read()->i64;
        fn main()->i64{defer release(8);read()}
    "#,
        |vm, events| {
            vm.runtime
                .grant_suspend("read", &[], Type::I64, 1, |_, _, _| Ok(HostResult::Pending));
            let mut task = vm.task("main", &[], 500);
            let Step::Pending(id) = task.next().unwrap().unwrap() else {
                panic!()
            };
            assert_eq!(
                task.complete(id, Err(Trap::HostError)).unwrap_err().trap,
                Trap::HostError
            );
            assert_eq!(task.next(), None);
            drop(task);
            assert_eq!(*events.lock().unwrap(), [8]);
        },
    );
}

#[test]
fn saved_parameter_is_a_gc_root() {
    let module = Arc::new(
        compile(
            br#"
        import fn release(data:str);
        fn main()->i64{
            let mut text="abc".to_uppercase();
            defer release(text);
            text="other";
            for i in 0..1000 {let _="temp ${i}";}
            42
        }
    "#,
        )
        .unwrap(),
    );
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let rt = Runtime::new(Limits {
        objects: 48,
        ..Limits::default()
    });
    let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, rt);
    let owner = module.clone();
    let void = module.registry().lookup("void").unwrap();
    let result = Arc::new(Mutex::new(String::new()));
    let saved = result.clone();
    vm.runtime
        .grant("release", &[Type::Str], void, 1, move |h, a| {
            *saved.lock().unwrap() = h.as_str(a[0])?.into();
            h.pack(owner.registry(), void, 0, &[])
        });
    vm.set_auto_gc(true);
    assert_eq!(vm.call("main", &[], 10000000), Ok(Value::I64(42)));
    assert!(vm.runtime.heap.collections() > 10);
    assert_eq!(*result.lock().unwrap(), "ABC");
}

#[test]
fn unbalanced_or_malformed_ir_cannot_skip_or_forge_cleanup() {
    for count in [0, MAX_DEFERRED + 1, 2] {
        let m = compile(b"import fn free();fn main(){defer free();}").unwrap();
        let (types, mut functions) = m.into_ir();
        for op in functions.iter_mut().flat_map(|f| f.code.iter_mut()) {
            if let Op::Native(_, Native::Drain(n), _) = &mut op.op {
                *n = count
            }
        }
        let verified = verify_with(types, functions);
        if count != 2 {
            assert!(verified.is_err());
            continue;
        }
        let m = Arc::new(verified.unwrap());
        let mut frames = [Frame::default(); 4];
        let mut slots = [Slot::default(); 32];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        let owner = m.clone();
        let void = m.registry().lookup("void").unwrap();
        vm.runtime.grant("free", &[], void, 1, move |h, _| {
            h.pack(owner.registry(), void, 0, &[])
        });
        assert_eq!(
            vm.call("main", &[], 100).unwrap_err().trap,
            Trap::InvalidHandle
        );
    }
}

#[test]
fn inline_blocks_and_closures_own_their_exits() {
    exercise(
        r#"
        import fn release(id:i64);
        #[trailing] fn panel(#[noescape] body:fn()->i64)->i64 {
            defer release(2);
            body()
        }
        fn main()->i64{
            defer release(1);
            let f:fn()->i64=[] || {defer release(4);return 42;};
            let n=panel(){defer release(3);return f();};
            release(5);
            n
        }
    "#,
        |vm, events| {
            assert_eq!(vm.call("main", &[], 5000), Ok(Value::I64(42)));
            assert_eq!(*events.lock().unwrap(), [4, 3, 2, 5, 1]);
        },
    );
}

#[test]
fn stack_exhaustion_and_recording() {
    exercise(
        r#"
        import fn release(id:i64);
        fn recurse(){recurse();release(2);}
        fn main(){defer release(1);recurse();}
    "#,
        |vm, events| {
            assert_eq!(
                vm.call("main", &[], 5000).unwrap_err().trap,
                Trap::StackLimit
            );
            assert_eq!(*events.lock().unwrap(), [1]);
            vm.runtime.enable_recording();
            assert_eq!(
                vm.call("main", &[], 5000).unwrap_err().trap,
                Trap::PermissionDenied
            );
            assert_eq!(*events.lock().unwrap(), [1]);
        },
    );
}

#[test]
fn recursive_return_keeps_pending_cleanup() {
    exercise(
        "import fn release(id:i64);
        fn run(n:i64)->i64 {
            defer release(n);
            if n == 0 {return 7;}
            return run(n-1);
        }",
        |vm, events| {
            assert_eq!(vm.call("run", &[Value::I64(3)], 1000), Ok(Value::I64(7)));
            assert_eq!(*events.lock().unwrap(), [0, 1, 2, 3]);
        },
    );
}

#[test]
fn guard_evaluates_once_and_drains_only_exited_scopes() {
    exercise(
        r#"
        import fn release(id:i64);
        fn test(x:i64)->bool { release(x); x==1 }
        fn reason()->i64 { release(3); 42 }
        fn main()->i64 {
            defer release(6);
            let r=try {
                defer release(4);
                ensure(test(1), reason())?;
                ensure(test(2), reason())?;
                1/0
            };
            release(5);
            r.err().unwrap_or(0)
        }"#,
        |vm, events| {
            assert_eq!(vm.call("main", &[], 5000), Ok(Value::I64(42)));
            assert_eq!(*events.lock().unwrap(), [1, 2, 3, 4, 5, 6]);
        },
    );
}

#[test]
fn cancel_only_drains_target_lanes() {
    exercise(
        r#"
        import fn release(id:i64);
        fn worker(c:Channel<i64>){defer release(1);defer release(2);let _=c.recv();}
        fn main()->i64{defer release(3);let h=spawn worker(Channel::<i64>(0));yield;h.cancel();release(4);42}
    "#,
        |vm, events| {
            assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
            assert_eq!(*events.lock().unwrap(), [2, 1, 4, 3]);
        },
    )
}
