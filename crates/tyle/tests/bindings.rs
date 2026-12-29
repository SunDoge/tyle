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
        pub fn array(a:Vec<Event>)->Vec<Event>{return a;}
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
        Event::Update(p),
        Event::Move { x: 1.25, y: 42. },
        Event::Clear,
    ];
    for e in events.clone() {
        assert_eq!(send.call(&mut vm, (e.clone(),), 1000), Ok(process(e)));
    }
    let array = m.function::<(Vec<Event>,), Vec<Event>>("array").unwrap();
    assert_eq!(array.call(&mut vm, (events.clone(),), 1000), Ok(events));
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
    fn draw(&self, #[tyle(default = 2)] scale: i64) -> i64;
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
    let declaration = WidgetBinding::declaration();
    let (_, api) = declaration.split_once("interface Widget").unwrap();
    let (requirements, implementation) = api.split_once('}').unwrap();
    assert!(requirements.contains("fn draw(scale:i64"));
    assert!(requirements.contains("fn visible()"));
    assert!(!requirements.contains("self"));
    assert!(implementation.contains("fn draw(self,scale:i64"));
    let m = Module::compile(
        declaration
            + r#"
        fn render(w:Widget)->i64{if w.visible(){return w.draw();}return 0;}
        pub fn paint(p:RustWidget)->i64{return render(WidgetAdapter{handle:p});}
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
        pub fn wait()->void{let _=build::action("begin",""); spawn child();spawn child();}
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
        "pub fn repeat(s:str)->Vec<str>{return Vec::<str>(s,s,s,s,s,s,s,s,s,s,s,s,s,s,s,s,s);}",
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
        "{}\npub fn rows() -> Vec<Row> {{ let text = \"é 中文\"; Vec::<Row>(Row {{text: text}}, Row {{text: text}}) }}",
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
        r#"pub fn names() -> Vec<str> {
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
    let automatic = vm.runtime.heap.collections();
    assert!(vm.runtime.heap.incremental_steps() > 0);
    vm.runtime.collect(&[]);
    let profile = vm.profile().unwrap();
    assert_eq!(profile.calls, 2);
    assert_eq!(profile.failed_calls, 1);
    assert!(profile.heap_growths > 0 && profile.heap_growth_bytes > 0);
    assert!(profile.heap_growth_time > std::time::Duration::ZERO);
    assert_eq!(profile.collections, automatic as u64 + 1);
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
        pub fn rows()->Vec<Row> { (0..100).map(row).collect() }
        pub fn numbers()->Vec<i64> { (0..100).collect() }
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

#[test]
fn pointer_integer_bindings() {
    let m =
        Module::compile("pub fn size(n:usize)->usize{n} pub fn delta(n:isize)->isize{n}").unwrap();
    machine!(m, vm);
    assert_eq!(
        m.function::<(usize,), usize>("size")
            .unwrap()
            .call(&mut vm, (usize::MAX,), 100),
        Ok(usize::MAX)
    );
    assert_eq!(
        m.function::<(isize,), isize>("delta")
            .unwrap()
            .call(&mut vm, (isize::MIN,), 100),
        Ok(isize::MIN)
    );
}

#[test]
fn fixed_arrays_keep_length_in_the_host_signature() {
    let m = Module::compile("pub fn pair(x:Array<str,2>)->Array<str,2>{[x[1],x[0]]}").unwrap();
    machine!(m, vm);
    assert!(m.function::<([String; 3],), [String; 2]>("pair").is_err());
    assert!(m.function::<(Vec<String>,), [String; 2]>("pair").is_err());
    let f = m.function::<([String; 2],), [String; 2]>("pair").unwrap();
    assert_eq!(
        f.call(&mut vm, (["one".into(), "two".into()],), 1000)
            .unwrap(),
        ["two", "one"]
    );
}

#[test]
fn captured_async_import_round_trips_owned_values() {
    let m = Module::compile(
        r#"
        #[suspend] import fn lookup(key:str, n:i64)->Result<str,str>;
        pub fn read(n:i64)->Result<str,str> { lookup("k",n) }
    "#,
    )
    .unwrap();
    machine!(m, vm);
    let prefix = String::from("item");
    let mut calls = 0;
    m.register_async(&mut vm.runtime, "lookup", 10, move |key: String, n: i64| {
        calls += 1;
        let value = format!("{prefix}-{key}-{calls}");
        async move {
            if n == 0 {
                Err("missing".to_owned())
            } else {
                Ok(value)
            }
        }
    })
    .unwrap();
    vm.runtime.link(&m).unwrap();
    let read = m
        .function::<(i64,), Result<String, String>>("read")
        .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        read.call(&mut vm, (1,), 100).unwrap_err().trap,
        Trap::WouldBlock
    );
    for (n, expected) in [(1, Ok("item-k-1".into())), (0, Err("missing".into()))] {
        let mut f = pin!(read.call_async(&mut vm, (n,), 100));
        assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready(Ok(expected)));
    }
}

