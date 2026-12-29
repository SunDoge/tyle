use tyle::{Host, MessageLimits, Trap};

const SOURCE: &str = r#"
struct Packet { name: str, items: Vec<i64>, weights: Map<str,i64> }
enum Event { Data(Packet), Empty }
#[sendable]
pub fn build(n: i64) -> Event {
    Event::Data(Packet {name: "row", items: Vec::<i64>(n, 2), weights: Map::<str,i64>().put("row", 2)})
}
#[sendable]
pub fn handle(event: Event) -> i64 {
    match event {
        .Data(p) => p.items[0] + p.items[1] + p.weights[p.name],
        .Empty => 0,
    }
}
pub fn wrong(n: i64) -> i64 { n }
"#;

#[test]
fn a_message_outlives_its_source_heap_and_crosses_a_real_thread() {
    let script = Host::new().compile(SOURCE).unwrap();
    let route = script.module().route("build", "handle").unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let worker = script.clone();
    std::thread::spawn(move || {
        let mut space = worker.workspace().unwrap();
        let mut src = space.isolate().unwrap();
        tx.send(src.send(&route, (38i64,)).unwrap()).unwrap();
    })
    .join()
    .unwrap();
    let mut space = script.workspace().unwrap();
    let mut dst = space.isolate().unwrap();
    assert_eq!(dst.receive::<i64>(rx.recv().unwrap()).unwrap(), 42);
}

#[test]
fn reject_before_execution_and_check_registry_identity() {
    let script = Host::new().compile(SOURCE).unwrap();
    assert!(matches!(
        script.module().route("build", "wrong"),
        Err(Trap::SignatureMismatch)
    ));
    let route = script.module().route("build", "handle").unwrap();
    let mut space = script.workspace().unwrap();
    let mut src = space.isolate().unwrap();
    assert_eq!(
        src.send(&route, (true,)).err().unwrap().trap,
        Trap::SignatureMismatch
    );
    src.set_message_limits(MessageLimits {
        nodes: 2,
        bytes: 10,
    });
    assert_eq!(
        src.send(&route, (1i64,)).err().unwrap().trap,
        Trap::HeapLimit
    );
    src.set_message_limits(MessageLimits::default());
    let mut other = Host::new().load(SOURCE).unwrap();
    let msg = src.send(&route, (1i64,)).unwrap();
    assert_eq!(
        other
            .isolate()
            .unwrap()
            .receive::<i64>(msg)
            .unwrap_err()
            .trap,
        Trap::InvalidHandle
    );
}

#[test]
fn non_sendable_types_are_rejected_even_in_inactive_variants() {
    let src = r#"
        enum Event { Empty, Local(Vec<&mut i64>) }
        pub fn build() -> Event {Event::Empty}
        pub fn handle(e:Event) -> i64 {1}
    "#;
    let s = Host::new().compile(src).unwrap();
    assert!(matches!(
        s.module().route("build", "handle"),
        Err(Trap::PermissionDenied)
    ));
    let err = tyle::Module::compile(src.replace("pub fn handle", "#[sendable] pub fn handle"))
        .err()
        .unwrap();
    assert_eq!(err.code, "E266");
}

#[test]
fn receiver_enforces_its_own_budget_and_result_schema_before_calling() {
    let s = Host::new().compile(SOURCE).unwrap();
    let route = s.module().route("build", "handle").unwrap();
    let (mut a, mut b) = (s.workspace().unwrap(), s.workspace().unwrap());
    let mut a = a.isolate().unwrap();
    let mut b = b.isolate().unwrap();
    let mut produce = || a.send(&route, (38i64,)).unwrap();
    assert_eq!(
        b.receive::<bool>(produce()).unwrap_err().trap,
        Trap::SignatureMismatch
    );
    b.set_message_limits(MessageLimits {
        nodes: 100,
        bytes: 5,
    });
    assert_eq!(
        b.receive::<i64>(produce()).unwrap_err().trap,
        Trap::HeapLimit
    );
    b.set_message_limits(MessageLimits {
        nodes: 100,
        bytes: 6,
    });
    for _ in 0..128 {
        assert_eq!(b.receive::<i64>(produce()).unwrap(), 42);
    }
}

