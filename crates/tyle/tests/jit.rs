#![cfg(feature = "jit")]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tyle::{
    BindError, Failure, Host, Trap, Value,
    jit::VerifiedModule,
    jit::{Engine, Executable},
};

const SCRIPT: &str = "
fn hidden()->i64{0}
pub fn inc(x:i64)->i64{x+1}
pub fn plain()->i64{42}
pub fn twice(x:i64)->i64{inc(inc(x))}
pub fn text()->str{\"hello\"}";

struct Probe(Arc<AtomicUsize>);
impl Engine for Probe {
    fn compile(
        &self,
        _: &VerifiedModule,
        name: &str,
    ) -> Result<Option<Box<dyn Executable>>, String> {
        match name {
            "inc" => {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Some(Box::new(Probe(self.0.clone()))))
            }
            "plain" => Err("compiler rejected input".into()),
            "text" => Ok(None),
            _ => panic!("unselected or private entry reached compiler"),
        }
    }
}
impl Executable for Probe {
    fn code_bytes(&self) -> usize {
        12
    }
    fn call(&self, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        assert_eq!(args, &[Value::I64(4)]);
        assert_eq!(fuel, 77);
        Err(Failure {
            trap: Trap::HostError,
            span: Default::default(),
        })
    }
}

#[test]
fn engine_is_explicit_shared_and_never_replays_a_trap() {
    let count = Arc::new(AtomicUsize::new(0));
    let script = Host::new()
        .jit(Probe(count.clone()), ["inc", "inc", "text"])
        .fuel(77)
        .compile(SCRIPT)
        .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(script.jit_code_bytes("inc"), Some(12));
    assert_eq!(script.jit_code_bytes("text"), None);
    assert_eq!(script.call::<String>("text", (), 77).unwrap(), "hello");
    assert_eq!(script.call::<i64>("twice", (4i64,), 77).unwrap(), 6);
    assert_eq!(
        script.call::<i64>("inc", (true,), 77).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    assert_eq!(
        script.call::<i64>("hidden", (), 77).unwrap_err().trap,
        Trap::PermissionDenied
    );
    let mut workspace = script.clone().workspace().unwrap();
    assert_eq!(
        workspace.call::<i64>("inc", (4i64,)).unwrap_err().trap,
        Trap::HostError
    );
    let mut session = workspace.session().unwrap();
    session.set_profiling(true);
    assert_eq!(session.call::<i64>("inc", (4i64,), 77).unwrap(), 5);
    assert_eq!(session.profile().unwrap().calls, 1);
    session.set_profiling(false);
    assert_eq!(
        session.call::<i64>("inc", (4i64,), 77).unwrap_err().trap,
        Trap::HostError
    );
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[test]
fn configuration_errors_do_not_silently_fall_back() {
    let load = |name: &str| Host::new().jit(Probe(Arc::default()), [name]).load(SCRIPT);
    assert!(matches!(
        load("hidden"),
        Err(BindError::Setup {
            source: Trap::PermissionDenied
        })
    ));
    assert!(matches!(
        load("missing"),
        Err(BindError::Setup {
            source: Trap::UnknownFunction
        })
    ));
    assert!(matches!(load("plain"),Err(BindError::Jit{name,..}) if name=="plain"));
}

#[cfg(feature = "jit-cranelift")]
#[test]
fn cranelift_uses_the_typed_host_and_shares_code_across_threads() {
    use tyle::jit::Cranelift;
    let script = Host::new()
        .jit(Cranelift, ["inc", "text", "twice"])
        .compile(SCRIPT)
        .unwrap();
    assert!(script.jit_code_bytes("inc").unwrap() > 0);
    assert!(script.jit_code_bytes("twice").is_some());
    for name in ["plain", "text"] {
        assert_eq!(script.jit_code_bytes(name), None);
    }
    let vm = Host::new().compile(SCRIPT).unwrap();
    assert_eq!(vm.jit_code_bytes("inc"), None);
    for n in [i64::MAX, 9007199254740993] {
        for fuel in 0..6 {
            assert_eq!(
                script.call::<i64>("inc", (n,), fuel),
                vm.call::<i64>("inc", (n,), fuel)
            );
        }
    }
    std::thread::scope(|scope| {
        for i in 0..4i64 {
            let clone = script.clone();
            scope.spawn(move || assert_eq!(clone.call::<i64>("inc", (i,), 100).unwrap(), i + 1));
        }
    });
    let mut app = Host::new()
        .jit(Cranelift, ["inc", "text"])
        .load(SCRIPT)
        .unwrap();
    assert!(app.jit_code_bytes("inc").is_some());
    assert_eq!(app.call::<i64>("inc", (41i64,)).unwrap(), 42);
    assert_eq!(app.call::<String>("text", ()).unwrap(), "hello");
    assert!(matches!(
        Host::new()
            .jit(Cranelift, ["inc"])
            .compile(&format!("{SCRIPT} import fn denied()->i64;")),
        Err(BindError::Link {
            source: Failure {
                trap: Trap::PermissionDenied,
                ..
            }
        })
    ));
}

#[cfg(feature = "jit-cranelift")]
#[test]
fn inlining_respects_the_hosts_stack_limit() {
    let s = Host::new()
        .stack_depth(1)
        .jit(tyle::jit::Cranelift, ["twice"])
        .compile(SCRIPT)
        .unwrap();
    assert!(s.jit_code_bytes("twice").is_none());
    assert_eq!(
        s.call::<i64>("twice", (1i64,), 100).unwrap_err().trap,
        Trap::StackLimit
    );
}
