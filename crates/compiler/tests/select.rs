use tyle_compiler::compile;
use tyle_vm::*;

const IMPORT: &str = "#[suspend] import fn fetch(n:i64)->i64; ";
fn script(src: &str) -> VerifiedModule {
    compile(format!("{IMPORT}{src}").as_bytes()).unwrap()
}
fn with_vm(src: &str, run: impl FnOnce(&mut Vm)) {
    let module = script(src);
    let mut slots = [Slot::default(); 512];
    let mut frames = [Frame::default(); 64];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    run(&mut vm);
}

#[test]
fn ready_fairness_and_branch_scope() {
    with_vm(
        "fn main()->i64{select {x=fetch(1)=>x, x=fetch(2)=>{let y=x; y*2},else=>1/0}}",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, args, _| {
                    Ok(HostResult::Ready(args[0]))
                });
            for n in [1, 4, 1, 4] {
                assert_eq!(
                    vm.task("main", &[], 500).next(),
                    Some(Ok(Step::Returned(Value::I64(n))))
                );
            }
        },
    );
}

#[test]
fn manual_winner_cancels_siblings() {
    with_vm(
        "fn main()->i64{select {x=fetch(1)=>x, y=fetch(2)=>y+1}}",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, _, _| {
                    Ok(HostResult::Pending)
                });
            let mut task = vm.task("main", &[], 500);
            assert!(matches!(task.next(), Some(Ok(Step::Pending(_)))));
            let ids = task.pending().collect::<Vec<_>>();
            assert_eq!(ids.len(), 2);
            task.complete(ids[1], Ok(Value::I64(41))).unwrap();
            assert_eq!(
                task.complete(ids[0], Ok(Value::I64(0))).unwrap_err().trap,
                Trap::InvalidHandle
            );
            assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
        },
    );
}
#[test]
fn statement_and_else() {
    with_vm(
        "fn main()->i64{let mut n=0; loop { select { _=fetch(n)=>{n=1;}, else=>break, } } return n;}",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, args, _| {
                    Ok(if args[0] == Value::I64(0) {
                        HostResult::Ready(args[0])
                    } else {
                        HostResult::Pending
                    })
                });
            assert_eq!(
                vm.task("main", &[], 500).next(),
                Some(Ok(Step::Returned(Value::I64(1))))
            );
        },
    );
}
#[test]
fn rejects_invalid() {
    for src in [
        "fn f()->i64{select{}}",
        "fn f()->i64{select{else=>1}}",
        "fn f()->i64{select{a=fetch(0)=>a,else=>1,else=>2}}",
        "fn f()->i64{select{a=fetch(0)=>a,else=>true}}",
        "fn f()->i64{select{a=fetch(0)=>a,else=>a}}",
        "fn f()->i64{select{a=fetch(true)=>a}}",
        "fn f()->i64{select{a=f()=>a}}",
        "#[no_suspend] fn f()->i64{select{a=fetch(0)=>a}}",
        "#[pure] fn f()->i64{select{a=fetch(0)=>a}}",
    ] {
        assert!(
            compile(format!("{IMPORT}{src}").as_bytes()).is_err(),
            "{src}"
        );
    }
}

#[test]
fn bound_request_survives_another_winner_and_scope_cancels_it() {
    with_vm(
        "fn main()->i64{
        let saved=task fetch(1);
        let first=select {x=saved=>x,y=fetch(2)=>y};
        yield first;
        let next=select{x=saved=>x};
        return first+next;
    }",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, _, _| {
                    Ok(HostResult::Pending)
                });
            let mut task = vm.task("main", &[], 500);
            assert!(matches!(task.next(), Some(Ok(Step::Pending(_)))));
            let ids = task.pending().collect::<Vec<_>>();
            assert_eq!(ids.len(), 2);
            task.complete(ids[1], Ok(Value::I64(2))).unwrap();
            assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(2))))));
            assert_eq!(task.pending().collect::<Vec<_>>(), vec![ids[0]]);
            task.complete(ids[0], Ok(Value::I64(40))).unwrap();
            assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
        },
    );
}