#[test]
fn isolate_permissions_are_opt_in() {
    let s = Host::new()
        .bind("inc", 1, |x: i64| x + 1)
        .compile("pub fn make()->i64{41} pub fn handle(n:i64)->i64{inc(n)}")
        .unwrap();
    let mut space = s.workspace().unwrap();
    assert_eq!(space.isolate().err().unwrap().trap, Trap::PermissionDenied);
    let route = s.module().route("make", "handle").unwrap();
    let msg = space.session().unwrap().send(&route, ()).unwrap();
    assert_eq!(space.session().unwrap().receive::<i64>(msg).unwrap(), 42);
}

#[test]
fn data_types_round_trip_and_atom_identity_is_local() {
    let s = Host::new().compile(r#"
        struct Data { a: Array<i64,2>, t:type, key:atom, b:bytes, v:Option<str> }
        pub fn make()->Data {
            Data {a:[9223372036854775807,-1], t:Data, key:"x".intern(), b:"雪".bytes(), v:Option::<str>::Some("雪")}
        }
        pub fn check(d:Data)->bool {
            d.a[0] == 9223372036854775807 && d.a[1] == -1 && d.key == "x".intern() &&
            d.t == Data && d.b == "雪".bytes() && (match d.v { .Some(x) => x == "雪", .None => false, })
        }
    "#).unwrap();
    let route = s.module().route("make", "check").unwrap();
    let msg = s
        .workspace()
        .unwrap()
        .isolate()
        .unwrap()
        .send(&route, ())
        .unwrap();
    assert!(
        s.workspace()
            .unwrap()
            .isolate()
            .unwrap()
            .receive::<bool>(msg)
            .unwrap()
    );
}

#[test]
fn refuse_private_entries_and_local_capabilities() {
    let s = Host::new()
        .compile("fn make()->i64{1} pub fn handle(x:i64)->i64{x}")
        .unwrap();
    assert!(matches!(
        s.module().route("make", "handle"),
        Err(Trap::PermissionDenied)
    ));
    for ty in [
        "Window",
        "Map<str,Window>",
        "&mut bool",
        "fn(i64)->i64",
        "Vec<&mut u8>",
    ] {
        let text = format!("opaque Window; #[sendable] pub fn test(x:{ty})->bool{{true}}");
        let err = tyle::Module::compile(text).err().unwrap();
        assert_eq!(err.code, "E266", "{ty}: {err}");
    }
}

#[test]
fn isolated_handlers_use_fuel_and_recover_from_traps() {
    let s = Host::new()
        .fuel(200)
        .compile("pub fn make(n:i64)->i64{n} pub fn handle(n:i64)->i64{while n<0 {} 42/n}")
        .unwrap();
    let route = s.module().route("make", "handle").unwrap();
    let mut a = s.workspace().unwrap();
    let mut b = s.workspace().unwrap();
    let mut a = a.isolate().unwrap();
    let mut b = b.isolate().unwrap();
    let mut run = |x: i64| b.receive::<i64>(a.send(&route, (x,)).unwrap());
    assert_eq!(run(-1).unwrap_err().trap, Trap::OutOfFuel);
    assert_eq!(run(0).unwrap_err().trap, Trap::DivisionByZero);
    assert_eq!(run(1).unwrap(), 42);
}

#[test]
fn repeated_receives_reclaim_previous_message_under_pressure() {
    let script = Host::new()
        .heap_limits(tyle::vm::Limits {
            objects: 6,
            ..Default::default()
        })
        .compile(
            r#"
        pub fn build()->Vec<str> { Vec::<str>("a","b","c") }
        pub fn handle(xs:Vec<str>)->i64 {xs.len()}
      "#,
        )
        .unwrap();
    let route = script.module().route("build", "handle").unwrap();
    let mut space = script.workspace().unwrap();
    let mut dst = space.isolate().unwrap();
    for _ in 0..10 {
        let mut sender = script.workspace().unwrap();
        let msg = sender.isolate().unwrap().send(&route, ()).unwrap();
        assert_eq!(dst.receive::<i64>(msg).unwrap(), 3);
    }
}

#[test]
fn repeated_sends_reclaim_the_previous_argument() {
    let script = Host::new()
        .heap_limits(tyle::vm::Limits {
            objects: 6,
            ..Default::default()
        })
        .compile("pub fn size(xs:Vec<str>)->i64{xs.len()} pub fn handle(n:i64)->i64{n}")
        .unwrap();
    let route = script.module().route("size", "handle").unwrap();
    let mut source = script.workspace().unwrap();
    let mut src = source.isolate().unwrap();
    for _ in 0..10 {
        src.send(&route, (vec!["a".to_owned(); 3],)).unwrap();
    }
}
