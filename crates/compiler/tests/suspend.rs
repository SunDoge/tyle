use tyle_compiler::compile;
use tyle_vm::*;

const TWO: &str = r#"
    #[suspend] import fn fetch(n:i64)->i64;
    fn read_value(n:i64)->i64{return fetch(n)+n;}
    fn child(n:i64)->void{yield read_value(n);}
    fn main()->i64{task child(1); task child(2); return 42;}
"#;
fn request(task: &mut Task<'_, '_, '_>) -> RequestId {
    let Step::Pending(id) = task.next().unwrap().unwrap() else {
        panic!()
    };
    id
}
#[test]
fn out_of_order_and_cancel() {
    let m = compile(TWO.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 64];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(
        vm.call("main", &[], 500).unwrap_err().trap,
        Trap::PermissionDenied
    );
    vm.runtime
        .grant("fetch", &[Type::I64], Type::I64, 1, |_, _| panic!());
    assert_eq!(
        vm.call("main", &[], 500).unwrap_err().trap,
        Trap::PermissionDenied
    );
    vm.runtime
        .grant_suspend("fetch", &[Type::I64], Type::I64, 1, |_, args, _| {
            assert!(matches!(args, [Value::I64(1 | 2)]));
            Ok(HostResult::Pending)
        });
    assert_eq!(
        vm.call("main", &[], 500).unwrap_err().trap,
        Trap::WouldBlock
    );
    let stale = request(&mut vm.task("main", &[], 500));
    let mut task = vm.task("main", &[], 500);
    let a = request(&mut task);
    assert!(!task.is_waiting());
    let b = request(&mut task);
    assert_ne!(a, b);
    assert!(task.is_waiting());
    assert_eq!(task.next(), None);
    assert_eq!(task.pending().count(), 2);
    assert_eq!(
        task.complete(stale, Ok(Value::I64(0))).unwrap_err().trap,
        Trap::InvalidHandle
    );
    task.complete(b, Ok(Value::I64(20))).unwrap();
    assert_eq!(
        task.complete(b, Ok(Value::I64(5))).unwrap_err().trap,
        Trap::InvalidHandle
    );
    assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(22))))));
    assert_eq!(task.next(), Some(Ok(Step::Waiting)));
    assert!(task.is_waiting());
    task.complete(a, Ok(Value::I64(10))).unwrap();
    assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(11))))));
    assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
    assert_eq!(task.next(), None);
}

#[test]
fn checked_completion_and_rollback() {
    let m = compile(
        br#"#[suspend] import fn read()->str;
        fn main()->str{let _=build::action("request","input");return read()+"!";}"#,
    )
    .unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime.allow_actions();
    vm.runtime
        .grant_suspend("read", &[], Type::Str, 10, |_, _, _| {
            Ok(HostResult::Pending)
        });
    for (result, trap) in [
        (Err(Trap::HostError), Trap::HostError),
        (Ok(Value::Bool(false)), Trap::SignatureMismatch),
    ] {
        let mut task = vm.task("main", &[], 500);
        let id = request(&mut task);
        let failure = task.complete(id, result).unwrap_err();
        assert_eq!(failure.trap, trap);
        assert!(failure.span.end > failure.span.start);
        assert_eq!(task.next(), None);
        assert!(task.runtime().actions().is_empty());
    }
    let mut task = vm.task("main", &[], 500);
    let id = request(&mut task);
    let text = task.text("ok").unwrap();
    task.complete(id, Ok(text)).unwrap();
    let Step::Returned(v) = task.next().unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(task.runtime().heap.as_str(v), Ok("ok!"));
}