#[test]
fn future_default_and_cancellation() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Guard(Arc<AtomicUsize>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    with_vm(
        "fn main()->i64{
        let saved=task fetch(1);
        let first=select{x=saved=>x,y=fetch(2)=>y,else=>10};
        yield first;
        let second=select{x=saved=>x,y=fetch(3)=>y};
        yield second;
        return first+second;
    }",
        |vm| {
            let dropped = Arc::new(AtomicUsize::new(0));
            let counter = dropped.clone();
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, move |_, args, _| {
                    let guard = Guard(counter.clone());
                    let ready = args[0] == Value::I64(3);
                    Ok(HostResult::Future(Box::pin(async move {
                        let _guard = guard;
                        if !ready {
                            std::future::pending::<()>().await;
                        }
                        Box::new(|_: &mut Heap| Ok(Value::I64(32))) as Resolve
                    })))
                });
            let mut task = vm.task("main", &[], 500);
            assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(10))))));
            assert_eq!(dropped.load(Ordering::Relaxed), 1);
            assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(32))))));
            assert_eq!(dropped.load(Ordering::Relaxed), 2);
            assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
            assert_eq!(dropped.load(Ordering::Relaxed), 3);
        },
    );
}

#[test]
fn async_driver_resumes_only_winner() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::task::{Context, Poll, Waker};
    with_vm(
        "fn main()->i64{select{a=fetch(1)=>a,b=fetch(2)=>b+2}}",
        |vm| {
            let ready = Arc::new(AtomicBool::new(false));
            let signal = ready.clone();
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, move |_, args, _| {
                    let second = args[0] == Value::I64(2);
                    let signal = signal.clone();
                    Ok(HostResult::Future(Box::pin(std::future::poll_fn(
                        move |_| {
                            if second && signal.load(Ordering::Acquire) {
                                Poll::Ready(Box::new(|_: &mut Heap| Ok(Value::I64(40))) as Resolve)
                            } else {
                                Poll::Pending
                            }
                        },
                    ))))
                });
            let mut drive = std::pin::pin!(vm.task("main", &[], 500).drive());
            let mut cx = Context::from_waker(Waker::noop());
            assert!(drive.as_mut().poll(&mut cx).is_pending());
            ready.store(true, Ordering::Release);
            assert_eq!(
                drive.as_mut().poll(&mut cx),
                Poll::Ready(Ok(Value::I64(42)))
            );
        },
    );
}

#[test]
fn rejects_forged_branches_and_cross_arm_reads() {
    for fault in 0..7 {
        let m = script("fn main()->i64{select{x=fetch(1)=>x,y=fetch(2)=>y,else=>0}}");
        let (types, mut fs) = m.into_ir();
        let f = fs.iter_mut().find(|f| &*f.name == "main").unwrap();
        let op = f
            .code
            .iter_mut()
            .find(|i| matches!(i.op, Op::Select(..)))
            .unwrap();
        let Op::Select(cases, fallback) = &mut op.op else {
            unreachable!()
        };
        match fault {
            0 => cases[0].target = usize::MAX,
            1 => cases[0].dest = usize::MAX,
            2 => cases[0].args[0] = cases[1].dest,
            3 => cases[1].target = cases[0].target,
            4 => *fallback = Some(cases[0].target),
            5 => cases[1].import = Native::Host("fetch".into(), Box::new([Type::I64]), Type::I64),
            _ => *cases = Box::new([]),
        }
        assert!(verify_with(types, fs).is_err(), "fault {fault}");
    }
}

#[test]
fn invalid_and_consumed_handles() {
    for body in [
        "let h=task fetch(0); return h;",
        "let h=task fetch(0);return select {x=h=>x,y=h=>y};",
        "let mut h=task fetch(0);return 1;",
        "let h=1;return select{x=h=>x};",
        "let h=task main();return 1;",
        "let h=task fetch(0);return select {x=h=>{x=2; x}};",
    ] {
        assert!(
            compile(format!("{IMPORT}fn main()->i64{{{body}}}").as_bytes()).is_err(),
            "{body}"
        );
    }
    with_vm(
        "fn main()->i64{let h=task fetch(0); let _=select{x=h=>x}; select{x=h=>x}}",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, args, _| {
                    Ok(HostResult::Ready(args[0]))
                });
            assert_eq!(
                vm.task("main", &[], 500).next().unwrap().unwrap_err().trap,
                Trap::InvalidHandle
            );
        },
    );
}

