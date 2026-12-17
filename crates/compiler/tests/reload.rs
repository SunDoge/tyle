use tyle_compiler::{compile, reload::*};
use tyle_vm::*;
const V1: &[u8] = include_bytes!("../../../examples/reload/v1.tyl");
const V2: &[u8] = include_bytes!("../../../examples/reload/v2.tyl");

fn closed(_: &VerifiedModule) -> Result<Runtime<'static>, Trap> {
    Ok(Runtime::default())
}

#[test]
fn upgrade() {
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 8];
    let mut w = Workspace {
        slots: &mut slots,
        frames: &mut frames,
        fuel: 10000,
    };
    let mut app = LiveModule::load(V1, closed, &mut w).unwrap();
    app.call("click", &[], &mut w).unwrap();
    let old = app.reload(V2, closed, &mut w).unwrap();
    let before = old.runtime().heap.values(old.state()).unwrap();
    let after = app.runtime().heap.values(app.state()).unwrap();
    assert_eq!(after[2..], [Value::Bool(true), Value::I64(1)]);
    assert_eq!(app.runtime().heap.as_str(after[1]), Ok("Ada"));
    assert_eq!(
        app.runtime().heap.as_str(before[2]),
        Err(Trap::InvalidHandle)
    );
    app.call("click", &[], &mut w).unwrap();
    assert_eq!(
        app.runtime().heap.values(app.state()).unwrap()[3],
        Value::I64(3)
    );
    app.reload(V1, closed, &mut w).unwrap();
    assert_eq!(
        app.runtime().heap.values(app.state()).unwrap()[1],
        Value::I64(3)
    );
}

#[test]
fn invalid_schemas() {
    for src in [
        "#[state] enum S{A}",
        "#[state] struct A{} #[state] struct B{}",
        "#[state] struct S{x:i64} fn init()->S{return S{x:0};}",
        "#[state] struct S{} #[pure] fn init()->i64{return 1;}",
        "#[state] struct S{x:Array<i64>} #[pure] fn init()->S{return S{x:Array<i64>()};}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn failed_candidates_do_not_change_active_generation() {
    let mut slots = [Slot::default(); 256];
    let mut frames = [Frame::default(); 8];
    let mut w = Workspace {
        slots: &mut slots,
        frames: &mut frames,
        fuel: 10000,
    };
    let mut app = LiveModule::load(V1, closed, &mut w).unwrap();
    let original = app.state();
    let code = app.module().clone();
    for bad in [
        "bad",
        "fn f()->bool{return true;}",
        "#[state] struct AppState { count:bool } #[pure] fn init()->AppState{return AppState{count:false};}",
        "#[state] struct AppState {} #[pure] fn init()->AppState{return AppState{};} import fn secret()->i64;",
        "#[state] struct AppState { count:i64 } #[pure] fn init()->AppState{return AppState{count:1/0};}",
    ] {
        assert!(app.reload(bad.as_bytes(), closed, &mut w).is_err(), "{bad}");
        assert_eq!(app.version(), 1);
        assert_eq!(app.state(), original);
        assert!(std::sync::Arc::ptr_eq(app.module(), &code));
    }
    w.fuel = 1;
    assert!(matches!(
        app.reload(V2, closed, &mut w),
        Err(ReloadError::Execution {
            source: Failure {
                trap: Trap::OutOfFuel,
                ..
            }
        })
    ));
    w.fuel = 10000;
    assert!(matches!(
        app.reload(
            V2,
            |_| Ok(Runtime::new(Limits {
                objects: 0,
                ..Limits::default()
            })),
            &mut w
        ),
        Err(ReloadError::Execution {
            source: Failure {
                trap: Trap::HeapLimit,
                ..
            }
        })
    ));
    assert_eq!(app.state(), original);
    app.call("click", &[], &mut w).unwrap();
    assert_eq!(
        app.runtime().heap.values(app.state()).unwrap()[1],
        Value::I64(1)
    );
}

#[test]
fn old_tasks_keep_their_own_version() {
    let src = "#[state] struct Store{n:i64} #[pure] fn init()->Store{return Store{n:1};} fn worker()->i64{yield;return 42;}";
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut w = Workspace {
        slots: &mut slots,
        frames: &mut frames,
        fuel: 100,
    };
    let mut app = LiveModule::load(src.as_bytes(), closed, &mut w).unwrap();
    let code = app.module().clone();
    let mut task_slots = [Slot::default(); 32];
    let mut task_frames = [Frame::default(); 4];
    let mut vm = Vm::new(&code, &mut task_slots, &mut task_frames);
    let mut task = vm.task("worker", &[], 100);
    assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
    app.reload(src.replace("42", "43").as_bytes(), closed, &mut w)
        .unwrap();
    assert_eq!(
        Vm::new(app.module(), w.slots, w.frames).call("worker", &[], 100),
        Ok(Value::I64(43))
    );
    assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
}

#[test]
fn errors_preserve_causes_and_byte_ranges() {
    use std::error::Error;
    let span = Span { start: 4, end: 9 };
    let failure = Failure {
        trap: Trap::OutOfFuel,
        span,
    };
    let error = ReloadError::from(failure);
    let cause = error.source().unwrap();
    assert_eq!(cause.to_string(), "OutOfFuel at bytes 4..9");
    assert_eq!(
        cause.source().unwrap().downcast_ref::<Trap>(),
        Some(&Trap::OutOfFuel)
    );
    let diagnostic = tyle_compiler::Diagnostic::from(VerifyError {
        message: "bad register",
        span,
    });
    assert_eq!(diagnostic.to_string(), "E300 bad register at bytes 4..9");
    assert!(
        ReloadError::from(diagnostic)
            .source()
            .unwrap()
            .is::<tyle_compiler::Diagnostic>()
    );
}
