use std::sync::{Arc, Mutex};
use tyle::{BindError, Host, Trap, vm::OutputStream};

#[test]
fn output_permissions_are_independent_and_checked_before_execution() {
    let source = r#"pub fn run(){print("out");eprintln("err");}"#;
    for host in [
        Host::new(),
        Host::new().stdout(std::io::sink()),
        Host::new().stderr(std::io::sink()),
    ] {
        assert!(
            matches!(host.load(source),Err(BindError::Link {source}) if source.trap==Trap::PermissionDenied)
        );
    }
    let out = Arc::new(Mutex::new(Vec::new()));
    let err = Arc::new(Mutex::new(Vec::new()));
    let mut script = Host::new()
        .output(OutputStream::Stdout, out.clone())
        .output(OutputStream::Stderr, err.clone())
        .load(r#"pub fn run(s:str){print(s);println("!");eprint("e");eprintln("");}"#)
        .unwrap();
    for _ in 0..2 {
        script.call::<()>("run", ("好\0x".to_owned(),)).unwrap();
    }
    assert_eq!(*out.lock().unwrap(), "好\0x!\n好\0x!\n".as_bytes());
    assert_eq!(*err.lock().unwrap(), b"e\ne\n");
}

#[test]
fn output_is_fallible_and_metered_before_writing() {
    let source = "pub fn send(s:str){println(s);}";
    let mut script = Host::new()
        .stdout(std::io::Cursor::new([0_u8; 0]))
        .load(source)
        .unwrap();
    assert_eq!(
        script
            .call::<()>("send", ("abc".to_owned(),))
            .unwrap_err()
            .trap,
        Trap::HostError
    );
    let out = Arc::new(Mutex::new(Vec::new()));
    let mut script = Host::new()
        .output(OutputStream::Stdout, out.clone())
        .fuel(100)
        .load(source)
        .unwrap();
    assert_eq!(
        script
            .call::<()>("send", ("x".repeat(1024),))
            .unwrap_err()
            .trap,
        Trap::OutOfFuel
    );
    script.call::<()>("send", ("ok".to_owned(),)).unwrap();
    assert_eq!(*out.lock().unwrap(), b"ok\n");
}

#[test]
fn output_is_typed_impure_and_shadowable() {
    for source in [
        r#"#[pure] pub fn f(){println("no");}"#,
        "pub fn f(){println(42);}",
        "pub fn f(){println();}",
        r#"pub fn f(){print("a","b");}"#,
    ] {
        assert!(matches!(
            Host::new().stdout(std::io::sink()).load(source),
            Err(BindError::Compile { .. })
        ));
    }
    let mut script = Host::new()
        .load("fn print(x:i64)->i64{x} pub fn f()->i64 {print(42)}")
        .unwrap();
    assert_eq!(script.call::<i64>("f", ()).unwrap(), 42);
}

#[test]
fn output_flush_boundaries_are_host_controlled() {
    use tyle::vm::OutputFlush;
    #[derive(Default)]
    struct Sink(usize);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0 += 1;
            Ok(())
        }
    }
    for (policy, expected) in [
        (OutputFlush::Always, 3),
        (OutputFlush::OnNewline, 2),
        (OutputFlush::Manual, 0),
    ] {
        let sink = Arc::new(Mutex::new(Sink::default()));
        let mut script = Host::new()
            .output_with_flush(OutputStream::Stdout, sink.clone(), policy)
            .load(r#"pub fn run(){print("a");print("b\n");println("c");}"#)
            .unwrap();
        script.call::<()>("run", ()).unwrap();
        assert_eq!(sink.lock().unwrap().0, expected);
    }
}

#[test]
fn dbg_is_an_expression_with_stderr_permission() {
    let src = r#"fn bump(p:&mut i64)->i64{p.set(p.get()+1);p.get()}
pub fn run()->i64{
    let p=Ref(40);
    let x=dbg(bump(p));
    dbg("hello");
    dbg();
    x+p.get()
}"#;
    assert!(
        matches!(Host::new().stdout(std::io::sink()).load(src),Err(BindError::Link{source}) if source.trap==Trap::PermissionDenied)
    );
    let err = Arc::new(Mutex::new(Vec::new()));
    let mut app = Host::new()
        .output(OutputStream::Stderr, err.clone())
        .load(src)
        .unwrap();
    assert_eq!(app.call::<i64>("run", ()).unwrap(), 82);
    assert_eq!(
        *err.lock().unwrap(),
        b"[<script>:4:11] bump(p) = 41\n[<script>:5:5] \"hello\" = \"hello\"\n[<script>:6:5]\n"
    );
}

#[test]
fn dbg_formats_nested_values_and_preserves_types() {
    let err = Arc::new(Mutex::new(Vec::new()));
    let mut app = Host::new()
        .output(OutputStream::Stderr, err.clone())
        .load(
            r#"
struct Row{scores:Map<str,Vec<i64>>}
pub fn run()->i64{
    let row:Row=dbg(.{scores:.{"a":[1,2]}});
    dbg(1, "x");
    dbg(row.scores["a"][1]+40)
}"#,
        )
        .unwrap();
    assert_eq!(app.call::<i64>("run", ()).unwrap(), 42);
    let output = String::from_utf8(err.lock().unwrap().clone()).unwrap();
    assert!(
        output.contains(r#"Row { scores: {"a": [1, 2]} }"#),
        "{output}"
    );
    assert!(output.contains(r#"(1, "x")"#), "{output}");
    assert!(output.contains(r#"row.scores["a"][1]+40 = 42"#), "{output}");
}

#[test]
fn dbg_preserves_traps_and_is_not_pure() {
    let err = Arc::new(Mutex::new(Vec::new()));
    let mut app = Host::new()
        .output(OutputStream::Stderr, err.clone())
        .load("pub fn run()->i64{dbg(1/0)}")
        .unwrap();
    assert_eq!(
        app.call::<i64>("run", ()).unwrap_err().trap,
        Trap::DivisionByZero
    );
    assert!(err.lock().unwrap().is_empty());
    assert!(
        Host::new()
            .stderr(std::io::sink())
            .load("#[pure] fn f()->i64{dbg(42)}")
            .is_err()
    );
}

#[test]
fn dbg_never_dereferences_host_handles() {
    #[derive(tyle::Tyle)]
    #[tyle(opaque)]
    struct Vault {
        secret: String,
    }
    let vault = Arc::new(Vault {
        secret: "not-for-logs".into(),
    });
    let err = Arc::new(Mutex::new(Vec::new()));
    let mut app = Host::new()
        .ty::<Arc<Vault>>()
        .output(OutputStream::Stderr, err.clone())
        .load("pub fn run(v:Vault)->Vault{dbg(v)}")
        .unwrap();
    let returned = app.call::<Arc<Vault>>("run", (vault.clone(),)).unwrap();
    assert!(Arc::ptr_eq(&returned, &vault));
    let line = String::from_utf8(err.lock().unwrap().clone()).unwrap();
    assert!(line.ends_with("v = <Vault>\n"));
    assert!(!line.contains(&vault.secret));
}