#[test]
fn identical_budget_ready_or_pending() {
    let m = compile(b"#[suspend] import fn read()->i64; fn main()->i64{return read()+1;}").unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for fuel in 0..20 {
        vm.runtime
            .grant_suspend("read", &[], Type::I64, 5, |_, _, _| {
                Ok(HostResult::Ready(Value::I64(41)))
            });
        let expected = vm.task("main", &[], fuel).next();
        vm.runtime
            .grant_suspend("read", &[], Type::I64, 5, |_, _, _| Ok(HostResult::Pending));
        let mut task = vm.task("main", &[], fuel);
        let result = match task.next() {
            Some(Ok(Step::Pending(id))) => {
                task.complete(id, Ok(Value::I64(41))).unwrap();
                task.next()
            }
            other => other,
        };
        assert_eq!(expected, result);
        if fuel == 19 {
            assert_eq!(result, Some(Ok(Step::Returned(Value::I64(42)))));
        }
    }
}
#[test]
fn suspension_contracts() {
    let good = "interface Draw{#[no_suspend] fn draw(self)->i64;}
        #[implements(Draw)] struct S{}
        impl S{#[no_suspend] fn draw(self)->i64{return 42;}}
        #[no_suspend] fn render(x:Draw)->i64{return x.draw();}
        fn main()->i64{return render(S{});}";
    compile(good.as_bytes()).unwrap();
    for src in [
        good.replace("return 42;","yield;return 42;"),
        good.replace("impl S{#[no_suspend]","impl S{"),
        "fn a()->i64{return b();} fn b()->i64{yield;return a();} #[no_suspend] fn c()->i64{return a();}".into(),
        "fn id<T>(v:T)->T{yield;return v;} #[no_suspend] fn f()->i64{return id(1);}".into(),
        "fn inner()->i64{yield;return 0;} #[pure] fn outer()->i64{return inner();}".into()
    ]{assert!(compile(src.as_bytes()).is_err(),"{src}");}
}

#[test]
fn names_and_effects() {
    let m = compile(b"fn async(await:i64)->i64{return await;} fn main()->i64{return async(42);}")
        .unwrap();
    let mut slots = [Slot::default(); 64];
    let mut frames = [Frame::default(); 8];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut frames).call("main", &[], 50),
        Ok(Value::I64(42))
    );
    let m = compile(b"#[suspend] import fn wait()->bool; fn main()->bool{return wait();}").unwrap();
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("wait", &[], Type::I64, 1, |_, _, _| panic!());
    assert_eq!(
        vm.task("main", &[], 50).next().unwrap().unwrap_err().trap,
        Trap::SignatureMismatch
    );
    vm.runtime
        .grant_suspend("wait", &[], Type::Bool, 1, |_, _, _| {
            Ok(HostResult::Ready(Value::I64(1)))
        });
    assert_eq!(
        vm.task("main", &[], 50).next().unwrap().unwrap_err().trap,
        Trap::SignatureMismatch
    );
}

#[test]
fn message_replies_are_bound_to_live_requests_and_their_module() {
    let src = b"#[suspend] import fn read()->str; fn main()->str{read()}";
    let m = compile(src).unwrap();
    let other = compile(src).unwrap();
    let limits = MessageLimits::default();
    let reply = |module: &VerifiedModule| {
        let mut heap = Heap::new(Limits::default());
        let v = heap.text("owned").unwrap();
        MessagePayload::capture(module.registry(), &heap, v, limits).unwrap()
    };
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("read", &[], Type::Str, 0, |_, _, _| Ok(HostResult::Pending));
    let stale = {
        let mut task = vm.task("main", &[], 100);
        let id = request(&mut task);
        let failure = task
            .complete_message(id, Ok(reply(&other)), limits)
            .unwrap_err();
        assert_eq!(failure.trap, Trap::InvalidHandle);
        assert!(failure.span.end > failure.span.start);
        id
    };
    let mut task = vm.task("main", &[], 100);
    let id = request(&mut task);
    assert_ne!(id.get(), stale.get());
    let before = task.runtime().heap.live();
    assert_eq!(
        task.complete_message(stale, Ok(reply(&m)), limits)
            .unwrap_err()
            .trap,
        Trap::InvalidHandle
    );
    assert_eq!(task.runtime().heap.live(), before);
    task.complete_message(id, Ok(reply(&m)), limits).unwrap();
    let Step::Returned(v) = task.next().unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(task.runtime().heap.as_str(v).unwrap(), "owned");
}