#[test]
fn async_import_checks_and_cancellation() {
    let src = "#[suspend] import fn wait()->i64; pub fn run()->i64 { wait() }";
    let m = Module::compile(src).unwrap();
    machine!(m, vm);
    m.register_async(&mut vm.runtime, "wait", 1, |_: bool| async { 3i64 })
        .unwrap();
    assert_eq!(vm.runtime.link(&m), Err(Trap::SignatureMismatch));
    let other = Module::compile(src).unwrap();
    assert_eq!(
        other.register_async(&mut vm.runtime, "wait", 1, || async { 1i64 }),
        Err(Trap::InvalidHandle)
    );
    let owner = Arc::new(());
    let token = owner.clone();
    m.register_async(&mut vm.runtime, "wait", 200, move || {
        let guard = token.clone();
        async move {
            std::future::pending::<()>().await;
            drop(guard);
            3i64
        }
    })
    .unwrap();
    let run = m.function::<(), i64>("run").unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut f = pin!(run.call_async(&mut vm, (), 100));
        assert!(matches!(f.as_mut().poll(&mut cx), Poll::Ready(Err(e)) if e.trap==Trap::OutOfFuel));
    }
    assert_eq!(Arc::strong_count(&owner), 2);
    {
        let mut f = pin!(run.call_async(&mut vm, (), 1000));
        assert!(f.as_mut().poll(&mut cx).is_pending());
        assert_eq!(Arc::strong_count(&owner), 3);
    }
    assert_eq!(Arc::strong_count(&owner), 2);
    m.register_async(&mut vm.runtime, "wait", 1, || async { 42i64 })
        .unwrap();
    let mut f = pin!(run.call_async(&mut vm, (), 100));
    assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready(Ok(42)));
}

#[test]
fn host_collects_nested_schemas_and_borrowed_exports() {
    let script = tyle::Host::new()
        .export(process::binding(2))
        .export(lengths::binding(2))
        .ty::<Vec<Option<Person>>>()
        .compile(
            r#"
            pub fn send(e:Event)->Result<Option<Event>,str>{process(e)}
            pub fn size(s:str,b:bytes)->i64{lengths(s,b)}
        "#,
        )
        .unwrap();
    let event = Event::Update(Person {
        name: "Sam".into(),
        scores: vec![7],
        age: None,
    });
    let result: Result<Option<Event>, String> =
        script.call("send", (event.clone(),), 1000).unwrap();
    assert_eq!(result, Ok(Some(event)));
    assert_eq!(
        script.call::<i64>("size", ("ab", &[3u8, 4][..]), 1000),
        Ok(4)
    );
}

#[test]
fn host_checks_grants_names_and_diagnostics_before_running() {
    use tyle::{BindError, Host};
    assert!(matches!(
        Host::new().compile("import fn secret()->i64;pub fn read()->i64{secret()}"),
        Err(BindError::Link {
            source: tyle::Failure {
                trap: Trap::PermissionDenied,
                ..
            }
        })
    ));
    assert!(matches!(
        Host::new().bind("x();", 0, || ()).compile(""),
        Err(BindError::InvalidName { .. })
    ));
    assert!(
        Host::new()
            .bind("dup", 0, || ())
            .bind("dup", 1, || ())
            .compile("")
            .is_err()
    );
    assert!(Host::new().stack_depth(0).compile("").is_err());
    assert!(
        Host::new()
            .stack_depth(usize::MAX)
            .compile("pub fn f(x:i64)->i64{x+1}")
            .is_err()
    );
    mod different {
        #[derive(tyle::Tyle)]
        pub struct Person {
            pub number: i64,
        }
    }
    assert!(matches!(
        Host::new()
            .ty::<Person>()
            .ty::<different::Person>()
            .compile(""),
        Err(BindError::TypeConflict { .. })
    ));
    assert!(Host::new().ty::<Tree>().compile("").is_err());
    let source = "pub fn broken()->bool{42}";
    let Err(BindError::Compile { source: d }) = Host::new().ty::<Person>().compile(source) else {
        panic!("expected diagnostic")
    };
    assert_eq!(d.span, Module::compile(source).err().unwrap().span);
}

