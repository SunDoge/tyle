use std::{
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use tyle::{
    Callback, Module, Trap, Tyle, Value, Vm,
    vm::{Frame, Slot},
};
macro_rules! machine {
    ($module:ident,$vm:ident) => {
        let mut slots = vec![Slot::default(); $module.slots_for_depth(64).unwrap()];
        let mut frames = [Frame::default(); 64];
        let mut $vm = Vm::new(&$module, &mut slots, &mut frames);
    };
}

#[test]
fn public_indexed_calls_and_module_identity() {
    let source = r#"
        fn hidden(n:i64)->i64{return n+1;}
        pub fn add(x:i64,y:i64)->i64{return hidden(x)+y-1;}
        #[pure] pub fn identity(n:u64)->u64{return n;}
    "#;
    let m = Module::compile(source).unwrap();
    let f = m.function::<(i64, i64), i64>("add").unwrap();
    assert!(matches!(
        m.function::<(i64,), i64>("hidden"),
        Err(Trap::PermissionDenied)
    ));
    assert!(matches!(
        m.function::<(i64, bool), i64>("add"),
        Err(Trap::SignatureMismatch)
    ));
    assert!(matches!(
        m.function::<(i64, i64), u64>("add"),
        Err(Trap::SignatureMismatch)
    ));
    machine!(m, vm);
    assert_eq!(
        f.call(&mut vm, (20, 22), 1).unwrap_err().trap,
        Trap::OutOfFuel
    );
    assert_eq!(f.call(&mut vm, (20, 22), 100), Ok(42));
    let id = m.function::<(u64,), u64>("identity").unwrap();
    assert_eq!(id.call(&mut vm, (u64::MAX,), 100), Ok(u64::MAX));
    let m2 = Module::compile(source).unwrap();
    machine!(m2, fresh);
    assert_eq!(
        f.call(&mut fresh, (1, 2), 100).unwrap_err().trap,
        Trap::InvalidHandle
    );
    assert!(Module::compile("pub import fn secret()->i64;").is_err());
    assert!(Module::compile("pub").is_err());
    assert!(Module::compile("pub fn id<T>(x:T)->T{return x;}").is_err());
}

#[derive(Debug, Tyle, PartialEq, Clone)]
struct Person {
    name: String,
    scores: Vec<i64>,
    age: Option<u8>,
}
#[derive(Debug, Tyle, PartialEq, Clone)]
enum Event {
    Clear,
    Update(Person),
    Move { x: f64, y: f64 },
}
#[tyle::export]
fn process(event: Event) -> Result<Option<Event>, String> {
    match event {
        Event::Clear => Err("cleared".into()),
        other => Ok(Some(other)),
    }
}
#[tyle::export]
fn lengths(text: &str, data: &[u8]) -> i64 {
    (text.len() + data.len()) as i64
}
#[test]
fn derive_nested_and_borrowed_conversion() {
    let source = [
        Person::declaration(),
        Event::declaration(),
        process::declaration(),
        lengths::declaration(),
        r#"
        pub fn send(e:Event)->Result<Option<Event>,str>{return process(e);}
        pub fn measure(s:str,b:bytes)->i64{return lengths(s,b);}
        pub fn array(a:Array<Event>)->Array<Event>{return a;}
        pub fn shared(p:ptr<Person>)->ptr<Person>{return p;}
    "#
        .into(),
    ]
    .join("\n");
    let m = Module::compile(source).unwrap();
    machine!(m, vm);
    process::grant(&m, &mut vm.runtime, 1).unwrap();
    lengths::grant(&m, &mut vm.runtime, 1).unwrap();
    let send = m
        .function::<(Event,), Result<Option<Event>, String>>("send")
        .unwrap();
    let p = Person {
        name: "你好".into(),
        scores: vec![1, 2, 3],
        age: Some(9),
    };
    let events = vec![
        Event::Update(p.clone()),
        Event::Move { x: 1.25, y: 42. },
        Event::Clear,
    ];
    for e in events.clone() {
        assert_eq!(send.call(&mut vm, (e.clone(),), 1000), Ok(process(e)));
    }
    let array = m.function::<(Vec<Event>,), Vec<Event>>("array").unwrap();
    assert_eq!(array.call(&mut vm, (events.clone(),), 1000), Ok(events));
    let shared = m.function::<(Arc<Person>,), Arc<Person>>("shared").unwrap();
    let obj = Arc::new(p);
    assert!(Arc::ptr_eq(
        &shared.call(&mut vm, (obj.clone(),), 100).unwrap(),
        &obj
    ));
    vm.runtime.collect(&[]);
    assert_eq!(Arc::strong_count(&obj), 1);
    let measure = m.function::<(&str, &[u8]), i64>("measure").unwrap();
    assert_eq!(measure.call(&mut vm, ("🦀", &[255, 0]), 100), Ok(6));
    let wrong =
        Module::compile("struct Person {name:i64} pub fn read(p:Person)->Person{return p;}")
            .unwrap();
    assert!(matches!(
        wrong.function::<(Person,), Person>("read"),
        Err(Trap::SignatureMismatch)
    ));
}

#[tyle::export]
trait Widget {
    fn draw(&self, scale: i64) -> i64;
    fn visible(&self) -> bool;
}
impl Widget for i64 {
    fn draw(&self, scale: i64) -> i64 {
        self * scale
    }
    fn visible(&self) -> bool {
        true
    }
}
#[test]
fn generated_trait_adapter() {
    let object: Box<dyn Widget + Send + Sync> = Box::new(21i64);
    let m = Module::compile(
        WidgetBinding::declaration()
            + r#"
        fn render(w:Widget)->i64{if w.visible(){return w.draw(2);}return 0;}
        pub fn paint(p:ptr<RustWidget>)->i64{return render(WidgetAdapter{handle:p});}
    "#,
    )
    .unwrap();
    machine!(m, vm);
    assert_eq!(vm.runtime.link(&m), Err(Trap::PermissionDenied));
    let widget = WidgetBinding::grant(&m, &mut vm.runtime, 2).unwrap();
    vm.runtime.link(&m).unwrap();
    let handle = widget.borrow(&mut vm.runtime.heap, &object).unwrap();
    assert_eq!(vm.call("paint", &[handle], 1000), Ok(Value::I64(42)));
}

static EVENT: Mutex<Option<Callback<(i64,), i64>>> = Mutex::new(None);
#[tyle::export]
fn on_click(callback: Callback<(i64,), i64>) -> bool {
    *EVENT.lock().unwrap() = Some(callback);
    true
}
#[test]
fn delayed_callback_resolves_public_signatures_and_survives_gc() {
    let m = Module::compile(
        on_click::declaration()
            + r#"
        pub fn register(name:str)->bool{return on_click(name);}
        pub fn save(x:i64)->i64{return x+1;}
        fn hidden(x:i64)->i64{return x;}
    "#,
    )
    .unwrap();
    machine!(m, vm);
    on_click::grant(&m, &mut vm.runtime, 1).unwrap();
    let register = m.function::<(&str,), bool>("register").unwrap();
    assert_eq!(
        register.call(&mut vm, ("hidden",), 100).unwrap_err().trap,
        Trap::PermissionDenied
    );
    assert_eq!(
        register.call(&mut vm, ("register",), 100).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    assert_eq!(register.call(&mut vm, ("save",), 100), Ok(true));
    vm.runtime.collect(&[]);
    let callback = EVENT.lock().unwrap().take().unwrap();
    assert_eq!(callback.call(&mut vm, (41,), 100), Ok(42));
}

#[tyle::export]
async fn fetch(name: String) -> String {
    let mut first = true;
    std::future::poll_fn(|cx| {
        if std::mem::take(&mut first) {
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    name + "!"
}
#[test]
fn rust_future_bridge_and_cancellation() {
    let m = Module::compile(fetch::declaration() + "pub fn read()->str{return fetch(\"ok\");}")
        .unwrap();
    machine!(m, vm);
    fetch::grant(&m, &mut vm.runtime, 5).unwrap();
    let read = m.function::<(), String>("read").unwrap();
    assert_eq!(
        read.call(&mut vm, (), 100).unwrap_err().trap,
        Trap::WouldBlock
    );
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut future = pin!(read.call_async(&mut vm, (), 100));
        assert!(future.as_mut().poll(&mut cx).is_pending());
    }
    let mut future = pin!(read.call_async(&mut vm, (), 100));
    assert!(future.as_mut().poll(&mut cx).is_pending());
    assert_eq!(future.as_mut().poll(&mut cx), Poll::Ready(Ok("ok!".into())));
}

#[derive(Tyle)]
struct Tree {
    children: Vec<Tree>,
}
#[test]
fn recursive_derive_is_rejected_at_binding() {
    let m = Module::compile(Tree::declaration() + "pub fn tree(t:Tree)->Tree{return t;}").unwrap();
    assert!(matches!(
        m.function::<(Tree,), Tree>("tree"),
        Err(Trap::SignatureMismatch)
    ));
}

use std::sync::atomic::{AtomicUsize, Ordering};
static LIVE: AtomicUsize = AtomicUsize::new(0);
struct Pending;
impl Drop for Pending {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}
#[tyle::export]
async fn block() {
    LIVE.fetch_add(1, Ordering::SeqCst);
    let _pending = Pending;
    std::future::pending::<()>().await;
}
#[test]
fn cancellation_drops_all_parked_futures_and_rolls_back_actions() {
    let m = Module::compile(
        block::declaration()
            + r#"
        fn child()->void{block();}
        pub fn wait()->void{let _=build::action("begin",""); task child();task child();}
        pub fn reuse()->void{return;}
    "#,
    )
    .unwrap();
    machine!(m, vm);
    block::grant(&m, &mut vm.runtime, 1).unwrap();
    vm.runtime.allow_actions();
    let wait = m.function::<(), ()>("wait").unwrap();
    {
        let mut future = pin!(wait.call_async(&mut vm, (), 1000));
        assert!(
            future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(LIVE.load(Ordering::SeqCst), 2);
    }
    assert_eq!(LIVE.load(Ordering::SeqCst), 0);
    assert!(vm.runtime.actions().is_empty());
    assert_eq!(
        m.function::<(), ()>("reuse")
            .unwrap()
            .call(&mut vm, (), 100),
        Ok(())
    );
}

#[tyle::export]
fn trim(s: &str) -> &str {
    s.trim()
}
#[test]
fn borrowed_export_and_runtime_binding() {
    let src = trim::declaration() + "pub fn test(s:str)->str{return trim(s);}";
    let m = Module::compile(&src).unwrap();
    let other = Module::compile(&src).unwrap();
    machine!(m, vm);
    trim::grant(&m, &mut vm.runtime, 2).unwrap();
    assert_eq!(vm.runtime.link(&other), Err(Trap::InvalidHandle));
    assert_eq!(
        trim::grant(&other, &mut vm.runtime, 2),
        Err(Trap::InvalidHandle)
    );
    let f = m.function::<(&str,), &str>("test").unwrap();
    assert_eq!(f.call(&mut vm, (" 你好 ",), 100), Ok("你好"));
}

#[test]
fn shared_payload_cannot_expand_without_limit() {
    let m = Module::compile(
        "pub fn repeat(s:str)->Array<str>{return Array<str>(s,s,s,s,s,s,s,s,s,s,s,s,s,s,s,s,s);}",
    )
    .unwrap();
    machine!(m, vm);
    let repeat = m.function::<(&str,), Vec<String>>("repeat").unwrap();
    let text = "x".repeat(1 << 20);
    assert_eq!(
        repeat
            .call(&mut vm, (&text,), 100_000_000)
            .unwrap_err()
            .trap,
        Trap::HeapLimit
    );
    assert_eq!(repeat.call(&mut vm, ("ok",), 1000).unwrap().len(), 17);
}

use tyle::Closure;
static CLICK: Mutex<Option<Closure<(i64,), String>>> = Mutex::new(None);
#[tyle::export(trailing)]
fn button(title: &str, handler: Closure<(i64,), String>) {
    assert_eq!(title, "Open");
    *CLICK.lock().unwrap() = Some(handler);
}
#[test]
fn gui_closure_survives_return_and_collection() {
    let src = button::declaration()
        + r#"
    pub fn setup(name:str)->void{
        let text=name+"!";
        button("Open") [text] |n| { if n==1 {return text;} return "skip"; };
    }
    "#;
    let m = Module::compile(&src).unwrap();
    machine!(m, vm);
    button::grant(&m, &mut vm.runtime, 2).unwrap();
    let setup = m.function::<(&str,), ()>("setup").unwrap();
    setup.call(&mut vm, ("hello",), 500).unwrap();
    let handler = CLICK.lock().unwrap().take().unwrap();
    let guard = vm.persist(handler.clone()).unwrap();
    let weak = guard.downgrade();
    let retained = guard.clone();
    drop(guard);
    vm.runtime.collect(&[]);
    assert_eq!(weak.get(&vm), Some(handler.root()));
    assert_eq!(retained.call(&mut vm, (1,), 500), Ok("hello!".to_string()));
    assert_eq!(handler.call(&mut vm, (1,), 500), Ok("hello!".to_string()));
    assert_eq!(handler.call(&mut vm, (2,), 500), Ok("skip".to_string()));
    machine!(m, other);
    assert_eq!(
        handler.call(&mut other, (1,), 500).unwrap_err().trap,
        Trap::InvalidHandle
    );
    drop(retained);
    vm.runtime.collect(&[]);
    assert!(weak.get(&vm).is_none());
    assert_eq!(
        handler.call(&mut vm, (1,), 500).unwrap_err().trap,
        Trap::InvalidHandle
    );
}

#[test]
fn embedded_tests_are_discovered_without_execution() {
    let (module, names) = Module::compile_with_tests(
        r#"
        fn helper() -> bool { true }
        #[test] fn passes() -> bool { helper() }
        #[test] fn traps() -> bool { 1 / 0 == 0 }
        "#,
    )
    .unwrap();
    assert_eq!(names, ["passes", "traps"]);
    machine!(module, vm);
    assert!(matches!(
        vm.call(&names[0], &[], 1000),
        Ok(Value::Bool(true))
    ));
    assert!(vm.call(&names[1], &[], 1000).is_err());
    assert!(Module::compile_with_tests("#[test] fn wrong() -> i64 { 1 }").is_err());
}

#[test]
fn mapped_array_borrows_strings_from_the_vm() {
    #[derive(Tyle)]
    struct Row<'a> {
        text: &'a str,
    }
    let module = Module::compile(format!(
        "{}\npub fn rows() -> Array<Row> {{ let text = \"é 中文\"; Array<Row>(Row {{text: text}}, Row {{text: text}}) }}",
        Row::declaration()
    ))
    .unwrap();
    let rows = module.function::<(), Vec<Row<'_>>>("rows").unwrap();
    machine!(module, vm);
    let text = rows
        .map_array(&mut vm, (), 10_000, |row| Ok::<_, tyle::Failure>(row.text))
        .unwrap();
    assert_eq!(text, ["é 中文", "é 中文"]);
    assert!(std::ptr::eq(text[0], text[1]));
    let err = rows
        .map_array_with_budget(&mut vm, (), 10_000, 1, |row| {
            Ok::<_, tyle::Failure>(row.text)
        })
        .unwrap_err();
    assert_eq!(err.trap, Trap::HeapLimit);
}

#[test]
fn native_profile_is_opt_in_and_reports_heap_growth_and_calls() {
    let module = Module::compile(
        r#"pub fn names() -> Array<str> {
        (0..128).map(|i| "name${i}").collect()
    }
    pub fn fail() -> i64 { 1 / 0 }"#,
    )
    .unwrap();
    let names = module.function::<(), Vec<String>>("names").unwrap();
    machine!(module, vm);
    assert!(vm.profile().is_none());
    vm.set_profiling(true);
    assert_eq!(vm.profile().unwrap(), tyle::Profile::default());
    assert_eq!(names.call(&mut vm, (), 100_000).unwrap().len(), 128);
    assert!(vm.call("fail", &[], 1000).is_err());
    vm.runtime.collect(&[]);
    let profile = vm.profile().unwrap();
    assert_eq!(profile.calls, 2);
    assert_eq!(profile.failed_calls, 1);
    assert!(profile.heap_growths > 0 && profile.heap_growth_bytes > 0);
    assert!(profile.heap_growth_time > std::time::Duration::ZERO);
    assert_eq!(profile.collections, 1);
    vm.set_profiling(false);
    assert!(vm.profile().is_none());
}

#[test]
fn mapped_array_checks_element_schema_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tyle::{CheckedInput, Input, Read, Registry, Type};

    static CHECKS: AtomicUsize = AtomicUsize::new(0);
    struct Counted(i64);
    impl Tyle for Counted {
        fn name() -> String {
            "i64".into()
        }
        fn ty(_: &Registry) -> Result<Type, Trap> {
            CHECKS.fetch_add(1, Ordering::Relaxed);
            Ok(Type::I64)
        }
        fn write(self, module: &Module, heap: &mut tyle::Heap) -> Result<Value, Trap> {
            self.0.write(module, heap)
        }
    }
    impl<'a> Read<'a> for Counted {
        fn read(input: Input<'a>) -> Result<Self, Trap> {
            Self::read_checked(input.check()?)
        }
        fn read_checked(input: CheckedInput<'a, Self>) -> Result<Self, Trap> {
            Ok(Self(i64::read(input.into_input())?))
        }
    }

    #[derive(Tyle)]
    struct Nested {
        count: Counted,
    }

    #[derive(Tyle)]
    struct Row {
        item: Nested,
    }

    let module = Module::compile(
        r#"
        struct Nested { count:i64 }
        struct Row { item:Nested }
        fn row(n:i64)->Row { Row{item:Nested{count:n}} }
        pub fn rows()->Array<Row> { (0..100).map(row).collect() }
        pub fn numbers()->Array<i64> { (0..100).collect() }
    "#,
    )
    .unwrap();
    let numbers = module.function::<(), Vec<Counted>>("numbers").unwrap();
    machine!(module, vm);
    CHECKS.store(0, Ordering::Relaxed);
    let values = numbers
        .map_array(&mut vm, (), 20_000, |number| {
            Ok::<_, tyle::Failure>(number.0)
        })
        .unwrap();
    assert_eq!(values, (0..100).collect::<Vec<_>>());
    assert_eq!(CHECKS.load(Ordering::Relaxed), 1);

    let rows = module.function::<(), Vec<Row>>("rows").unwrap();
    CHECKS.store(0, Ordering::Relaxed);
    let values = rows
        .map_array(&mut vm, (), 20_000, |row| {
            Ok::<_, tyle::Failure>(row.item.count.0)
        })
        .unwrap();
    assert_eq!(values, (0..100).collect::<Vec<_>>());
    // Counted's custom reader checks each value. The nested derived schema
    // needs just one additional check for the whole array.
    assert_eq!(CHECKS.load(Ordering::Relaxed), 1 + values.len());
}

#[test]
fn contextual_import_observes_stable_call_paths() {
    use tyle::vm::{CallSite, Type};
    let module = Module::compile(
        r#"
        import fn observe() -> i64;
        fn helper() -> i64 { return observe(); }
        pub fn first() -> i64 { return helper(); }
        pub fn second() -> i64 { return helper(); }
        pub fn scalar_forward() -> i64 { return observe(); }
    "#,
    )
    .unwrap();
    let paths = Arc::new(Mutex::new(Vec::<Vec<CallSite>>::new()));
    let observed = paths.clone();
    machine!(module, vm);
    vm.runtime
        .grant_with_site("observe", &[], Type::I64, 1, move |_, _, site| {
            observed.lock().unwrap().push(site.sites().collect());
            Ok(Value::I64(42))
        });
    let first = module.function::<(), i64>("first").unwrap();
    let second = module.function::<(), i64>("second").unwrap();
    let scalar_forward = module.function::<(), i64>("scalar_forward").unwrap();
    assert_eq!(first.call(&mut vm, (), 100), Ok(42));
    assert_eq!(second.call(&mut vm, (), 100), Ok(42));
    assert_eq!(first.call(&mut vm, (), 100), Ok(42));
    assert_eq!(scalar_forward.call(&mut vm, (), 100), Ok(42));
    let paths = paths.lock().unwrap();
    assert_eq!(paths[0], paths[2]);
    assert_ne!(paths[0], paths[1]);
    assert_eq!(paths[0].last(), paths[1].last());
    assert!(paths[0].len() > paths[3].len());
}
