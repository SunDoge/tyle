use tyle_compiler::compile;
use tyle_vm::*;

fn run(src: &str) -> Result<Value, Trap> {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e}\n{src}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(64).unwrap()];
    let mut frames = [Frame::default(); 64];
    Vm::new(&m, &mut slots, &mut frames)
        .call("main", &[], 1_000_000)
        .map_err(|f| f.trap)
}
fn check(src: &str) {
    assert_eq!(run(src), Ok(Value::I64(42)))
}

#[test]
fn joins() {
    check(
        "fn f(x:i64)->i64{yield; x+1} fn main()->i64{let a:Task<i64> = spawn f(19);let b=spawn f(21);a.join()+b.join()}",
    );
    check("fn f()->i64{42} fn main()->i64{let h=spawn f();yield;select{x=h.join()=>x,else=>0}}");
}
#[test]
fn rendezvous_and_fifo() {
    for cap in [0, 1, 2] {
        check(&format!(
            "fn producer(c:Channel<i64>){{c.send(4);c.send(2);c.close();}}fn main()->i64{{let c=Channel::<i64>({cap});spawn producer(c);let a=c.recv().unwrap_or(0);let b=c.recv().unwrap_or(0);if c.recv().is_none(){{a*10+b}}else{{0}}}}"
        ));
    }
}
#[test]
fn select_rendezvous() {
    check(
        "fn f(c:Channel<i64>)->i64{select{_=c.send(40)=>2}}fn main()->i64{let c=Channel::<i64>(0);let h=spawn f(c);let n=select{x=h=>0,y=c.recv()=>y.unwrap_or(0)};n+h.join()}",
    );
    check(
        "fn main()->i64{let c=Channel::<i64>(1);c.send(42);let n=select{_=c.send(1)=>0,else=>1};c.recv().unwrap_or(0)*n}",
    );
}
#[test]
fn errors() {
    assert_eq!(
        run("fn main()->i64{let c=Channel::<i64>(0);c.recv().unwrap_or(0)}"),
        Err(Trap::Deadlock)
    );
    assert_eq!(
        run("fn main(){let c=Channel::<i64>(1);c.close();c.send(0);}"),
        Err(Trap::ChannelClosed)
    );
    assert_eq!(
        run("fn f()->i64{42}fn main()->i64{let h=spawn f();h.join()+h.join()}"),
        Err(Trap::InvalidHandle)
    );
    for s in [
        "fn main(){let c=Channel::<bool>(1);c.send(1);}",
        "fn f()->bool{true} fn main(){let h:Task<i64> =spawn f();}",
        "#[no_suspend] fn f(c:Channel<bool>){let _=c.recv();}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}")
    }
}

