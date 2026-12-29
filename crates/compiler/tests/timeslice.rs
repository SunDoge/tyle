use std::task::{Context, Poll, Waker};
use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn expiration_preserves_total_fuel_and_terminal_state() {
    let module = compile(b"fn spin()->i64 {loop{}} fn answer()->i64{42}").unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let out = vm.call("spin", &[], 7).unwrap_err();
    assert_eq!(out.trap, Trap::OutOfFuel);
    let mut task = vm.task("spin", &[], 7);
    for n in [0, 3, 0, 3] {
        assert_eq!(task.resume(n), Some(Ok(Step::TimeSliceExpired)));
    }
    assert_eq!(task.resume(1), Some(Err(out)));
    assert_eq!(task.resume(1), None);
    drop(task);
    let mut task = vm.task("answer", &[], 2);
    assert_eq!(task.resume(1), Some(Ok(Step::TimeSliceExpired)));
    assert_eq!(task.resume(1), Some(Ok(Step::Returned(Value::I64(42)))));
    assert_eq!(task.next(), None);
}

#[test]
fn all_fuel_boundaries_match_unsliced_execution() {
    let dispatch = r#"
        interface Number { fn number(delta:i64=1)->i64; }
        struct A{} impl A {fn number(self, n:i64)->i64{10+n}}
        struct B{} impl B {fn number(self, n:i64)->i64{20+n}}
        struct C{} impl C {fn number(self, n:i64)->i64{30+n}}
        struct D{} impl D {fn number(self, n:i64)->i64{40+n}}
        fn read(x:Number)->i64{x.number()}
        fn main()->i64{read(A{})+read(B{})+read(C{})+read(D{})}
    "#;
    let m = compile(dispatch.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 64];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut frames).call("main", &[], 10000),
        Ok(Value::I64(104))
    );
    for source in [
        dispatch,
        "struct S{x:i64,y:i64}fn bump(p:&mut S){p.x+=1;}fn main()->i64{let mut a=S{x:40,y:0};a.y=1;bump(&mut a);a.x+a.y}",
        "fn id(n:i64)->i64{n} fn sq(n:i64)->i64{n*n} fn inc(n:i64)->i64{n+1} fn main()->i64{sq(inc(id(2)))}",
        "fn inc(n:i64)->i64{n+1} fn main()->i64{inc(9223372036854775807)}",
        "fn main()->i64{let mut x=13;let mut i=0;while i<10{if x<127{x=x*3+7;}else{x=x-97;}i=i+1;}x}",
        "fn inc(x:i64,y:i64)->i64{x+y}fn main()->i64{let mut x=0;while x<10{x=inc(x,1);}x}",
        "fn main()->i64{let d=Map::<i64,i64>().put(0,1);let mut x=0;let mut i=0;while i<6{x=x+d[i&0];i=i+1;}x}",
        "fn main()->i64{let mut x=13;let mut i=0;while i<10{x=(x+i)^(x&127);i=i+1;}x}",
        include_str!("../../../examples/tasks.tyl"),
        "fn main()->i64{let mut a=3;for i in 0..14{a=(a+i)*3-a*2;}a}",
        include_str!("../../../examples/sum.tyl"),
        "fn fib(n:i64)->i64{if n<2{return n;}fib(n-1)+fib(n-2)} fn main()->i64{fib(6)}",
        "fn main()->i64{(0..30).filter(|i|i<15).map(|n|n*n).sum()}",
        "fn main()->i64{let a=Vec::<i64>(1,2,3,4,5);a[3]}",
        "fn main()->i64{let mut i=0;while i<5{i=i+1;} i/0}",
    ] {
        let m = compile(source.as_bytes()).unwrap();
        let mut slots = [Slot::default(); 256];
        let mut frames = [Frame::default(); 64];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        for fuel in (0..350).chain([10_000]) {
            let expected = vm.task("main", &[], fuel).collect::<Vec<_>>();
            for limit in [1, 2, 7, 32] {
                let mut task = vm.task("main", &[], fuel);
                let mut observed = vec![];
                let mut slices = 0;
                while let Some(event) = task.resume(limit) {
                    if event == Ok(Step::TimeSliceExpired) {
                        slices += 1;
                        assert!(slices <= fuel / limit);
                    } else {
                        observed.push(event);
                    }
                }
                assert_eq!(observed, expected, "{source} fuel={fuel} limit={limit}");
                drop(task);
                vm.runtime.collect(&[]);
            }
        }
    }
}