#[test]
fn host_calls_are_isolated_and_metered() {
    let mut n = 40i64;
    let script = tyle::Host::new()
        .bind("bump", 100, move |delta: i64| {
            n += delta;
            n
        })
        .compile("fn hidden()->i64{0} pub fn run()->i64{bump(1)+bump(1)}")
        .unwrap();
    assert_eq!(
        script.call::<i64>("hidden", (), 500).unwrap_err().trap,
        Trap::PermissionDenied
    );
    assert_eq!(
        script.call::<bool>("run", (), 500).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    assert_eq!(
        script.call::<i64>("run", (), 150).unwrap_err().trap,
        Trap::OutOfFuel
    );
    assert_eq!(script.call::<i64>("run", (), 500), Ok(83));
    let mut workspace = script.workspace().unwrap();
    for _ in 0..2 {
        let mut session = workspace.session().unwrap();
        assert_eq!(session.call::<i64>("run", (), 500), Ok(83));
        assert_eq!(session.call::<i64>("run", (), 500), Ok(87));
    }
}

#[test]
fn host_async_and_macro_imports_share_the_driver() {
    let prefix = String::from("test");
    let script = tyle::Host::new()
        .export(fetch::binding(1))
        .bind_async("item", 1, move |id: i64| {
            let value = format!("{prefix}-{id}");
            async move { value }
        })
        .compile("pub fn run()->str{fetch(item(2))}")
        .unwrap();
    assert_eq!(
        script.call::<String>("run", (), 100).unwrap_err().trap,
        Trap::WouldBlock
    );
    let mut cx = Context::from_waker(Waker::noop());
    let mut future = pin!(script.call_async::<String>("run", (), 100));
    assert!(future.as_mut().poll(&mut cx).is_pending());
    assert_eq!(
        future.as_mut().poll(&mut cx),
        Poll::Ready(Ok("test-2!".into()))
    );
}

#[test]
fn large_script_looks_up_typed_entries_without_exposing_private_functions() {
    let mut src = String::from("fn hidden()->i64{42}\n");
    for i in 0..96 {
        src.push_str(&format!("pub fn entry{i}()->i64{{{i}}}\n"));
    }
    let script = tyle::Host::new().compile(&src).unwrap();
    let mut stack = script.workspace().unwrap();
    let mut session = stack.session().unwrap();
    for i in 0..96 {
        assert_eq!(session.call::<i64>(&format!("entry{i}"), (), 10), Ok(i));
    }
    for (name, reason) in [
        ("hidden", Trap::PermissionDenied),
        ("absent", Trap::UnknownFunction),
        ("entry5", Trap::SignatureMismatch),
    ] {
        assert_eq!(session.call::<bool>(name, (), 10).unwrap_err().trap, reason);
    }
}

#[test]
fn cancelled_and_trapped_sessions_can_continue() {
    let script = tyle::Host::new()
        .export(fetch::binding(1))
        .compile(
            r#"
        pub fn read()->str{fetch("ok")}
        pub fn crash(n:i64)->i64{1/n}
    "#,
        )
        .unwrap();
    let mut stack = script.workspace().unwrap();
    let mut session = stack.session().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut f = pin!(session.call_async::<String>("read", (), 100));
        assert!(f.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(
        session.call::<i64>("crash", (0i64,), 100).unwrap_err().trap,
        Trap::DivisionByZero
    );
    let mut f = pin!(session.call_async::<String>("read", (), 100));
    assert!(f.as_mut().poll(&mut cx).is_pending());
    assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready(Ok("ok!".to_owned())));
}

#[tyle::export]
trait Directory {
    fn find(&self, key: &str) -> Option<Person>;
}
impl Directory for Person {
    fn find(&self, key: &str) -> Option<Person> {
        (self.name == key).then(|| self.clone())
    }
}

#[test]
fn exported_traits_pass_as_typed_adapter_arguments() {
    let script = tyle::Host::new()
        .export(DirectoryBinding::binding(10))
        .compile(
            r#"
        fn query(d:Directory,name:str)->Option<Person>{d.find(name)}
        pub fn lookup(d:DirectoryAdapter,name:str)->Option<Person>{query(d,name)}
    "#,
        )
        .unwrap();
    let person = Person {
        name: "Alice".into(),
        age: Some(32),
        scores: vec![42],
    };
    let directory = DirectoryBinding::new(person.clone());
    assert_eq!(
        script.call::<Option<Person>>("lookup", (directory.clone(), "Alice"), 1000),
        Ok(Some(person))
    );
    assert_eq!(
        script.call::<Option<Person>>("lookup", (directory, "Bob"), 1000),
        Ok(None)
    );
    assert_eq!(
        script
            .call::<Option<Person>>("lookup", (WidgetBinding::new(21i64), "Bob"), 1000)
            .unwrap_err()
            .trap,
        Trap::SignatureMismatch
    );
}

#[derive(Tyle)]
#[tyle(eq)]
struct Appearance {
    #[tyle(default = 16)]
    size: i64,
    #[tyle(default = true)]
    wrap: bool,
    #[tyle(default = "${label}")]
    label: String,
}
#[tyle::export]
fn adjust(
    style: Appearance,
    #[tyle(default = -1)] delta: i64,
    #[tyle(default = false)] flip: bool,
) -> Appearance {
    Appearance {
        size: style.size + delta,
        wrap: style.wrap ^ flip,
        ..style
    }
}

#[derive(Tyle)]
enum BuildRule {
    App {
        #[tyle(default = [])]
        deps: Vec<String>,
        #[tyle(default = None)]
        output: Option<String>,
    },
}
#[test]
fn rust_declares_defaults_and_eq() {
    assert!(Appearance::public_declaration().starts_with("#[derive(Eq)] pub struct"));
    let script = tyle::Host::new()
        .ty::<BuildRule>()
        .export(adjust::binding(1))
        .compile(
            r#"
        pub fn check()->bool {
            let a=Appearance{};
            let b=adjust(a,flip:true);
            let rule=BuildRule::App{};
            a!=b && b==Appearance{size:15,wrap:false} && match rule{
                .App{deps,output}=>deps.len()==0 && output.is_none()
            }
        }
    "#,
        )
        .unwrap();
    assert!(script.call::<bool>("check", (), 1000).unwrap());
}

#[tyle::export]
async fn deadline() -> i64 {
    408
}

#[test]
fn select_with_exported_futures_and_retained_request() {
    let m = Module::compile(
        fetch::declaration()
            + &deadline::declaration()
            + r#"
        pub fn load() -> str {
            let reply = spawn fetch("hello");
            let code = select {
                _ = reply => 200,
                timeout = deadline() => timeout,
            };
            if code == 408 {
                return select { text = reply => text };
            }
            return "unexpected";
        }
    "#,
    )
    .unwrap();
    machine!(m, vm);
    fetch::grant(&m, &mut vm.runtime, 5).unwrap();
    deadline::grant(&m, &mut vm.runtime, 1).unwrap();
    let load = m.function::<(), String>("load").unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut future = pin!(load.call_async(&mut vm, (), 1000));
    assert_eq!(
        future.as_mut().poll(&mut cx),
        Poll::Ready(Ok("hello!".into()))
    );
}

#[test]
fn workspace_load_and_limits() {
    use tyle::{BindError, Host, vm::Limits};
    let mut script = Host::new()
        .bind("step", 5, |x: i64| x + 1)
        .fuel(1)
        .load("pub fn run(n:i64)->i64{step(n)}")
        .unwrap();
    assert!(script.stack_bytes() > 0);
    assert_eq!(
        script.call::<i64>("run", (41_i64,)).unwrap_err().trap,
        Trap::OutOfFuel
    );
    let mut session = script.session().unwrap();
    session.set_profiling(true);
    assert_eq!(session.call::<i64>("run", (41_i64,), 100).unwrap(), 42);
    assert_eq!(session.profile().unwrap().calls, 1);
    assert!(matches!(
        Host::new().task_limit(33).load(""),
        Err(BindError::Setup {
            source: Trap::TaskLimit
        })
    ));
    let mut tasks = Host::new()
        .task_limit(1)
        .load("fn child(){} pub fn run(){spawn child();}")
        .unwrap();
    assert_eq!(
        tasks.call::<()>("run", ()).unwrap_err().trap,
        Trap::TaskLimit
    );
    let mut small = Host::new()
        .heap_limits(Limits {
            objects: 0,
            ..Limits::default()
        })
        .load(r#"pub fn run()->str{"hello"}"#)
        .unwrap();
    assert_eq!(
        small.call::<String>("run", ()).unwrap_err().trap,
        Trap::HeapLimit
    );
    let mut file = Host::new()
        .load_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/sum.tyl"
        ))
        .unwrap();
    assert!(file.call::<i64>("main", ()).is_err());
    assert!(matches!(
        Host::new().load_file("missing-file.tyl"),
        Err(BindError::File { .. })
    ));
}