#[test]
fn host_and_local_races_cancel_only_the_losers() {
    let m = compile(
        br#"
    #[suspend] import fn fetch()->i64;
    fn worker(c:Channel<i64>)->i64{c.send(40);2}
    fn main()->i64{
        let c=Channel::<i64>(0);
        let h=spawn worker(c);
        let x=select {a=fetch()=>a, b=c.recv()=>b.unwrap_or(0), z=h=>0};
        x+h.join()
    }
    fn host_wins()->i64{
        let c=Channel::<i64>(0);
        let h=spawn worker(c);
        let x=select {a=fetch()=>a, b=c.recv()=>0, z=h=>0};
        x+c.recv().unwrap_or(0)+h.join()
    }
    fn saved_case()->i64{
        let c=Channel::<i64>(0);
        let saved=spawn fetch();
        let h=spawn worker(c);
        let x=select {a=saved=>0, b=c.recv()=>b.unwrap_or(0)};
        x+saved.join()+h.join()
    }
 "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 512];
    let mut frames = [Frame::default(); 24];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("fetch", &[], Type::I64, 1, |_, _, _| {
            Ok(HostResult::Pending)
        });
    for entry in ["main", "host_wins", "saved_case"] {
        let mut t = vm.task(entry, &[], 500);
        let Step::Pending(id) = t.next().unwrap().unwrap() else {
            panic!()
        };
        if entry == "host_wins" {
            t.complete(id, Ok(Value::I64(0))).unwrap();
        }
        if entry == "saved_case" {
            assert_eq!(t.next(), Some(Ok(Step::Pending(id))));
            t.complete(id, Ok(Value::I64(0))).unwrap();
        }
        assert_eq!(t.next(), Some(Ok(Step::Returned(Value::I64(42)))));
        assert_eq!(
            t.complete(id, Ok(Value::I64(1))).unwrap_err().trap,
            Trap::InvalidHandle
        );
    }
}

#[test]
fn blocked_frames_payloads_and_results_survive_collection() {
    let m = compile(
        br#"
    struct Packet { data:str }
    fn produce(c:Channel<Packet>)->str {
        c.send(Packet{data:"sent".to_uppercase()});
        "done".to_uppercase()
    }
    fn churn(){for i in 0..1000 {let _="temp ${i}";}}
    fn main(cap:i64)->bool {
        let c=Channel::<Packet>(cap);
        let h=spawn produce(c);
        yield;
        churn();
        let msg=c.recv().unwrap_or(Packet{data:""});
        yield;
        churn();
        let done=h.join();
        msg.data=="SENT" && done=="DONE"
    }
 "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(64).unwrap()];
    let mut frames = [Frame::default(); 64];
    let mut vm = Vm::with_runtime(
        &m,
        &mut slots,
        &mut frames,
        Runtime::new(Limits {
            objects: 64,
            ..Limits::default()
        }),
    );
    vm.runtime.heap.enable_incremental_gc();
    for capacity in [0, 1] {
        assert_eq!(
            vm.call("main", &[Value::I64(capacity)], 10_000_000),
            Ok(Value::Bool(true))
        );
    }
    assert!(vm.runtime.heap.collections() > 10);
}

#[test]
fn close_wakes_receivers_and_keeps_buffered_order() {
    check(
        "fn wait(c:Channel<i64>)->i64{c.recv().unwrap_or(21)}fn main()->i64{let c=Channel::<i64>(0);let a=spawn wait(c);let b=spawn wait(c);yield;c.close();a.join()+b.join()}",
    );
    check(
        "fn main()->i64{let c=Channel::<i64>(2);c.send(4);c.send(2);c.close();let a=c.recv().unwrap_or(0);let b=c.recv().unwrap_or(0);a*10+b+c.recv().unwrap_or(0)}",
    );
    assert_eq!(
        run(
            "fn write(c:Channel<i64>){c.send(1);}fn main(){let c=Channel::<i64>(0);spawn write(c);yield;c.close();}"
        ),
        Err(Trap::ChannelClosed)
    );
}
#[test]
fn fair_ready_cases_and_no_self_rendezvous() {
    check("fn main()->i64{let c=Channel::<i64>(0);select{_=c.send(1)=>0, x=c.recv()=>1,else=>42}}");
    check(
        "fn main()->i64{let a=Channel::<i64>(2);let b=Channel::<i64>(2);a.send(4);a.send(5);b.send(2);b.send(3);let mut n=0;for i in 0..2 {let x=select{x=a.recv()=>x.unwrap_or(0), y=b.recv()=>y.unwrap_or(0)};n=n*10+x;}n}",
    );
}
#[test]
fn cancel_reuse_and_limits() {
    let m=compile(b"fn worker(c:Channel<i64>){yield; c.send(42);}fn main()->i64{let c=Channel::<i64>(0);let h=spawn worker(c);let x=c.recv().unwrap_or(0);h.join();x}").unwrap();
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(
        vm.task("main", &[], 500).next(),
        Some(Ok(Step::Yielded(None)))
    );
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
    assert_eq!(
        run("fn main(){let c=Channel::<i64>(-1);}"),
        Err(Trap::Bounds)
    );
    assert_eq!(
        run("fn main(){let c=Channel::<i64>(9223372036854775807);}"),
        Err(Trap::OutOfFuel)
    );
}

#[test]
fn example_and_nested_payloads() {
    check(include_str!("../../../examples/channels.tyl"));
    check("fn id<T>(n:T)->T{n} fn main()->i64{let h:Task<i64> =spawn id::<i64>(42);h.join()}");
    check(
        "fn main()->i64{let c=Channel::<Option<i64>>(1);c.send(Option::<i64>::Some(42));c.recv().unwrap_or(Option::<i64>::None).unwrap_or(0)}",
    );
}

#[test]
fn verifier_rejects_bad_forks_and_channel_cases() {
    for fault in 0..6 {
        let (types, mut functions) = compile(include_bytes!("../../../examples/channels.tyl"))
            .unwrap()
            .into_ir();
        let main = functions
            .iter_mut()
            .find(|f| f.name.as_ref() == "main")
            .unwrap();
        for i in &mut main.code {
            match (&mut i.op, fault) {
                (Op::Fork(_, id, _), 0) => *id = usize::MAX,
                (Op::Fork(_, _, args), 1) => args[0] = usize::MAX,
                (Op::Fork(dest, ..), 2) => *dest = usize::MAX,
                (Op::Select(cases, _), 3) if cases.len() == 2 => {
                    cases[0].import = Native::Recv(Type::Bool)
                }
                (Op::Select(cases, _), 4) if cases.len() == 2 => {
                    cases[0].import = Native::ChannelSend
                }
                (Op::Select(cases, _), 5) if cases.len() == 2 => {
                    cases[1].import = Native::Wait(Type::Bool);
                    main.regs[cases[1].dest] = Type::Bool;
                }
                _ => continue,
            }
            break;
        }
        assert!(verify_with(types, functions).is_err(), "fault {fault}");
    }
}

#[test]
fn scope_joins_descendants_on_all_exits() {
    for block in [
        "scope {spawn parent(c);}",
        "loop { scope {spawn parent(c);break;} }",
        "let n=scope {spawn parent(c);42};",
        "early(c);",
        "let _=fail(c);",
    ] {
        check(&format!(
            r#"
        fn child(c:Channel<i64>){{yield;c.send(42);}}
        fn parent(c:Channel<i64>){{spawn child(c);}}
        fn early(c:Channel<i64>){{scope {{spawn parent(c);return;}}}}
        fn err()->Result<i64,str>{{.Err("error")}}
        fn fail(c:Channel<i64>)->Result<i64,str>{{scope {{spawn parent(c);let n=err()?; .Ok(n)}}}}
        fn main()->i64{{
            let c=Channel::<i64>(1);
            {block}
            select {{x=c.recv()=>x.unwrap_or(0),else=>0}}
        }}
        "#
        ));
    }
}

#[test]
fn cancel_and_try_join() {
    check(
        "fn f()->i64{1/0}fn main()->i64{let task=spawn f();task.cancel();task.cancel();task.try_join().unwrap_or(42)}",
    );
    check("fn f()->i64{42}fn main()->i64{let task=spawn f();task.try_join().unwrap_or(0)}");
    check(
        "fn f()->i64{42}fn main()->i64{let task=spawn f();yield;task.cancel();task.try_join().unwrap_or(0)}",
    );
    check(
        "fn f()->i64{1/0}fn main()->i64{let task=spawn f();task.cancel();select{x=task.try_join()=>x.unwrap_or(42)}}",
    );
    assert_eq!(
        run("fn f()->i64{0}fn main()->i64{let task=spawn f();task.cancel();task.join()}"),
        Err(Trap::Cancelled)
    );
    assert_eq!(
        run("fn f()->i64{1/0}fn main()->i64{let task=spawn f();task.try_join().unwrap_or(42)}"),
        Err(Trap::DivisionByZero)
    );
}

#[test]
fn recursive_cancel_and_propagation() {
    check(
        r#"
    fn leaf(c:Channel<i64>){c.send(0);}
    fn parent(c:Channel<i64>)->i64{scope{spawn leaf(c);1}}
    fn main()->i64{
        let c=Channel::<i64>(0);
        let task=spawn parent(c);
        yield;yield;
        task.cancel();
        let n=task.try_join().unwrap_or(42);
        select{x=c.recv()=>0,else=>n}
    }"#,
    );
    check(
        "fn f()->i64{0}fn g()->i64{let t=spawn f();t.cancel();t.join()}fn main()->i64{let task=spawn g();task.try_join().unwrap_or(42)}",
    );
}
#[test]
fn rejects_old_syntax_and_illegal_scope() {
    for s in [
        "fn f(){}fn main(){task f();}",
        "fn f()->i64{0}fn main(){let h=task f();}",
        "#[no_suspend] fn main(){scope {}}",
        "fn f()->i64{0}fn main(){scope{let t=spawn f();}t.cancel();}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
}

#[test]
fn host_scope_waits_and_cancellation_invalidates_requests() {
    let m = compile(
        br#"
    #[suspend] import fn fetch()->i64;
    fn scoped()->i64{scope{let h=spawn fetch();42}}
    fn checked()->i64{let h=spawn fetch();h.try_join().unwrap_or(0)}
    fn cancelled()->i64{let h=spawn fetch();yield;h.cancel();yield;h.try_join().unwrap_or(42)}
    fn child()->i64{fetch()}
    fn parent()->i64{let h=spawn child();yield;h.cancel();yield;h.try_join().unwrap_or(42)}
    "#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 24];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("fetch", &[], Type::I64, 1, |_, _, _| {
            Ok(HostResult::Pending)
        });
    for entry in ["scoped", "checked"] {
        let mut t = vm.task(entry, &[], 500);
        let Step::Pending(id) = t.next().unwrap().unwrap() else {
            panic!()
        };
        t.complete(id, Ok(Value::I64(if entry == "scoped" { 1 } else { 42 })))
            .unwrap();
        assert_eq!(t.next(), Some(Ok(Step::Returned(Value::I64(42)))));
    }
    for entry in ["cancelled", "parent"] {
        let mut t = vm.task(entry, &[], 500);
        assert_eq!(t.next(), Some(Ok(Step::Yielded(None))));
        if entry == "parent" {
            assert!(matches!(t.next(), Some(Ok(Step::Pending(_)))));
        }
        let id = t.pending().next().unwrap();
        assert_eq!(t.next(), Some(Ok(Step::Yielded(None))));
        assert_eq!(t.pending().count(), 0);
        assert_eq!(
            t.complete(id, Ok(Value::I64(1))).unwrap_err().trap,
            Trap::InvalidHandle
        );
        assert_eq!(t.next(), Some(Ok(Step::Returned(Value::I64(42)))));
        assert_eq!(
            t.complete(id, Ok(Value::I64(1))).unwrap_err().trap,
            Trap::InvalidHandle
        );
    }
}

#[test]
fn nested_scope_does_not_wait_for_outside_work() {
    check(
        r#"
    fn work(c:Channel<i64>){c.send(42);}
    fn main()->i64{
        let c=Channel::<i64>(0);
        scope {
            spawn work(c);
            let n=scope {yield;0};
            c.recv().unwrap_or(n)
        }
    }"#,
    );
}

#[test]
fn checked_join_pattern_and_select_cancel() {
    check(include_str!("../../../examples/scope.tyl"));
    check(
        r#"
        fn worker()->i64{yield;42}
        fn main()->i64{
            let a=spawn worker();
            let b=spawn worker();
            b.cancel();
            let x:Result<i64,TaskError> = b.try_join();
            match x {
                .Ok(v) => v,
                .Err(TaskError::Cancelled) => a.join(),
            }
        }
    "#,
    );
    check(
        r#"
        fn winner()->i64{42}
        fn wait(c:Channel<i64>)->i64{c.recv().unwrap_or(0)}
        fn main()->i64{
            scope {
                let slow=spawn wait(Channel::<i64>(0));
                let fast=spawn winner();
                select{
                    n=fast=>{slow.cancel();n},
                    n=slow=>{fast.cancel();n},
                }
            }
        }
    "#,
    );
}
