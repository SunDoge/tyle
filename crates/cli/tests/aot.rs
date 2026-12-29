#![cfg(all(feature = "aot", target_os = "linux"))]

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Build(PathBuf);
impl Build {
    fn new(case: &str) -> Self {
        let p = std::env::temp_dir().join(format!("tyle-aot-{}-{case}", std::process::id()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn emit(&self, source: &str, flags: &[&str]) -> Output {
        let path = self.0.join("example.tyl");
        fs::write(&path, source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_tyle"))
            .arg("aot")
            .args(flags)
            .arg(path)
            .output()
            .unwrap()
    }
    fn run(&self, source: &str, flags: &[&str], host: Option<&str>) -> Output {
        let c = self.emit(source, flags);
        assert!(c.status.success(), "{}", String::from_utf8_lossy(&c.stderr));
        fs::write(self.0.join("update.c"), c.stdout).unwrap();
        let input = if let Some(host) = host {
            fs::write(self.0.join("host.c"), host).unwrap();
            "host.c"
        } else {
            "update.c"
        };
        let built = Command::new("cc")
            .current_dir(&self.0)
            .args([
                "-std=c11",
                "-I.",
                "-O1",
                "-ffp-contract=off",
                input,
                "-o",
                "test",
                "-pthread",
                "-lm",
            ])
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        Command::new(self.0.join("test")).output().unwrap()
    }
}
impl Drop for Build {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn emitted_c_matches_vm_examples() {
    let b = Build::new("examples");
    for name in [
        "types",
        "json",
        "standard",
        "try",
        "validation",
        "sum",
        "refs",
        "closures",
        "tasks",
        "isolate",
        "containers",
        "iterators",
        "utf8",
        "clarity",
        "validate",
        "numbers",
        "widths",
        "quickstart",
        "arrays",
        "branches",
        "interface",
        "async",
        "build",
        "constants",
        "gui",
        "inference",
        "iterator",
        "mut_params",
        "references",
        "loops",
        "pure",
        "search",
        "window",
    ] {
        let path = format!("../../examples/{name}.tyl");
        let reference = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .args(["run", &path])
            .output()
            .unwrap();
        let out = b.run(&fs::read_to_string(path).unwrap(), &[], None);
        assert!(
            reference.status.success() && out.status.success(),
            "{name}: {out:?}"
        );
        assert_eq!(reference.stdout, out.stdout, "{name}");
    }
}

#[test]
fn checked_arithmetic_and_budget() {
    let b = Build::new("traps");
    for (src, trap) in [
        ("fn main()->i64{while true {} 0}", "OutOfFuel"),
        ("fn main()->i64{-9223372036854775808 / -1}", "Overflow"),
        ("fn main()->u8{let n:u8=255;n+1}", "Overflow"),
        ("fn main()->type{type_of(1/0)}", "DivisionByZero"),
        ("fn main()->i64{Vec::<i64>()[0]}", "Bounds"),
        (
            "fn worker(){yield;let n=1/0;} fn main()->i64{spawn worker();42}",
            "DivisionByZero",
        ),
    ] {
        let out = b.run(src, &["--fuel", "100"], None);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(trap),
            "{out:?}"
        );
    }
    let out = b.run("fn main()->type{usize}", &["--pointer-width", "32"], None);
    assert_eq!(out.stdout, b"u32\n");
}

#[test]
fn containers_copy_on_update_and_tasks_retain_suspended_roots() {
    let src = r#"
    fn churn() {
        for i in 0..1500 { let garbage = Vec::<i64>(i, i+1, i+2); }
    }
    fn main()->i64{
        let values=Vec::<i64>(3,-2,5,1);
        let sorted=values.sort().slice(1,3);
        let key="answer";
        let a=Map::<str,i64>{"zero":0,key:1,"answer":7,};
        let b=a.put("answer",31);
        spawn churn();
        yield;
        values[0]+sorted[0]+a["answer"]+b["answer"]
    }"#;
    let out = Build::new("collections").run(src, &[], None);
    assert_eq!(out.stdout, b"42\n", "{out:?}");
}

#[test]
fn cross_thread_transfer_after_source_teardown() {
    let out = Build::new("threads").run(
        include_str!("../../../examples/isolate.tyl"),
        &["--route", "prepare:apply"],
        Some(include_str!("../../../examples/isolate.c")),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"42\n");
}

#[test]
fn deny_local_handles_wrong_signatures_and_unsupported_imports() {
    let b = Build::new("reject");
    for (src, reason) in [
        (
            "pub fn p()->&mut i64{Ref(1)} pub fn h(x:&mut i64)->i64{x.get()}",
            "Sendable",
        ),
        (
            "pub fn p()->bool{true} pub fn h(x:i64)->i64{x}",
            "expected public",
        ),
        ("fn p()->i64{1} pub fn h(x:i64)->i64{x}", "expected public"),
        (
            "import fn read()->i64;pub fn p()->i64{read()} pub fn h(x:i64)->i64{x}",
            "unsupported",
        ),
    ] {
        let out = b.emit(src, &["--route", "p:h"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
    }
}

#[test]
fn message_failure_cleanup_and_reuse() {
    let src = r#"
        pub fn make(n:i64)->i64{n}
        pub fn handle(n:i64)->i64{42/n}
        pub fn deep()->Vec<Vec<str>>{
            let v=Vec::<str>("a");
            Vec::<Vec<str>>(v, v)
        }
        pub fn read(v:Vec<Vec<str>>)->i64{v[0][0].len()}
    "#;
    let host = r#"
        #include "update.c"
        int main(void){
            TyIsolate *a=ty_isolate_new(), *b=ty_isolate_new();
            TyMessage *m=NULL;
            int64_t n=0;
            if(ty_send(a,0,0,&m) || !ty_receive(b,m,&n))return 1;
            if(!strstr(b->error,"DivisionByZero"))return 2;
            if(!ty_send(a,2,1,&m) || m)return 3;
            if(ty_send(a,0,1,&m) || ty_receive(b,m,&n) || n!=42)return 4;
            if(ty_send(a,1,0,&m))return 5;
            ty_isolate_drop(a);
            if(ty_receive(b,m,&n) || n!=1)return 6;
            ty_isolate_drop(b);
            return 0;
        }"#;
    let out = Build::new("reuse").run(
        src,
        &["--route", "make:handle", "--route", "deep:read"],
        Some(host),
    );
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn reject_invalid_target_before_starting_zig() {
    let build = Build::new("invalid-target");
    for flags in [
        &["--target", "x86-linux-musl"][..],
        &[
            "--target",
            "x86-linux-musl",
            "--pointer-width",
            "64",
            "-o",
            "out",
        ],
        &["--target", "-O3", "-o", "out"],
    ] {
        assert_eq!(
            build.emit("fn main()->i64{1}", flags).status.code(),
            Some(3)
        );
    }
}

#[test]
#[cfg(target_pointer_width = "64")]
fn cached_units_link_and_follow_edits() {
    use std::os::unix::fs::PermissionsExt;
    let Build(ref dir) = Build::new("split");
    let shim = dir.join("zig");
    // Exercise the real split build even on CI machines with just a C compiler.
    fs::write(
        &shim,
        r#"#!/bin/sh
test "$1 $6 $7" = "cc -target x86_64-linux-musl" || exit 1
shift 7
exec cc -std=c11 "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(shim, fs::Permissions::from_mode(0o755)).unwrap();
    let cache = dir.join("cache");
    let paths = std::env::join_paths(
        std::iter::once(dir.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for seed in [1, 1, 2] {
        let mut src = String::new();
        for i in 0..20 {
            src.push_str(&format!("fn add{i}(x:i64)->i64 {{ x + 1 }}\n"));
        }
        src.push_str(&format!("fn main()->i64 {{ let mut x={seed};"));
        for i in 0..20 {
            src.push_str(&format!("x=add{i}(x);"));
        }
        src.push_str("x }");
        fs::write(dir.join("app.tyl"), src).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .current_dir(dir)
            .env("TYLE_AOT_CACHE", &cache)
            .env("PATH", &paths)
            .args([
                "aot",
                "--target",
                "x86_64-linux-musl",
                "app.tyl",
                "-o",
                "app",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let output = Command::new(dir.join("app")).output().unwrap();
        assert_eq!(output.stdout, format!("{}\n", seed + 20).as_bytes());
        // Header, runtime, dispatch and first batch stay stable across edits.
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 4 + seed);
    }
}

fn success(cmd: &mut Command) -> Output {
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

impl Build {
    fn rust_module(&self, name: &str, src: &str, flags: &[&str]) {
        let rs = self.0.join(format!("{name}.rs"));
        let output = self.emit(
            src,
            &[flags, &["--rust-out", rs.to_str().unwrap()]].concat(),
        );
        assert!(output.status.success(), "{output:?}");
        fs::write(self.0.join("app.c"), output.stdout).unwrap();
        success(Command::new("cc").current_dir(&self.0).args([
            "-std=c11",
            "-O1",
            "-fPIC",
            "-I.",
            "-c",
            "app.c",
            "-o",
            &format!("{name}.o"),
        ]));
    }

    fn rust_run(&self, src: &str, modules: &[&str]) -> Output {
        fs::write(self.0.join("main.rs"), src).unwrap();
        let mut cmd = Command::new("rustc");
        cmd.current_dir(&self.0).env("OUT_DIR", &self.0).args([
            "--edition=2024",
            "-Dwarnings",
            "main.rs",
            "-o",
            "host",
        ]);
        for module in modules {
            cmd.arg("-C").arg(format!("link-arg={module}.o"));
        }
        success(&mut cmd);
        success(&mut Command::new(self.0.join("host")))
    }
}

#[test]
fn rust_host_calls_and_receives_callbacks() {
    let b = Build::new("panel");
    b.rust_module(
        "panel",
        include_str!("../../../examples/aot-rust/panel.tyl"),
        &["--rust-type", "Settings=crate::model::Preferences"],
    );
    let run = b.rust_run(
        include_str!("../../../examples/aot-rust/src/main.rs"),
        &["panel"],
    );
    assert_eq!(run.stdout, "Editor: 深色\n".as_bytes());
}

#[test]
fn rust_exports_and_host_errors_are_isolated() {
    let b = Build::new("rust");
    b.rust_module(
        "math",
        r#"
        pub fn mul(x:f32,y:f64)->f64{f64(x)*y}
        pub fn echo(x:u64)->u64{x}
        pub fn hidden(x:Vec<i64>)->Vec<i64>{x}
    "#,
        &["--export", "mul", "--export", "echo"],
    );
    b.rust_module(
        "text",
        r#"
        import fn translate(s:str)->str;
        fn inner(s:str)->str {translate(s)}
        pub fn render(s:str)->str {inner(s)}
    "#,
        &[],
    );
    b.rust_run(
        r#"
        mod math;
        mod text;
        struct State;
        impl text::Host for State {
            fn translate(&mut self, s:&str)->Result<String,String>{
                if s=="panic" {panic!("bad host")}
                Ok(s.to_owned())
            }
        }
        fn main(){
            assert_eq!(math::mul(-1.5,2.0).unwrap(),-3.);
            assert_eq!(math::echo(u64::MAX).unwrap(),u64::MAX);
            let trap=text::render(&mut State,"panic").unwrap_err();
            assert!(trap.message.contains("T015") && trap.offset>0);
            for s in ["","a\0b","中文"] {assert_eq!(text::render(&mut State,s).unwrap(),s);}
        }
    "#,
        &["math", "text"],
    );
}

#[test]
fn rust_exports_require_visibility_and_supported_types() {
    let b = Build::new("rust-deny");
    let out = b.0.join("lib.rs");
    for src in [
        "fn bad()->i64{1}",
        "pub fn bad(x:&mut &mut i64)->i64{x.get().get()}",
    ] {
        let err = b.emit(
            src,
            &["--rust-out", out.to_str().unwrap(), "--export", "bad"],
        );
        assert_eq!(err.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&err.stderr).contains("E410"),
            "{err:?}"
        );
        assert!(!out.exists());
    }
}

#[test]
fn explicit_c_bindings_check_signatures_and_utf8() {
    let b = Build::new("ffi");
    let manifest = b.0.join("bindings.toml");
    let header = b.0.join("host.h");
    fs::write(
        &manifest,
        "headers=['host.h']\n[imports]\nconvert='host_convert'",
    )
    .unwrap();
    let flags = ["--ffi", manifest.to_str().unwrap()];
    let src = r#"import fn convert(v:str)->str;fn main()->str{convert("Hello")}"#;
    let compile = |def: &str| {
        fs::write(&header, def).unwrap();
        let c = b.emit(src, &flags);
        assert!(c.status.success(), "{c:?}");
        fs::write(b.0.join("app.c"), c.stdout).unwrap();
        Command::new("cc")
            .current_dir(&b.0)
            .args(["-I.", "-std=c11", "app.c", "-o", "app", "-lm"])
            .output()
            .unwrap()
    };
    let bad = compile("int host_convert(TyleStr s){ return 1; }");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("FFI signature mismatch"));
    assert!(
        compile("TyleStr host_convert(TyleStr s){return s;}")
            .status
            .success()
    );
    assert_eq!(
        success(&mut Command::new(b.0.join("app"))).stdout,
        b"Hello\n"
    );
    assert!(
        compile(
            "TyleStr host_convert(TyleStr s){static uint8_t bad=255;return (TyleStr){&bad,1};}"
        )
        .status
        .success()
    );
    let trap = Command::new(b.0.join("app")).output().unwrap();
    assert_eq!(trap.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&trap.stderr).contains("T015"));
    fs::write(&manifest, "[imports]\nconvert='bad()'").unwrap();
    assert!(String::from_utf8_lossy(&b.emit(src, &flags).stderr).contains("E411"));
}

#[test]
fn rust_records_variants_and_collections() {
    let b = Build::new("rust-shapes");
    b.rust_module(
        "shapes",
        r#"
struct User {
    name: str,
    age: Option<u8>,
    notes: Vec<str>,
}
enum Change {
    Reset,
    Replace(User),
    Edited { id: i64, data: bytes },
}
import fn edit(c: Change) -> Result<User, str>;
pub fn apply(c: Change) -> Result<User, str> { edit(c) }
pub fn echo(c: Change) -> Change { c }
pub fn array(xs: Array<i64, 3>) -> Array<i64, 3> {xs}

pub fn update(items:Map<str,i64>)->Map<str,i64> {items.put("b",items["a"]+1)}
pub fn sizes(xs:Vec<i64>)->i64 { xs.len() }
pub fn greet(user:User)->str { user.name + user.notes[0] }
pub fn sample()->Change { Change::Edited { id: 7, data: "hello".bytes() } }
"#,
        &[],
    );
    b.rust_run(
        r#"
mod shapes;
use shapes::types::{Change,User};
struct Editor;
impl shapes::Host for Editor {
    fn edit(&mut self,c:Change)->Result<Result<User,String>,String>{
        match c{
            Change::Reset=>Ok(Err("cancel".into())),
            Change::Replace(u)=>Ok(Ok(u)),
            Change::Edited{..}=>Err("invalid".into()),
        }
    }
}
fn main(){
    let user=User{name:"测试\0".into(),age:Some(42),notes:vec!["one".into(), "two".into()]};
    assert_eq!(shapes::greet(user.clone()).unwrap(),"测试\0one");
    assert_eq!(shapes::sample().unwrap(), Change::Edited{id:7,data:b"hello".to_vec()});
    assert!(shapes::sizes(vec![0;65537]).unwrap_err().message.contains("HeapLimit"));
    assert_eq!(shapes::sizes(vec![]).unwrap(),0);
    let ordered=vec![("b".into(),2),("a".into(),41)];
    assert_eq!(shapes::update(ordered).unwrap(),[("b".into(),42),("a".into(),41)]);
    assert!(shapes::update(vec![("a".into(),1),("a".into(),2)]).unwrap_err().message.contains("duplicate"));
    assert_eq!(shapes::sizes(vec![1,2]).unwrap(),2);
    let absent=Change::Replace(User{name:String::new(),age:None,notes:vec![]});
    assert_eq!(shapes::echo(absent.clone()).unwrap(),absent);
    assert_eq!(shapes::apply(&mut Editor, Change::Replace(user.clone())).unwrap(), Ok(user));
    assert_eq!(shapes::apply(&mut Editor, Change::Reset).unwrap(), Err("cancel".into()));
    let edit=Change::Edited{id:-1,data:vec![0,255]};
    assert_eq!(shapes::echo(edit.clone()).unwrap(), edit);
    assert!(shapes::apply(&mut Editor,edit).unwrap_err().message.contains("invalid"));
    assert_eq!(shapes::array([3,4,5]).unwrap(),[3,4,5]);
}
"#,
        &["shapes"],
    );
}

#[test]
fn rust_opaque_identity_methods_and_trap_cleanup() {
    let b = Build::new("rust-opaque");
    b.rust_module(
        "window",
        r#"
opaque Window;
impl Window {
    import fn width(self) -> i64;
}
import fn shared() -> Window;
pub fn read(w:Window)->i64 {w.width()}
pub fn same(w:Window)->bool {w==shared()}
pub fn identity(w:Window)->Window { w }

struct Handle { win: Window }
pub fn wrap(w:Window)->Handle { Handle { win:w } }
pub fn fail(w:Window)->i64 { shared().width()/0 }
"#,
        &[],
    );
    b.rust_run(
        r#"
mod window;
use std::sync::Arc;
pub struct Window(i64);
struct App(Arc<Window>);
impl window::Host for App {
    fn shared(&mut self)->Result<Arc<Window>,String>{Ok(self.0.clone())}
    fn window_width(&mut self,w:Arc<Window>)->Result<i64,String>{Ok(w.0)}
}
fn main(){
    let w=Arc::new(Window(42));
    let mut app=App(w.clone());
    assert!(window::same(&mut app,w.clone()).unwrap());
    assert!(!window::same(&mut app,Arc::new(Window(42))).unwrap());
    assert_eq!(window::read(&mut app,w.clone()).unwrap(),42);
    assert!(Arc::ptr_eq(&window::identity(w.clone()).unwrap(),&w));
    assert!(Arc::ptr_eq(&window::wrap(w.clone()).unwrap().win,&w));
    assert!(window::fail(&mut app,w.clone()).unwrap_err().message.contains("DivisionByZero"));
    assert_eq!(Arc::strong_count(&w),2);
}
"#,
        &["window"],
    );
}

#[test]
fn rust_async_wake_select_cancel_and_group_cleanup() {
    let b = Build::new("rust-async");
    b.rust_module("net", include_str!("fixtures/aot/async.tyl"), &[]);
    b.rust_run(include_str!("fixtures/aot/async.rs"), &["net"]);
}

#[test]
fn rust_json_schema_round_trip_and_rejection() {
    let b = Build::new("json");
    b.rust_module(
        "settings",
        r#"
        #[pure] fn positive(x:i64)->bool { x>0 }
        enum Event { Idle, Count(u8), Pair(i64,bool), Move { x:i64 } }
        struct Row {
            #[json(rename="key")] name:str,
            #[json(default=42,validate=positive)] size:i64,
            tags:Vec<Event>, extra:Option<u8>, meta:Map<str,u64>,
        }
        pub fn parse(input:str)->Result<str,str>{
            let row=json::decode(Row,input)?;
            json::encode(row)
        }
        pub fn integer(input:str)->Result<i64,str>{json::decode(i64,input)}
        pub fn float(input:str)->Result<str,str>{
            let x=json::decode(f64,input)?;
            json::encode(x)
        }
        pub fn single(input:str)->Result<str,str>{
            let x=json::decode(f32,input)?;
            json::encode(x)
        }
        pub fn coords(input:str)->Result<str,str>{
            let v=json::decode(Array::<i64,3>,input)?;
            json::encode(v)
        }
        pub fn trim(text:str)->str{text.trim()}
    "#,
        &[],
    );
    b.rust_run(r###"
        mod settings;
        fn main() {
            let mut s=settings::Isolate::default();
            let input=r#"{"tags":["Idle",{"Count":3},{"Pair":[-4,true]},{"Move":{"x":9}}],"meta":{"z":18446744073709551615,"a":0},"key":"\uD83D\uDE03\n\u0000"}"#;
            let text=s.parse(input).unwrap().unwrap();
            assert_eq!(text,r#"{"key":"😃\u000a\u0000","size":42,"tags":["Idle",{"Count":3},{"Pair":[-4,true]},{"Move":{"x":9}}],"extra":null,"meta":{"z":18446744073709551615,"a":0}}"#);
            assert_eq!(s.parse(&text).unwrap().unwrap(),text);
            for bad in [
                text.replace("42","0"),
                text.replace("42","null"),
                text.replace("null","256"),
                text.replace("null","2.5"),
                text.replace("null","2e1"),
                text.replace("Idle","Unknown"),
                text.replace("[-4,true]","[1]"),
                text.replace("[-4,true]","[1,2,3]"),
                text.replace("true","true,\"x\":0"),
                text.replace("18446744073709551615","18446744073709551616"),
                text.replace("\"a\"",r#""\u007a""#),
                text.replace("😃",r"\uD800"),
                text.replace("😃",r"\uD800\u0080"),
                text.replace("😃",r"\uDFFF"),
                text.replace("😃","\n"),
                text.replace("😃",r"\x00"),
                text.replace("\"size\"",r#""ke\u0079""#),
                text.replace("\"key\"","\"extraKey\""),
                text.replace("\"tags\"","\"other\""),
                text.replace("true]","true,]"),
                text.clone()+"x",
            ] {assert!(s.parse(&bad).unwrap().is_err(),"{bad}");}
            for i in 0..text.len() {
                if text.is_char_boundary(i){assert!(s.parse(&text[..i]).unwrap().is_err());}
            }
            assert_eq!(s.integer("-9223372036854775808").unwrap(),Ok(i64::MIN));
            for n in ["-9223372036854775809","9223372036854775808","-0","1e2","1.2","01","+1",""] {
                assert!(s.integer(n).unwrap().is_err());
            }
            for n in ["-0","1.25","1e-20","5e-324","1.7976931348623157e308","0.1"] {
                assert_eq!(s.float(n).unwrap().unwrap(),n.parse::<f64>().unwrap().to_string());
            }
            assert_eq!(s.single("0.1").unwrap().unwrap(),"0.1");
            assert!(s.single("1e40").unwrap().is_err());
            for n in ["1e309","NaN","1e","2.","-.2","inf","2e+"] {assert!(s.float(n).unwrap().is_err());}
            assert_eq!(s.coords(" [1, 2,3] ").unwrap().unwrap(),"[1,2,3]");
            assert!(s.coords("[1,2]").unwrap().is_err());
            assert_eq!(s.trim("\u{2002}\u{a0}好 \n").unwrap(),"好");
        }
    "###,&["settings"]);
}

#[test]
fn runtime_reflection_matches_vm() {
    let b = Build::new("reflection");
    let src = r#"
        struct Sample {size:i64,key:str}
        enum Action { Idle, Move {x:i64}, Text(str) }
        impl Sample {fn count(self)->i64{self.size}}
        fn reflect(t:type)->str {
            type_info(t).fields + type_info(t).variants + type_info(t).methods
        }
        fn main()->str {reflect(Sample)+reflect(Action)}
    "#;
    let out = b.run(src, &[], None);
    let reference = success(
        Command::new(env!("CARGO_BIN_EXE_tyle"))
            .arg("run")
            .arg(b.0.join("example.tyl")),
    );
    assert!(out.status.success());
    assert_eq!(out.stdout, reference.stdout);
}

#[test]
fn rust_build_rules_use_explicit_capabilities() {
    let b = Build::new("rules");
    let src = include_str!("../../../examples/rule.tyl");
    let denied = b.emit(src, &[]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("E410"));
    b.rust_module("rule", src, &[]);
    let run = b.rust_run(include_str!("../../../examples/aot-rule.rs"), &["rule"]);
    assert_eq!(run.stdout, b"compile sdk/include/input.cpp\n");
}

#[test]
fn rust_actions_commit_only_after_task_group_success() {
    let b = Build::new("txn");
    b.rust_module(
        "txn",
        r#"
        pub fn query() -> Result<str, str> { dep::get(str) }
        pub fn stage(input: str) -> bool { build::action("x", input) }
        fn child(n: i64) {
            let ok = stage("child");
            let result = 42 / n;
        }
        pub fn parent(n: i64) -> bool {
            let ok = stage("parent");
            spawn child(n);
            ok
        }
        pub fn ordinary() -> Result<bool, str> {
            let ok = stage("ordinary");
            Result::<bool, str>::Err("expected")
        }
    "#,
        &[],
    );
    b.rust_run(
        r#"
        mod txn { include!(concat!(env!("OUT_DIR"), "/txn.rs")); }
        fn main() {
            let mut iso = txn::Isolate::default();
            let inputs = txn::Providers { str: Some("hello".into()) };
            assert_eq!(iso.query(&inputs).unwrap().unwrap(), "hello");
            let mut log = vec![];
            assert!(iso.stage(&mut log, &"x".repeat(4095)).unwrap());
            assert!(iso.stage(&mut log, &"é".repeat(2048)).unwrap_err().message.contains("T009"));
            assert!(iso.parent(&mut log, 0).unwrap_err().message.contains("T006"));
            assert_eq!(log.len(), 1);
            assert_eq!(iso.ordinary(&mut log).unwrap(), Err("expected".into()));
            assert_eq!(log[1].input,"ordinary");
            assert!(iso.parent(&mut log, 1).unwrap());
            assert_eq!(log[2].input,"parent");
            assert_eq!(log[3].input,"child");
            log.resize(1023, log[2].clone());
            assert!(iso.parent(&mut log, 1).unwrap_err().message.contains("T009"));
            assert_eq!(log.len(), 1023);
            assert!(iso.stage(&mut log, "last").unwrap());
            assert_eq!(log.len(), 1024);
        }
    "#,
        &["txn"],
    );
}

#[test]
fn text_collections_and_binary_data_cross_rust_and_match_vm() {
    let b = Build::new("stdlib");
    let src = include_str!("fixtures/aot/library.tyl");
    let out = b.run(src, &[], None);
    let vm = success(
        Command::new(env!("CARGO_BIN_EXE_tyle"))
            .arg("run")
            .arg(b.0.join("example.tyl")),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, vm.stdout);
    assert_eq!(
        out.stdout,
        "SS-B-一 i\u{307}σ 7 5 13 true 40 0000fffe i16 12.35 11 12\n".as_bytes()
    );
    b.rust_module("ops", src, &[]);
    b.rust_run(include_str!("fixtures/aot/library.rs"), &["ops"]);
}

#[test]
fn rust_type_values_and_atoms_have_checked_module_local_bindings() {
    let b = Build::new("type-values");
    b.rust_module(
        "schema",
        r#"
        struct Field { kind: type, key: atom }
        import fn choose(key: atom, kind: type) -> type;
        import fn rename(key: atom) -> atom;
        pub fn field(key: atom, kind: type) -> Field {
            Field { kind: choose(key, kind), key: rename(key) }
        }
        pub fn describe(f: Field) -> str { type_info(f.kind).name }
        pub fn schema_type() -> type { Field }
        pub fn lookup(m: Map<atom, type>, key: atom) -> type { m[key] }
        pub fn identity(key: atom) -> atom { key }
    "#,
        &[],
    );
    b.rust_run(
        r#"
        mod schema { include!(concat!(env!("OUT_DIR"), "/schema.rs")); }
        use schema::TypeValue;
        struct Host;
        impl schema::Host for Host {
            fn choose(&mut self,key:&str,t:TypeValue)->Result<TypeValue,String>{
                assert_eq!(key,"名");
                assert_eq!(t.name(),"bool");
                Ok(TypeValue::from_name("i64").unwrap())
            }
            fn rename(&mut self,key:&str)->Result<String,String>{Ok(format!("new.{key}"))}
        }
        fn main()->Result<(),schema::Error>{
            let boolean=TypeValue::from_name("bool").unwrap();
            assert!(TypeValue::from_name("Unknown").is_none());
            let f=schema::field(&mut Host,"名",boolean)?;
            assert_eq!(f.key,"new.名");
            assert_eq!(schema::describe(f)?,"i64");
            assert_eq!(schema::schema_type()?,TypeValue::from_name("Field").unwrap());
            assert_eq!(schema::identity("a\0b")?,"a\0b");
            assert_eq!(schema::lookup(vec![("abc".into(),boolean)],"abc")?,boolean);
            Ok(())
        }
    "#,
        &["schema"],
    );
}

#[test]
fn rust_concrete_generics_and_recursive_collections() {
    let b = Build::new("tree");
    b.rust_module("data", include_str!("fixtures/aot/tree.tyl"), &[]);
    b.rust_run(include_str!("fixtures/aot/tree.rs"), &["data"]);

    let path = b.0.join("conflict.rs");
    let output = b.emit(
        r#"
        struct Page<T> { value: T }
        struct Page__str { total: i64 }
        pub fn bad(a: Page<str>, b: Page__str) -> i64 { b.total }
        "#,
        &["--rust-out", path.to_str().unwrap()],
    );
    assert!(!output.status.success());
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        err.contains("E410") && err.contains("conflicting Rust type name"),
        "{err}"
    );
    assert!(!path.exists());
}

#[test]
fn rust_cells_preserve_identity_borrows_and_snapshots() {
    let b = Build::new("rust-cells");
    b.rust_module("state", include_str!("fixtures/aot/cell.tyl"), &[]);
    b.rust_run(include_str!("fixtures/aot/cell.rs"), &["state"]);
}

#[test]
fn rust_interfaces_dispatch_and_preserve_concrete_receivers() {
    let b = Build::new("rust-widgets");
    b.rust_module("widgets", include_str!("fixtures/aot/widgets.tyl"), &[]);
    b.rust_run(include_str!("fixtures/aot/widgets.rs"), &["widgets"]);
    let out = b.0.join("empty.rs");
    let result = b.emit(
        "interface Empty {fn call();} pub fn bad(x: Empty)->Empty{x}",
        &["--rust-out", out.to_str().unwrap()],
    );
    assert!(!result.status.success());
    let err = String::from_utf8_lossy(&result.stderr);
    assert!(
        err.contains("E410") && err.contains("no concrete receivers"),
        "{err}"
    );
}

#[test]
fn rust_callbacks_round_trip_captures_and_recover_from_traps() {
    let b = Build::new("rust-events");
    b.rust_module("events", include_str!("fixtures/aot/events.tyl"), &[]);
    b.rust_run(include_str!("fixtures/aot/events.rs"), &["events"]);
}

#[test]
fn rust_callback_only_export_keeps_dispatch_and_requires_capabilities_at_call_time() {
    let b = Build::new("rust-callback-export");
    b.rust_module(
        "factory",
        r#"
        opaque Window;
        impl Window { import fn render(self, label: str) -> i64; }
        struct Menu { action: fn(str) -> i64 }
        pub fn make(w:Window) -> Menu {
            Menu { action: [w] |label| w.render(label) }
        }
        import fn unrelated() -> bool;
        pub fn other() -> bool { unrelated() }
    "#,
        &["--export", "make"],
    );
    b.rust_run(
        r#"
        mod factory;
        use std::sync::Arc;
        pub struct Window(i64);
        struct App;
        impl factory::Host for App {
            fn window_render(&mut self, w:Arc<Window>, label:&str)->Result<i64,String>{
                Ok(w.0+label.len() as i64)
            }
        }
        fn main()->Result<(),factory::Error>{
            let window=Arc::new(Window(40));
            let menu = factory::make(window.clone())?;
            assert_eq!(Arc::strong_count(&window),2);
            assert_eq!(menu.action.call(&mut App,"OK")?,42);
            drop(menu);
            assert_eq!(Arc::strong_count(&window),1);
            Ok(())
        }"#,
        &["factory"],
    );
}

#[test]
fn mixed_c_and_rust_imports_preserve_effects_and_cleanup() {
    let b = Build::new("mixed");
    let manifest = b.0.join("ffi.toml");
    fs::write(
        &manifest,
        r#"headers=["native.h"]
[imports]
triple="native_triple"
release="native_release"
last="native_last"
"#,
    )
    .unwrap();
    fs::write(
        b.0.join("native.h"),
        r#"
static int64_t released;
static int64_t native_triple(int64_t n) { return n*3; }
static void native_release(int64_t id) { released=id; }
static int64_t native_last(void) { return released; }
"#,
    )
    .unwrap();
    let flags = ["--ffi", manifest.to_str().unwrap()];
    b.rust_module(
        "mix",
        r#"
        import fn triple(n:i64)->i64;
        import fn release(id:i64);
        import fn last()->i64;
        import fn add(n:i64)->i64;
        #[suspend] import fn wait(n:i64)->i64;
        fn wrap(n:i64)->i64 { triple(n) }
        pub fn direct(n:i64)->i64 { wrap(n) }
        pub fn mixed(n:i64)->i64 { add(wrap(n)) }
        pub fn released()->i64 { last() }
        pub fn fail(n:i64)->i64 { defer release(7); wrap(1)/n }
        pub fn task_wait()->i64 { defer release(9); wait(wrap(3)) }
    "#,
        &flags,
    );
    b.rust_run(
        r#"
        mod mix;
        struct Host;
        impl mix::Host for Host{
            fn add(&mut self,n:i64)->Result<i64,String>{Ok(n+3)}
            fn wait(&mut self,n:i64)->mix::HostFuture<i64>{
                assert_eq!(n,9);
                Box::pin(std::future::pending())
            }
        }
        fn main()->Result<(),mix::Error>{
            use std::task::{Context,Waker};
            assert_eq!(mix::direct(14)?,42);
            let mut iso=mix::Isolate::default();
            let mut host=Host;
            assert_eq!(iso.mixed(&mut host,13)?,42);
            assert_eq!(iso.fail(1)?,3);
            assert_eq!(iso.released()?,7);
            {
                let mut job=std::pin::pin!(iso.task_wait(&mut host));
                assert!(job.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
            }
            assert_eq!(iso.released()?,9);
            assert!(iso.fail(0).unwrap_err().message.contains("T006"));
            assert_eq!(iso.released()?,7);
            Ok(())
        }
    "#,
        &["mix"],
    );
    let rs = b.0.join("bad.rs");
    let bad = b.emit(
        "#[suspend] import fn triple(n:i64)->i64; pub fn bad()->i64{triple(5)}",
        &["--ffi", flags[1], "--rust-out", rs.to_str().unwrap()],
    );
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("E410") && err.contains("suspending"), "{err}");
    assert!(!rs.exists());
}

#[test]
fn separate_rust_modules_can_link_identical_scripts_with_distinct_native_state() {
    let b = Build::new("distinct");
    let manifest = b.0.join("bindings.toml");
    fs::write(
        &manifest,
        "headers=['counter.h']\n[imports]\nnext='counter_next'",
    )
    .unwrap();
    for (name, initial) in [("left", 10), ("right", 20)] {
        fs::write(b.0.join("counter.h"), format!("static int64_t counter_next(void) {{ static int64_t count = {initial}; return ++count; }}")).unwrap();
        b.rust_module(
            name,
            "import fn next()->i64; pub fn step()->i64 { next() }",
            &["--ffi", manifest.to_str().unwrap()],
        );
    }
    b.rust_run(
        r#"
        mod left;
        mod right;
        fn main() {
            assert_eq!(left::step().unwrap(), 11);
            assert_eq!(right::step().unwrap(), 21);
            assert_eq!(left::step().unwrap(), 12);
        }
    "#,
        &["left", "right"],
    );
}

#[test]
fn rust_modules_share_application_owned_records_and_handles() {
    let b = Build::new("shared_types");
    let src = r#"
        struct Point { x:i64, y:i64 }
        enum Event { Reset, Click(Point), Label { text:str } }
        opaque Window;
        import fn send(w:Window,e:Event)->Event;
        pub fn forward(w:Window,e:Event)->Event { send(w,e) }
        pub fn origin()->Event { Event::Click(Point{x:0,y:0}) }
    "#;
    for name in ["panel", "editor"] {
        b.rust_module(
            name,
            src,
            &[
                "--rust-type",
                "Point=crate::model::Position",
                "--rust-type",
                "Event=crate::model::Action",
                "--rust-type",
                "Window=crate::model::Surface",
            ],
        );
    }
    b.rust_run(
        r#"
        mod panel;
        mod editor;
        pub mod model {
            #[derive(Clone,PartialEq,Debug)]
            pub struct Position { pub y:i64, pub x:i64 }
            #[derive(Clone,PartialEq,Debug)]
            pub enum Action { Label{text:String}, Click(Position), Reset }
            pub struct Surface(pub u32);
        }
        use model::*;
        use std::sync::Arc;
        struct App;
        impl editor::Host for App {
            fn send(&mut self,w:Arc<Surface>,e:Action)->Result<Action,String>{
                assert_eq!(w.0,42);
                Ok(e)
            }
        }
        fn main() {
            let event:panel::types::Event=panel::origin().unwrap();
            let out:Action=editor::forward(&mut App,Arc::new(Surface(42)),event).unwrap();
            assert_eq!(out,Action::Click(Position{x:0,y:0}));
        }
    "#,
        &["editor", "panel"],
    );
    let rs = b.0.join("bad.rs");
    for (flags, msg) in [
        (
            vec!["--rust-type", "Missing=crate::Point"],
            "unused Rust type",
        ),
        (
            vec![
                "--rust-type",
                "Event=crate::A",
                "--rust-type",
                "Event=crate::B",
            ],
            "duplicate Rust type",
        ),
        (
            vec!["--rust-type", "Event=crate::Action;panic!()"],
            "invalid Rust type path",
        ),
    ] {
        let out = b.emit(
            src,
            &[&["--rust-out", rs.to_str().unwrap()][..], &flags].concat(),
        );
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(msg),
            "{out:?}"
        );
    }
}

#[test]
fn rust_type_mappings_require_matching_field_types() {
    let b = Build::new("bad_shape");
    b.rust_module(
        "schema",
        "struct Point { x:i64 } pub fn read(p:Point)->i64 { p.x }",
        &["--rust-type", "Point=crate::Position"],
    );
    fs::write(
        b.0.join("main.rs"),
        "mod schema; pub struct Position { pub x: String } fn main() {}",
    )
    .unwrap();
    let output = Command::new("rustc")
        .current_dir(&b.0)
        .args(["--edition=2024", "--emit=metadata", "main.rs"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && err.contains("E0308")
            && err.contains("String")
            && err.contains("i64"),
        "{err}"
    );
}

#[test]
fn c_records_roundtrip_nested_values_and_validate_views() {
    let b = Build::new("ffi_records");
    let manifest = b.0.join("bindings.toml");
    let config = r#"headers=["records.h"]
[imports]
transform="transform_input"
release="release_input"
last="last_input"
[records.Point]
name="struct XY"
fields={x="left",y="top"}
[records.Item]
name="Payload"
fields={id="key",point="pos",valid="ok",text="label",data="bytes"}
"#;
    fs::write(&manifest, config).unwrap();
    let header = r#"
struct XY { float top; int32_t left; };
typedef struct { struct XY pos; bool ok; TyleBytes bytes; uint64_t key; TyleStr label; } Payload;
static uint64_t seen;
static uint64_t last_input(void) {return seen;}
static void release_input(Payload p) {seen=p.key;}
static Payload transform_input(Payload v) {
    static const uint8_t bad = 255;
    if (!v.ok) v.label=(TyleStr){&bad,1};
    v.pos.left++;
    v.pos.top *= 2;
    v.key--;
    return v;
}
"#;
    fs::write(b.0.join("records.h"), header).unwrap();
    let src = r#"
        struct Point { x:i32, y:f32 }
        struct Item { id:u64, point:Point, valid:bool, text:str, data:bytes }
        import fn transform(item:Item)->Item;
        import fn release(item:Item);
        import fn last()->u64;
        pub fn run(item:Item)->Item { defer release(item); transform(item) }
        pub fn seen()->u64 { last() }
    "#;
    let flags = ["--ffi", manifest.to_str().unwrap()];
    b.rust_module("records", src, &flags);
    b.rust_run(r#"
        mod records;
        use records::types::*;
        fn main(){
            let mut input=Item{id:u64::MAX,point:Point{x:-5,y:1.25},valid:true,text:"中文\0".into(),data:vec![0,255]};
            let output=records::run(input.clone()).unwrap();
            assert_eq!(output,Item{id:u64::MAX-1,point:Point{x:-4,y:2.5},..input.clone()});
            assert_eq!(records::seen().unwrap(),u64::MAX);
            input.valid=false;input.id=99;
            assert!(records::run(input).unwrap_err().message.contains("T015"));
            assert_eq!(records::seen().unwrap(),99);
        }
    "#,&["records"]);
    let rs = b.0.join("bad.rs");
    let flags = [
        "--ffi",
        manifest.to_str().unwrap(),
        "--rust-out",
        rs.to_str().unwrap(),
    ];
    for (bad, expected) in [
        (config.replace(",y=\"top\"", ""), "E410"),
        (config.replace("\"top\"", "\"left\""), "E411"),
        (config.replace("\"top\"", "\"x);oops(\""), "E411"),
        (config.replace("struct XY", "XY;"), "E411"),
    ] {
        fs::write(&manifest, bad).unwrap();
        let out = b.emit(src, &flags);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    }
    fs::write(&manifest, config).unwrap();
    fs::write(
        b.0.join("records.h"),
        header.replace("float top", "double top"),
    )
    .unwrap();
    let out = b.emit(src, &flags);
    assert!(out.status.success());
    fs::write(b.0.join("app.c"), out.stdout).unwrap();
    let cc = Command::new("cc")
        .current_dir(&b.0)
        .args(["-I.", "-std=c11", "-fsyntax-only", "app.c"])
        .output()
        .unwrap();
    assert!(
        !cc.status.success() && String::from_utf8_lossy(&cc.stderr).contains("FFI field mismatch")
    );
}

#[test]
fn c_libc_record_fields_are_mapped_by_name() {
    let b = Build::new("libc_record");
    let manifest = b.0.join("bindings.toml");
    fs::write(
        &manifest,
        include_str!("../../../examples/aot-div/bindings.toml"),
    )
    .unwrap();
    let flags = ["--ffi", manifest.to_str().unwrap()];
    let out = b.run(
        include_str!("../../../examples/aot-div/main.tyl"),
        &flags,
        None,
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"42\n");
    for ty in [
        "enum Division { Zero, Other(i32) }",
        "struct Division { remainder:i32, quotient:Vec<i32> }",
        "struct Division { remainder:i32, value:i32 }",
    ] {
        let out=b.emit(&format!("{ty} import fn divide(n:i32,d:i32)->Division;fn main()->i32{{let out=divide(7i32,3i32); 1i32}}"),&flags);
        assert_eq!(out.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("E410"),
            "{out:?}"
        );
    }
}

#[test]
fn owned_c_handles_follow_gc_and_rust_invocation_lifetimes() {
    let b = Build::new("c_handles");
    let manifest = b.0.join("ffi.toml");
    let config = r#"headers=["native.h"]
[handles.Resource]
name="struct Token"
drop="release_token"
[imports]
acquire="new_token"
read="read_token"
live="count_tokens"
inspect="inspect_token"
observed="observed_token"
"#;
    fs::write(&manifest, config).unwrap();
    fs::write(
        b.0.join("native.h"),
        r#"
struct Token { int64_t value; };
static int64_t live_tokens, last;
static void inspect_token(struct Token *p) {last=p->value;}
static int64_t observed_token(void) {return last;}
static struct Token *new_token(int64_t value) {
    if (value < 0) return NULL;
    struct Token *p = malloc(sizeof *p);
    if (p) { p->value=value; ++live_tokens; }
    return p;
}
static int64_t read_token(struct Token *p) {return p->value;}
static void release_token(struct Token *p) {--live_tokens;free(p);}
static int64_t count_tokens(void) {return live_tokens;}
"#,
    )
    .unwrap();
    let src = r#"
opaque Resource;
import fn acquire(n:i64)->Resource;
import fn read(r:Resource)->i64;
import fn live()->i64;
import fn inspect(r:Resource);
import fn observed()->i64;
pub fn last()->i64 { observed() }
pub fn exhaust()->i64 {
    defer inspect(acquire(21));
    while true {}
    0
}
#[suspend] import fn wait()->i64;
pub fn count()->i64 { live() }
pub fn use_one(n:i64)->i64 {
    let a=acquire(n);
    let alias=a;
    if alias!=a { return -1; }
    if a==acquire(n) { return -2; }
    read(alias)/n
}
pub fn churn()->i64 {
    let root=acquire(42);
    let mut i=0;
    while i<3000 {
        let t=acquire(i);
        i=read(t)+1;
    }
    if live()>=3001 { return -1; }
    read(root)
}
pub fn pending()->i64 {
    let a=acquire(42);
    defer inspect(a);
    let n=wait();
    read(a)+n
}
"#;
    let flags = ["--ffi", manifest.to_str().unwrap()];
    b.rust_module("resources", src, &flags);
    b.rust_run(
        r#"
mod resources;
use std::task::{Context,Waker};
struct Host;
impl resources::Host for Host {
    fn wait(&mut self)->resources::HostFuture<i64> { Box::pin(std::future::pending()) }
}
fn main(){
    let mut iso=resources::Isolate::default();
    assert_eq!(iso.use_one(42).unwrap(),1);
    assert_eq!(resources::count().unwrap(),0);
    assert_eq!(iso.churn().unwrap(),42);
    assert_eq!(resources::count().unwrap(),0);
    assert!(iso.use_one(0).unwrap_err().message.contains("DivisionByZero"));
    assert_eq!(resources::count().unwrap(),0);
    assert!(iso.use_one(-1).unwrap_err().message.contains("HostError"));
    assert_eq!(resources::count().unwrap(),0);
    {
        let mut host=Host;
        let mut task=std::pin::pin!(iso.pending(&mut host));
        assert!(task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        assert_eq!(resources::count().unwrap(),1);
    }
    assert_eq!(resources::count().unwrap(),0);
    assert_eq!(resources::last().unwrap(),42);
    assert!(iso.exhaust().unwrap_err().message.contains("OutOfFuel"));
    assert_eq!(resources::last().unwrap(),21);
    assert_eq!(resources::count().unwrap(),0);
    assert_eq!(iso.use_one(2).unwrap(),1);
}
"#,
        &["resources"],
    );
    let rs = b.0.join("bad.rs");
    let flags = [
        "--ffi",
        manifest.to_str().unwrap(),
        "--rust-out",
        rs.to_str().unwrap(),
    ];
    for bad in [
        "pub fn leak()->Resource{acquire(1)}",
        "pub fn fake(r:Resource)->i64{read(r)}",
        "import fn rust(r:Resource)->i64;pub fn leak()->i64{rust(acquire(2))}",
        "struct Bag{r:Resource} pub fn leak()->Bag{Bag{r:acquire(3)}}",
    ] {
        let out = b.emit(&format!("{src}{bad}"), &flags);
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("C handle Resource"),
            "{out:?}"
        );
    }
    for bad in [
        config.replace("struct Token", "Token*"),
        config.replace("release_token", "release()"),
        format!("{config}free='release_token'\n"),
    ] {
        fs::write(&manifest, bad).unwrap();
        let out = b.emit(src, &flags);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("E411"),
            "{out:?}"
        );
    }
    fs::write(&manifest, config).unwrap();
    let path = b.0.join("native.h");
    let header = fs::read_to_string(&path).unwrap().replace(
        "void release_token(struct Token *p)",
        "void release_token(void *p)",
    );
    fs::write(&path, header).unwrap();
    let out = b.emit(src, &flags);
    assert!(out.status.success());
    fs::write(b.0.join("app.c"), out.stdout).unwrap();
    let cc = Command::new("cc")
        .current_dir(&b.0)
        .args(["-I.", "-std=c11", "-fsyntax-only", "app.c"])
        .output()
        .unwrap();
    assert!(
        !cc.status.success()
            && String::from_utf8_lossy(&cc.stderr).contains("FFI destructor mismatch")
    );
}

#[test]
fn nullable_c_handles_and_status_outputs_are_typed() {
    let b = Build::new("c_status");
    let manifest = b.0.join("ffi.toml");
    fs::write(
        &manifest,
        r#"headers=["native.h"]
[handles.Token]
name="Token"
drop="free_token"
[records.Point]
name="Point"
fields={x="x"}
[imports]
find="find_token"
value="read_token"
open="try_open"
maybe_open="try_open"
point="get_point"
check="check_token"
lookup="get_label"
count="count_tokens"
"#,
    )
    .unwrap();
    fs::write(
        b.0.join("native.h"),
        r#"
typedef struct { int64_t value; } Token;
typedef struct { int64_t x; } Point;
static int64_t live;
static int64_t count_tokens(void){return live;}
static Token *find_token(int64_t n){
    if (!n) return NULL;
    Token *t=malloc(sizeof *t);
    if (t) {t->value=n;++live;}
    return t;
}
static void free_token(Token *t){--live;free(t);}
static int32_t read_token(Token *t,int64_t *out){
    if (!t) return -42;
    *out=t->value;return 0;
}
static int32_t try_open(int64_t n,Token **out){
    if (n<0) return 17;
    *out=find_token(n);return 0;
}
static int32_t check_token(Token *t){return t ? 0 : 13;}
static int32_t get_point(Point *out){out->x=INT64_MIN;return 0;}
static int32_t get_label(bool ok,TyleStr *out){
    if (!ok) return -9;
    *out=(TyleStr){(const uint8_t*)"ok",2};return 0;
}
"#,
    )
    .unwrap();
    let src = r#"
opaque Token;
struct Point { x:i64 }
import fn find(n:i64)->Option<Token>;
import fn value(t:Option<Token>)->Result<i64,i32>;
import fn maybe_open(n:i64)->Result<Option<Token>,i32>;
import fn open(n:i64)->Result<Token,i32>;
import fn check(t:Option<Token>)->Result<void,i32>;
import fn point()->Result<Point,i32>;
import fn lookup(ok:bool)->Result<str,i32>;
import fn count()->i64;
pub fn live()->i64 { count() }
pub fn try_find(n:i64)->Result<i64,i32> { value(find(n)) }
pub fn verify(n:i64)->Result<void,i32> { check(find(n)) }
pub fn maybe(n:i64)->Result<i64,i32> { value(maybe_open(n)?) }
pub fn checked(n:i64)->Result<i64,i32> {
    let t=open(n)?;
    value(Option::<Token>::Some(t))
}
pub fn min()->Result<i64,i32> { let p=point()?; Result::<i64,i32>::Ok(p.x) }
pub fn label(ok:bool)->Result<str,i32> { lookup(ok) }
"#;
    let flags = ["--ffi", manifest.to_str().unwrap()];
    b.rust_module("status", src, &flags);
    b.rust_run(
        r#"
mod status;
fn main(){
    let mut state=status::Isolate::default();
    assert_eq!(state.try_find(0).unwrap(),Err(-42));
    assert_eq!(state.try_find(42).unwrap(),Ok(42));
    assert_eq!(state.verify(0).unwrap(),Err(13));
    assert_eq!(state.verify(1).unwrap(),Ok(()));
    assert_eq!(state.maybe(-1).unwrap(),Err(17));
    assert_eq!(state.maybe(0).unwrap(),Err(-42));
    assert_eq!(state.maybe(22).unwrap(),Ok(22));
    assert_eq!(state.checked(-1).unwrap(),Err(17));
    assert!(state.checked(0).unwrap_err().message.contains("T015"));
    assert_eq!(state.checked(7).unwrap(),Ok(7));
    assert_eq!(status::live().unwrap(),0);
    assert_eq!(state.min().unwrap(),Ok(i64::MIN));
    assert_eq!(state.label(false).unwrap(),Err(-9));
    assert_eq!(state.label(true).unwrap(),Ok("ok".to_string()));
}
"#,
        &["status"],
    );
    let rs = b.0.join("bad.rs");
    let flags = [
        "--ffi",
        manifest.to_str().unwrap(),
        "--rust-out",
        rs.to_str().unwrap(),
    ];
    for bad in [
        "import fn find(n:i64)->Option<i64>; pub fn get()->Option<i64>{find(0)}",
        "import fn lookup(ok:bool)->Result<str,u32>;pub fn get()->Result<str,u32>{lookup(true)}",
    ] {
        let out = b.emit(bad, &flags);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("E410"),
            "{out:?}"
        );
    }
    let path = b.0.join("native.h");
    let bad = fs::read_to_string(&path)
        .unwrap()
        .replace("int64_t *out", "int32_t *out");
    fs::write(&path, bad).unwrap();
    let out = b.emit(src, &flags);
    assert!(out.status.success());
    fs::write(b.0.join("app.c"), out.stdout).unwrap();
    let cc = Command::new("cc")
        .current_dir(&b.0)
        .args(["-I.", "-std=c11", "-fsyntax-only", "app.c"])
        .output()
        .unwrap();
    assert!(
        !cc.status.success()
            && String::from_utf8_lossy(&cc.stderr).contains("FFI signature mismatch")
    );
}

#[test]
fn c_slices_convert_collections_and_copy_returned_borrows() {
    let b = Build::new("slices");
    let manifest = b.0.join("bindings.toml");
    fs::write(
        &manifest,
        r#"headers=["slices.h"]
[records.Point]
name="Point"
slice="PointSlice"
fields={x="x",y="y"}
[imports]
sum="weighted_sum"
points="sum_points"
roundtrip="point_slice"
tail="tail_view"
fixed="tail_view"
copy="copy_slice"
invalid="invalid_view"
"#,
    )
    .unwrap();
    fs::write(
        b.0.join("slices.h"),
        r#"
typedef struct { double y; int64_t x; } Point;
TYLE_SLICE(PointSlice, Point);
static PointSlice point_slice(const Point *ps, size_t n) {return (PointSlice){ps,n};}
static double weighted_sum(const double *xs,size_t n,const float *weights,size_t m) {
    if (n!=m) return -1;
    double v=0;
    for(size_t i=0;i<n;i++) v+=xs[i]*weights[i];
    return v;
}
static int64_t sum_points(const Point *ps,size_t n) {
    int64_t sum=0;
    for(size_t i=0;i<n;i++)sum+=ps[i].x+(int64_t)ps[i].y;
    return sum;
}
static TyleI64Slice tail_view(const int64_t *xs,size_t n) {
    return n ? (TyleI64Slice){xs+1,n-1} : (TyleI64Slice){NULL,0};
}
static int32_t copy_slice(const uint64_t *xs,size_t n,TyleU64Slice *out) {
    if(!n) return -1;
    *out=(TyleU64Slice){xs,n};
    return 0;
}
static TyleI64Slice invalid_view(const int64_t *xs,size_t n) {
    return (TyleI64Slice){n==1?NULL:xs,n==1?1:SIZE_MAX};
}
"#,
    )
    .unwrap();
    let src = r#"
struct Point { x:i64, y:f64 }
import fn sum(xs:Vec<f64>,weights:Array<f32,2>)->f64;
import fn points(ps:Vec<Point>)->i64;
import fn roundtrip(ps:Vec<Point>)->Vec<Point>;
pub fn echo_points(ps:Vec<Point>)->Vec<Point>{ roundtrip(ps) }
pub fn map_len(m:Map<i64,str>)->i64 { m.len() }
import fn tail(xs:Vec<i64>)->Vec<i64>;
import fn fixed(xs:Vec<i64>)->Array<i64,2>;
import fn copy(xs:Vec<u64>)->Result<Vec<u64>,i32>;
import fn invalid(xs:Vec<i64>)->Vec<i64>;
pub fn weighted(xs:Vec<f64>,w:Array<f32,2>)->f64 { sum(xs,w) }
pub fn aggregate(ps:Vec<Point>)->i64 { points(ps) }
pub fn skip(xs:Vec<i64>)->Vec<i64> { tail(xs) }
pub fn pair(xs:Vec<i64>)->Array<i64,2> { fixed(xs) }
pub fn echo(xs:Vec<u64>)->Result<Vec<u64>,i32> { copy(xs) }
pub fn bad(xs:Vec<i64>)->Vec<i64> { invalid(xs) }
"#;
    let flags = ["--ffi", manifest.to_str().unwrap()];
    b.rust_module("slices", src, &flags);
    b.rust_run(
        r#"
mod slices;
use slices::types::Point;
fn main(){
    let mut iso=slices::Isolate::default();
    assert_eq!(iso.weighted(vec![6.,10.],[2.,3.]).unwrap(),42.);
    let points=vec![Point{x:40,y:2.},Point{x:2,y:4.}];
    assert_eq!(iso.aggregate(&points[..1]).unwrap(),42);
    assert_eq!(slices::echo_points(&points).unwrap(),points);
    assert_eq!(iso.map_len(&[(1,"ok".to_string())]).unwrap(),1);
    assert_eq!(iso.skip([0,1,2]).unwrap(),[1,2]);
    assert_eq!(iso.skip(vec![]).unwrap(),Vec::<i64>::new());
    assert_eq!(iso.skip(vec![0,i64::MIN,i64::MAX]).unwrap(),[i64::MIN,i64::MAX]);
    assert_eq!(iso.echo(vec![u64::MAX]).unwrap(),Ok(vec![u64::MAX]));
    assert_eq!(iso.echo(vec![]).unwrap(),Err(-1));
    assert!(iso.bad(vec![1]).unwrap_err().message.contains("T015"));
    assert!(iso.bad(vec![1,2]).is_err());
    assert!(iso.pair(vec![1,2]).unwrap_err().message.contains("T015"));
    assert_eq!(iso.pair(vec![0,20,22]).unwrap(),[20,22]);
}
"#,
        &["slices"],
    );
}

#[test]
fn c_slice_buffers_obey_heap_limits_and_release_on_reset() {
    let b = Build::new("slice_budget");
    let run = b.run(
        "fn main()->i64{42}",
        &[],
        Some(
            r#"
#define main script_main
#include "update.c"
#undef main
#include <assert.h>
int main(void) {
    TyIsolate *s=ty_isolate_new();
    assert(s);
    assert(ty_scratch(s,0,sizeof(double))==NULL);
    size_t initial=s->heap.bytes;
    for(int i=0;i<500;i++) {
        void *p=ty_scratch(s,20000,sizeof(double));
        assert(p && (uintptr_t)p % _Alignof(double) == 0);
        assert(s->heap.bytes>=20000*sizeof(double));
        ty_clear_scratch(&s->heap);
        assert(s->heap.bytes==initial && s->heap.scratch==NULL);
    }
    if(!setjmp(s->escape)) {
        ty_scratch(s,2,sizeof(double));
        ty_scratch(s,SIZE_MAX,sizeof(double));
        abort();
    }
    assert(strstr(s->error,"HeapLimit") && s->heap.scratch);
    ty_reset(s);
    assert(!s->heap.scratch && s->heap.bytes==0);
    ty_isolate_drop(s);
    return 0;
}
"#,
        ),
    );
    assert!(run.status.success(), "{run:?}");
}

#[test]
fn c_slice_bindings_reject_mutable_inputs_and_unsafe_deferred_conversions() {
    let b = Build::new("slice_contract");
    let manifest = b.0.join("bindings.toml");
    fs::write(
        &manifest,
        "headers=['native.h']\n[imports]\nwrite='write_values'",
    )
    .unwrap();
    let rs = b.0.join("checks.rs");
    let flags = [
        "--ffi",
        manifest.to_str().unwrap(),
        "--rust-out",
        rs.to_str().unwrap(),
    ];
    for (src, reason) in [
        (
            "import fn write(xs:Vec<i64>); pub fn f(xs:Vec<i64>){defer write(xs);}",
            "deferred C imports",
        ),
        (
            "import fn write(xs:Vec<Vec<i64>>); pub fn f(xs:Vec<Vec<i64>>){write(xs);}",
            "unsupported C binding type",
        ),
    ] {
        let out = b.emit(src, &flags);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
    }
    fs::write(
        b.0.join("native.h"),
        "void write_values(int64_t *p, size_t n);",
    )
    .unwrap();
    let out = b.emit(
        "import fn write(xs:Vec<i64>); pub fn f(xs:Vec<i64>){write(xs);}",
        &flags,
    );
    assert!(out.status.success(), "{out:?}");
    fs::write(b.0.join("app.c"), out.stdout).unwrap();
    let cc = Command::new("cc")
        .current_dir(&b.0)
        .args(["-I.", "-std=c11", "-fsyntax-only", "app.c"])
        .output()
        .unwrap();
    assert!(
        !cc.status.success()
            && String::from_utf8_lossy(&cc.stderr).contains("FFI signature mismatch")
    );
}

#[test]
fn standalone_c_defer_runs_on_exit_and_traps() {
    let b = Build::new("standalone-defer");
    fs::write(
        b.0.join("native.h"),
        "
static int64_t log_value;
static void release_id(int64_t n){ log_value=10*log_value+n; }
static int64_t read_log(void){ return log_value; }
",
    )
    .unwrap();
    let path = b.0.join("ffi.toml");
    fs::write(
        &path,
        "headers=[\"native.h\"]\n[imports]\nrelease=\"release_id\"\nread=\"read_log\"",
    )
    .unwrap();
    let host = "#define main script_main
#include \"update.c\"
#undef main
int main(void){ int status=script_main(); return log_value==321 ? status : 99; }";
    for (body, error) in [
        ("return 0;", ""),
        ("return 1/0;", "DivisionByZero"),
        ("while true {} return 0;", "OutOfFuel"),
    ] {
        let source = format!(
            "import fn release(n:i64); import fn read()->i64;
fn nested()->i64 {{ defer release(2); defer release(3); {body} }}
fn main()->i64 {{ defer release(1); let n=nested(); read()+n }}"
        );
        let out = b.run(
            &source,
            &["--ffi", path.to_str().unwrap(), "--fuel", "100"],
            Some(host),
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if error.is_empty() {
            assert!(out.status.success(), "{stderr}");
            assert_eq!(out.stdout, b"32\n");
        } else {
            assert_eq!(out.status.code(), Some(2), "{stderr}");
            assert!(stderr.contains(error), "{stderr}");
        }
    }
}

#[test]
fn output_to_c_streams_and_rust_host() {
    let b = Build::new("output");
    let out = b.run("fn main()->i64{dbg(40 + 2)}", &[], None);
    assert_eq!(out.stdout, b"42\n");
    assert!(out.stderr.ends_with(b":1:16] 40 + 2 = 42\n"), "{out:?}");
    let out = b.run(include_str!("../../../examples/output.tyl"), &[], None);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, "你好，Tyle!\n".as_bytes());
    assert_eq!(out.stderr, b"status: ok\n");
    let out = b.run(r#"fn main()->i64 {println("a\u0000b");42}"#, &[], None);
    assert_eq!(out.stdout, b"a\0b\n42\n");
    let failed = Command::new(b.0.join("test"))
        .stdout(
            fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("T015 HostError"));
    b.rust_module("log", r#"pub fn send(s:str) { println(s); }"#, &[]);
    let out = b.rust_run(
        r#"
mod log {include!("log.rs");}
struct Sink(String);
impl log::Host for Sink {
    fn println(&mut self, s:&str)->Result<(),String> {
        if s.is_empty(){return Err("closed".into());}
        self.0.push_str(s); Ok(())
    }
}
fn main(){
    let mut sink=Sink(String::new());
    assert!(log::send(&mut sink,"").is_err());
    log::send(&mut sink,"hello").unwrap();
    assert_eq!(sink.0,"hello");
}"#,
        &["log"],
    );
    assert!(out.stdout.is_empty());
}

#[test]
fn shared_field_and_element_addresses() {
    let b = Build::new("project");
    let src = r#"
        struct S{xs:Vec<i64>}
        fn read(p:&i64)->i64{p.*}
        fn main()->i64{
            let mut s=S{xs:[20]};
            let old=s;
            let p=&mut s.xs[0];
            p.*+=1;
            s.xs[0]+=1;
            read(p)+old.xs[0]
        }
    "#;
    let out = b.run(src, &[], None);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"42\n");
}