#[test]
fn async_workspace_defaults() {
    let mut ws = tyle::Host::new()
        .bind_async("fetch", 3, || async { String::from("ready") })
        .load("pub fn run()->str{fetch()}")
        .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        pin!(ws.call_async::<String>("run", ())).poll(&mut cx),
        Poll::Ready(Ok("ready".into()))
    );
}

#[test]
fn grouped_exports_register_types_and_keep_individual_costs() {
    let host = |cost| {
        tyle::Host::new()
            .exports(tyle::exports![process => 5, self::lengths => cost, fetch => 7,])
            .fuel(100)
            .load(r#"pub fn measure()->i64{ lengths("hi", b"abc") }"#)
            .unwrap()
    };
    assert_eq!(host(1).call::<i64>("measure", ()).unwrap(), 5);
    assert_eq!(
        host(500).call::<i64>("measure", ()).unwrap_err().trap,
        Trap::OutOfFuel
    );
}

#[derive(Tyle)]
#[tyle(opaque)]
struct Window(i64);

#[tyle::export]
fn width(w: Arc<Window>) -> i64 {
    w.0
}

#[test]
fn opaque_derive_exports_no_fields_and_preserves_identity() {
    assert_eq!(Arc::<Window>::declaration(), "opaque Window;");
    let script = tyle::Host::new()
        .export(width::binding(1))
        .compile(
            r#"
        pub fn check(a: Window, b: Window) -> bool { a == b }
        pub fn size(w: Window) -> i64 { width(w) }
        pub fn pass(w: Window) -> Window { w }
    "#,
        )
        .unwrap();
    let mut ws = script.workspace().unwrap();
    let w = Arc::new(Window(42));
    assert!(ws.call::<bool>("check", (w.clone(), w.clone())).unwrap());
    assert_eq!(ws.call::<i64>("size", (w.clone(),)).unwrap(), 42);
    assert!(Arc::ptr_eq(
        &ws.call::<Arc<Window>>("pass", (w.clone(),)).unwrap(),
        &w
    ));
}

#[test]
fn opaque_arc_released_after_collection() {
    let shared_module =
        Module::compile("opaque Window; pub fn shared(p:Window)->Window{p}").unwrap();
    machine!(shared_module, shared_vm);
    let shared = shared_module
        .function::<(Arc<Window>,), Arc<Window>>("shared")
        .unwrap();
    let obj = Arc::new(Window(8));
    assert!(Arc::ptr_eq(
        &shared.call(&mut shared_vm, (obj.clone(),), 100).unwrap(),
        &obj
    ));
    shared_vm.runtime.collect(&[]);
    assert_eq!(Arc::strong_count(&obj), 1);
}

#[tyle::export]
impl Window {
    /// Multiply the logical width.
    #[tyle(cost = 10000)]
    pub fn scaled(&self, #[tyle(default = 2)] scale: i64) -> i64 {
        self.secret() * scale
    }
    fn secret(&self) -> i64 {
        self.0
    }
    pub fn title(&self) -> &str {
        "Settings"
    }
    pub fn child(&self, offset: i64) -> Arc<Self> {
        Arc::new(Self(self.0 + offset))
    }
    pub fn show(&self) {}
}

#[test]
fn exported_methods_support_script_extensions_and_explicit_grants() {
    let host = || {
        tyle::Host::new()
            .export(Window::binding_with(3, |_, _| Some(3)))
            .export(width::binding(1))
    };
    let mut app = host()
        .load(
            r#"
        impl Window {
            fn extra(self)->i64 { self.scaled() + self.child(1).scaled(scale:3) }
        }
        pub fn run(w:Window)->i64 {
            w.show();
            if w.title() == "Settings" { return w.extra() + width(w); }
            0
        }
    "#,
        )
        .unwrap();
    let w = Arc::new(Window(7));
    assert_eq!(app.call::<i64>("run", (w,)).unwrap(), 45);
    assert!(
        host()
            .compile("fn leak(w:Window)->i64{w.secret()}")
            .is_err()
    );
    assert!(
        tyle::Host::new()
            .ty::<Arc<Window>>()
            .compile("fn f(w:Window){w.show();}")
            .is_err()
    );
}

#[test]
fn method_bindings_are_discoverable_and_metered() {
    let methods = Window::tyle_methods();
    assert!(
        methods.contains("import fn scaled(self,scale:i64 = 2)")
            || methods.contains("import fn scaled(self,scale:i64=2)")
    );
    assert!(!methods.contains("secret"));
    let script = tyle::Host::new()
        .export(Window::binding(1))
        .compile("pub fn size(w: Window) -> i64 { w.scaled() }")
        .unwrap();
    let window = Arc::new(Window(5));
    assert_eq!(
        script
            .call::<i64>("size", (window.clone(),), 100)
            .unwrap_err()
            .trap,
        Trap::OutOfFuel
    );
    assert_eq!(script.call::<i64>("size", (window,), 11_000).unwrap(), 10);
}

#[test]
fn filtered_sdk_matches_authority_and_costs() {
    let host = || {
        tyle::Host::new().export(Window::binding_with(10, |name, cost| match name {
            "scaled" => {
                assert_eq!(cost, 10000);
                Some(2)
            }
            "title" => Some(cost),
            _ => None,
        }))
    };
    let sdk = host().sdk().unwrap();
    assert!(sdk.contains("opaque Window;"));
    assert!(sdk.contains("import fn scaled"));
    assert!(!sdk.contains("child"));
    Module::compile(&sdk).unwrap();
    assert!(host().compile("fn denied(w:Window){w.show();}").is_err());
    let script = host()
        .compile("pub fn run(w:Window)->i64{w.scaled()}")
        .unwrap();
    assert_eq!(
        script.call::<i64>("run", (Arc::new(Window(3)),), 100),
        Ok(6)
    );
    let denied = host().compile("impl Window{import fn show(self);} fn call(w:Window){w.show();}");
    assert!(
        matches!(denied,Err(tyle::BindError::Link{source}) if source.trap==Trap::PermissionDenied)
    );
}

#[test]
fn reflected_methods_follow_the_filtered_sdk() {
    let mut app = tyle::Host::new()
        .export(Window::binding_with(1, |n, c| (n == "scaled").then_some(c)))
        .load("impl Window{fn draw(self){}}pub fn inspect()->str{type_info(Window).methods}")
        .unwrap();
    let json = app.call::<String>("inspect", ()).unwrap();
    assert!(json.contains("\"name\":\"draw\""), "{json}");
    assert!(
        json.contains("import fn scaled(self, scale: i64 = 2) -> i64"),
        "{json}"
    );
    assert!(!json.contains("child"));
    assert!(json.contains("\"imported\":true,\"no_suspend\":true"));
}

#[test]
fn embedded_cases_have_callable_ids_and_skip_ignored_functions() {
    let (module, names) =
        Module::compile_with_tests(include_str!("../../../examples/cases.tyl")).unwrap();
    assert_eq!(
        names,
        [
            "math::addition::positive",
            "math::addition::negative",
            "math::addition[2]"
        ]
    );
    machine!(module, vm);
    for name in names {
        assert_eq!(vm.call(&name, &[], 1000), Ok(Value::Bool(true)));
    }
}

/// Convert a count.
///
/// Preserves the original value.
#[tyle::export]
fn documented_count(n: i64) -> i64 {
    n
}

#[test]
fn exported_rust_documentation_reaches_sdk() {
    let host = tyle::Host::new()
        .export(documented_count::binding(1))
        .export(Window::binding(1));
    let sdk = host.sdk().unwrap();
    let api = tyle_compiler::docs::extract(&sdk).unwrap();
    let find = |name: &str| {
        api.items
            .iter()
            .find(|item| item.name == name)
            .unwrap()
            .docs
            .as_str()
    };
    assert_eq!(
        find("documented_count"),
        "Convert a count.\n\nPreserves the original value."
    );
    assert_eq!(find("Window::scaled"), "Multiply the logical width.");
    Module::compile(&sdk).unwrap();
}

/// SDK options.
#[derive(Tyle)]
struct DocumentedOptions {
    /// Server port.
    port: i64,
}

#[test]
fn derived_docs_cover_fields() {
    let src = DocumentedOptions::declaration();
    let docs = tyle_compiler::docs::extract(&src).unwrap();
    assert_eq!(docs.items[0].docs, "SDK options.");
    assert_eq!(docs.items[1].docs, "Server port.");
    Module::compile(&src).unwrap();
}