#[test]
fn wrong_completion_cancels_race_and_releases_vm() {
    with_vm(
        "fn main()->i64{select{x=fetch(0)=>x,_=fetch(1)=>0}}",
        |vm| {
            assert_eq!(
                vm.task("main", &[], 500).next().unwrap().unwrap_err().trap,
                Trap::PermissionDenied
            );
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, _, _| {
                    Ok(HostResult::Pending)
                });
            assert_eq!(
                vm.call("main", &[], 500).unwrap_err().trap,
                Trap::WouldBlock
            );
            assert_eq!(
                vm.task("main", &[], 3).next().unwrap().unwrap_err().trap,
                Trap::OutOfFuel
            );
            let mut task = vm.task("main", &[], 500);
            let Step::Pending(id) = task.next().unwrap().unwrap() else {
                panic!()
            };
            assert_eq!(
                task.complete(id, Ok(Value::Bool(true))).unwrap_err().trap,
                Trap::SignatureMismatch
            );
            assert_eq!(task.pending().count(), 0);
            drop(task);
            let mut task = vm.task("main", &[], 500);
            let Step::Pending(new) = task.next().unwrap().unwrap() else {
                panic!()
            };
            assert_ne!(id, new);
            task.complete(new, Ok(Value::I64(42))).unwrap();
            assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
        },
    );
}

#[test]
fn nested_select_and_all_exits() {
    let deep = format!(
        "{IMPORT}fn main()->i64{{{}42{}}}",
        "select{_=fetch(0)=>".repeat(60),
        "}".repeat(60)
    );
    assert_eq!(compile(deep.as_bytes()).unwrap_err().code, "E002");
    with_vm(
        "fn main()->i64{select{ x=fetch(42)=>{return select{y=fetch(x)=>y};},else=>{return 0;} }}",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, args, _| {
                    Ok(HostResult::Ready(args[0]))
                });
            assert_eq!(
                vm.task("main", &[], 500).next(),
                Some(Ok(Step::Returned(Value::I64(42))))
            );
        },
    );
}

#[test]
fn bound_ready_values_survive_gc_and_slice_boundaries() {
    let m = compile(
        br#"
        #[suspend] import fn read()->str;
        fn main()->str{
            let h=task read();
            for i in 0..1000 {let _="temp ${i}";}
            select {s=h=>s}
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::with_runtime(
        &m,
        &mut slots,
        &mut frames,
        Runtime::new(Limits {
            objects: 48,
            ..Limits::default()
        }),
    );
    vm.runtime
        .grant_suspend("read", &[], Type::Str, 1, |heap, _, _| {
            Ok(HostResult::Ready(heap.text("preserved")?))
        });
    let mut task = vm.task("main", &[], 10_000_000);
    let result = loop {
        match task.resume(7).unwrap().unwrap() {
            Step::TimeSliceExpired => continue,
            Step::Returned(v) => break v,
            other => panic!("{other:?}"),
        }
    };
    drop(task);
    assert!(vm.runtime.heap.collections() > 10);
    assert_eq!(vm.runtime.heap.as_str(result), Ok("preserved"));
}

#[test]
fn simultaneous_lanes_dont_cancel_each_other() {
    with_vm(
        "fn child(){let n=select{a=fetch(1)=>a,b=fetch(2)=>b};yield n;}
        fn main()->i64{task child();select{x=fetch(3)=>x,y=fetch(4)=>y}}",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, _, _| {
                    Ok(HostResult::Pending)
                });
            let mut task = vm.task("main", &[], 1000);
            assert!(matches!(task.next(), Some(Ok(Step::Pending(_)))));
            assert!(matches!(task.next(), Some(Ok(Step::Pending(_)))));
            let ids: Vec<_> = task.pending().collect();
            assert_eq!(ids.len(), 4);
            task.complete(ids[3], Ok(Value::I64(7))).unwrap();
            assert_eq!(task.pending().count(), 2);
            task.complete(ids[1], Ok(Value::I64(42))).unwrap();
            assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(7))))));
            assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
        },
    );
}