#[test]
fn pending_requests_are_not_reissued() {
    let m = compile(b"#[suspend] import fn fetch()->i64; fn main()->i64{fetch()+1}").unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime
        .grant_suspend("fetch", &[], Type::I64, 20, |_, _, _| {
            Ok(HostResult::Pending)
        });
    let mut task = vm.task("main", &[], 64);
    assert_eq!(task.resume(0), Some(Ok(Step::TimeSliceExpired)));
    // The first instruction enters the generated import wrapper.
    assert_eq!(task.resume(1), Some(Ok(Step::TimeSliceExpired)));
    let Step::Pending(id) = task.resume(1).unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(task.resume(1), Some(Ok(Step::Waiting)));
    assert_eq!(task.next(), None);
    assert_eq!(task.pending().collect::<Vec<_>>(), vec![id]);
    task.complete(id, Ok(Value::I64(41))).unwrap();
    assert_eq!(task.resume(1), Some(Ok(Step::TimeSliceExpired)));
    assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
}

#[test]
fn async_driver_yields_to_executor_even_without_script_yield() {
    let m = compile(b"fn main()->i64{loop{}}").unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut f = std::pin::pin!(vm.task("main", &[], 10_001).drive());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(f.as_mut().poll(&mut cx).is_pending());
    assert!(matches!(
        f.as_mut().poll(&mut cx),
        Poll::Ready(Err(Failure {
            trap: Trap::OutOfFuel,
            ..
        }))
    ));
}

#[test]
fn dropping_an_expired_slice_rolls_back_actions() {
    let m = compile(br#"fn main()->i64{let _=build::action("build","file");loop{}}"#).unwrap();
    let mut slots = [Slot::default(); 64];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime.allow_actions();
    let mut task = vm.task("main", &[], 1000);
    assert_eq!(task.resume(20), Some(Ok(Step::TimeSliceExpired)));
    assert_eq!(task.runtime().actions().len(), 1);
    assert_eq!(task.resume(20), Some(Ok(Step::TimeSliceExpired)));
    assert_eq!(task.runtime().actions().len(), 1);
    drop(task);
    assert!(vm.runtime.actions().is_empty());
}

#[test]
fn fused_instructions_do_not_overrun_the_quantum() {
    for source in [
        "fn main()->i64{let mut a=3;for i in 0..14{a=(a+i)*3-a*2;}a}",
        include_str!("../../../examples/sum.tyl"),
        "fn fib(n:i64)->i64{if n<2{return n;}fib(n-1)+fib(n-2)} fn main()->i64{fib(6)}",
        "fn main()->i64{(0..80).filter(|i|i<45).map(|n|n*n).sum()}",
    ] {
        let m = compile(source.as_bytes()).unwrap();
        let mut slots = [Slot::default(); 256];
        let mut frames = [Frame::default(); 32];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        // These scalar-only programs cost exactly one fuel per instruction.
        let mut low = 1;
        let mut high = 10000;
        while low < high {
            let mid = (low + high) / 2;
            if vm.call("main", &[], mid).is_ok() {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        let expected = vm.call("main", &[], high).unwrap();
        for slice in [1, 2, 3, 7, 23, 100, high - 1, high] {
            let mut task = vm.task("main", &[], u64::MAX);
            for _ in 1..high.div_ceil(slice) {
                assert_eq!(task.resume(slice), Some(Ok(Step::TimeSliceExpired)));
            }
            assert_eq!(task.resume(slice), Some(Ok(Step::Returned(expected))));
        }
    }
}

#[test]
fn custom_poll_budget_is_shared_across_yields_and_wakes_host() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::task::Wake;
    struct Counter(AtomicUsize);
    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let m = compile(b"fn main()->i64{yield;yield;42}").unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let count = Arc::new(Counter(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(
        vm.task("main", &[], 4)
            .drive_with_slice(2.try_into().unwrap())
    );
    assert!(f.as_mut().poll(&mut cx).is_pending());
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready(Ok(Value::I64(42))));
}