#[test]
fn registration_order_and_unused_operands() {
    use std::sync::{Arc, Mutex};
    with_vm(
        "import fn mark(n:i64)->i64;
        fn main()->i64{select{x=fetch(mark(1))=>x,y=fetch(mark(2))=>1/0,else=>1/0}}",
        |vm| {
            let log = Arc::new(Mutex::new(vec![]));
            let first = log.clone();
            vm.runtime
                .grant("mark", &[Type::I64], Type::I64, 1, move |_, args| {
                    first.lock().unwrap().push((false, args[0]));
                    Ok(args[0])
                });
            let second = log.clone();
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, move |_, args, _| {
                    second.lock().unwrap().push((true, args[0]));
                    Ok(HostResult::Ready(args[0]))
                });
            assert_eq!(
                vm.task("main", &[], 500).next(),
                Some(Ok(Step::Returned(Value::I64(1))))
            );
            assert_eq!(
                &*log.lock().unwrap(),
                &[
                    (false, Value::I64(1)),
                    (false, Value::I64(2)),
                    (true, Value::I64(1)),
                    (true, Value::I64(2))
                ]
            );
        },
    );
}

#[test]
fn handle_signature_must_match_the_start_operation() {
    let (types, mut fs) = script("fn main()->i64{let h=task fetch(0); select{x=h=>x}}").into_ir();
    let f = fs.iter_mut().find(|f| &*f.name == "main").unwrap();
    for i in &mut f.code {
        if let Op::Native(_, Native::Start(_, _, ty), _) = &mut i.op {
            *ty = Type::Bool;
        }
    }
    assert_eq!(
        verify_with(types, fs).unwrap_err().message,
        "invalid select handle"
    );
}

#[test]
fn repeated_else_keeps_only_the_bound_future() {
    use std::task::Poll;
    with_vm(
        "fn main()->i64{
        let h=task fetch(1);
        let a=select{x=h=>x,else=>2};
        let b=select{x=h=>x,else=>0};
        a+b
    }",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, _, _| {
                    let mut first = true;
                    Ok(HostResult::Future(Box::pin(std::future::poll_fn(
                        move |_| {
                            if std::mem::take(&mut first) {
                                Poll::Pending
                            } else {
                                Poll::Ready(Box::new(|_: &mut Heap| Ok(Value::I64(40))) as Resolve)
                            }
                        },
                    ))))
                });
            assert_eq!(
                vm.task("main", &[], 500).next(),
                Some(Ok(Step::Returned(Value::I64(42))))
            );
        },
    );
}

#[test]
fn sibling_requests_share_one_parked_stack_scan() {
    fn measure(arms: &str) -> Profile {
        let module = script(&format!(
            r#"
        fn churn(){{for i in 0..800 {{let _="tmp ${{i}}";}}}}
        fn main()->str {{
            let saved="parked".to_uppercase();
            task churn();
            let _=select{{{arms}}};
            saved
        }}"#
        ));
        let mut slots = vec![Slot::default(); module.slots_for_depth(32).unwrap()];
        let mut frames = [Frame::default(); 32];
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        vm.set_profiling(true);
        vm.runtime
            .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, _, _| {
                Ok(HostResult::Pending)
            });
        let mut task = vm.task("main", &[], 1_000_000);
        let Step::Pending(id) = task.next().unwrap().unwrap() else {
            panic!()
        };
        assert_eq!(task.next(), Some(Ok(Step::Waiting)));
        task.complete(id, Ok(Value::I64(42))).unwrap();
        let Step::Returned(result) = task.next().unwrap().unwrap() else {
            panic!()
        };
        drop(task);
        assert_eq!(vm.runtime.heap.as_str(result), Ok("PARKED"));
        vm.profile().unwrap()
    }
    let a = measure("x=fetch(1)=>x");
    let b = measure("x=fetch(1)=>x,y=fetch(2)=>y,z=fetch(3)=>z");
    assert!(a.collections > 0);
    assert_eq!(a.collections, b.collections);
    // Only the two extra request records are charged on each collection.
    assert_eq!(a.stack_scan_units + 2 * a.collections, b.stack_scan_units);
}

#[test]
fn select_targets_after_tail_call() {
    with_vm(
        "fn run(n:i64)->i64{
            if 0<n { return run(n-1); }
            select {x=fetch(42)=>x,else=>0}
        }",
        |vm| {
            vm.runtime
                .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, args, _| {
                    Ok(HostResult::Ready(args[0]))
                });
            assert_eq!(
                vm.task("run", &[Value::I64(500)], 20000).next(),
                Some(Ok(Step::Returned(Value::I64(42))))
            );
        },
    );
}
