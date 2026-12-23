#![cfg(feature = "incremental")]
use tyle_compiler::{Loader, Project, Sources, compile_script};
use tyle_vm::{Frame, Slot, Value, VerifiedModule, Vm};

fn edit(p: &mut Project, source: &str) -> VerifiedModule {
    let m = p.compile_file(source.as_bytes(), true).unwrap();
    let cold = compile_script(source.as_bytes()).unwrap();
    assert_eq!(
        m.to_bytecode().unwrap(),
        cold.to_bytecode().unwrap(),
        "{source}"
    );
    m
}
fn run(m: &VerifiedModule) -> i64 {
    let mut slots = vec![Slot::default(); m.slots_for_depth(32).unwrap()];
    let mut frames = [Frame::default(); 32];
    let Value::I64(n) = Vm::new(m, &mut slots, &mut frames)
        .call("main", &[], 50000)
        .unwrap()
    else {
        panic!()
    };
    n
}
#[test]
fn change_body_signature_and_restore_after_errors() {
    let mut p = Project::incremental();
    p.enable_index();
    let src = "fn leaf(a:i64)->i64{a+1} fn via()->i64{leaf(2)} fn main()->i64{let x=via(); x}";
    let first = edit(&mut p, src);
    assert_eq!(p.incremental_stats().checked, 3);
    let src = src.replace("a+1", "a+400");
    let second = edit(&mut p, &src);
    let stats = p.incremental_stats();
    assert_eq!((stats.checked, stats.reused), (3, 0));
    assert_eq!((run(&first), run(&second)), (3, 402));
    assert_eq!(p.local_at(None, src.rfind('x').unwrap()).unwrap().1, "i64");
    let changed = src
        .replace("a:i64", "a:bool")
        .replace("a+400", "if a{42}else{0}");
    let error = p.compile_file(changed.as_bytes(), true).unwrap_err();
    let cold = compile_script(changed.as_bytes()).unwrap_err();
    assert_eq!((error.code, error.span), (cold.code, cold.span));
    let fixed = changed.replace("leaf(2)", "leaf(true)");
    assert_eq!(run(&edit(&mut p, &fixed)), 42);
    assert_eq!(run(&edit(&mut p, &src)), 402);
    assert_eq!(p.incremental_stats().checked, 3);
    assert_eq!(run(&edit(&mut p, &src)), 402);
    assert_eq!(p.incremental_stats().checked, 3);
}
#[test]
fn type_owners_and_layout_are_not_shared() {
    let mut p = Project::incremental();
    let src = "struct S{x:i64,y:i64}fn read(s:S)->i64{s.x}fn main()->i64{read(S{x:42,y:5})}";
    let a = edit(&mut p, src);
    let b = edit(&mut p, src);
    assert_ne!(a.registry().lookup("S"), b.registry().lookup("S"));
    assert_eq!(p.incremental_stats().reused, 0);
    assert_eq!(run(&b), 42);
    let c = edit(&mut p, &src.replace("x:i64,y:i64", "y:i64,x:i64"));
    assert_eq!(run(&c), 42);
}
#[test]
fn pure_folding_and_effects_are_recomputed() {
    let mut p = Project::incremental();
    let src = "#[pure] fn double(x:i64)->i64{x+x} fn main()->i64{double(21)}";
    edit(&mut p, src);
    let b = edit(&mut p, &src.replace("x+x", "x+1"));
    assert_eq!(run(&b), 22);
    assert_eq!(p.incremental_stats().reused, 0);
    let src = "fn leaf()->i64{42} #[no_suspend] fn main()->i64{leaf()}";
    edit(&mut p, src);
    let bad = src.replace("{42}", "{yield;42}");
    assert_eq!(
        p.compile_file(bad.as_bytes(), true).unwrap_err().code,
        "E234"
    );
    edit(&mut p, src);
}
struct Files(i64);
impl Loader for Files {
    fn resolve(&mut self, _: &str, s: &str) -> Result<String, String> {
        Ok(s.to_owned())
    }
    fn load(&mut self, p: &str) -> Result<Sources, String> {
        let code = if p == "local" {
            r#"import "local/util";fn main()->i64{util::answer()}"#.into()
        } else {
            format!("pub fn answer()->i64{{{}}}", self.0)
        };
        Ok(vec![(format!("{p}/main.tyl"), code.into_bytes())])
    }
}
#[test]
fn package_edit_reuses_callers() {
    let mut p = Project::incremental();
    for n in [1, 42] {
        let m = p.compile("local", &mut Files(n), true).unwrap();
        assert_eq!(run(&m), n);
        let cold = Project::default()
            .compile("local", &mut Files(n), true)
            .unwrap();
        assert_eq!(m.to_bytecode().unwrap(), cold.to_bytecode().unwrap());
    }
    assert_eq!(p.incremental_stats().reused, 1);
    let ir = p.compile_ir("local", &mut Files(43), true).unwrap();
    assert_eq!(run(&VerifiedModule::from_ir(ir)), 43);
    assert_eq!(p.incremental_stats().reused, 1);
}

#[test]
fn recursive_calls_and_ir_only_edits() {
    let mut p = Project::incremental();
    let src = "fn even(n:i64)->bool{if n==0{true}else{odd(n-1)}} fn odd(n:i64)->bool{if n==0{false}else{even(n-1)}} fn main()->i64{if even(8){42}else{0}}";
    p.compile_file_ir(src.as_bytes(), true).unwrap();
    let changed = src.replace("even(8)", "even(9)");
    assert_eq!(run(&edit(&mut p, &changed)), 0);
    assert_eq!(p.incremental_stats().reused, 0);
    assert_eq!(run(&edit(&mut p, src)), 42);
}

#[test]
fn shifted_examples_match_fresh_modules() {
    let mut count = 0;
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|s| s != "tyl") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        if compile_script(src.as_bytes()).is_err() {
            continue;
        }
        let mut p = Project::incremental();
        p.enable_index();
        edit(&mut p, &src);
        edit(&mut p, &format!("// shifted 位置\n{src}"));
        count += 1;
    }
    assert!(count >= 2);
}

#[test]
fn changing_a_validator_retargets_unchanged_callers() {
    let mut p = Project::incremental();
    let src = r#"#[validate(positive)]
    struct Item { x:i64 }
    #[pure] fn positive(v:Item)->bool{0<v.x}
    #[pure] fn negative(v:Item)->bool{v.x<0}
    fn main()->bool{schema::validate(Item{x:1}).is_ok()}"#;
    let (declarations, entry) = src.split_once("fn main").unwrap();
    let main = format!("fn main{entry}");
    graph(&mut p, &[declarations, &main]);
    graph(
        &mut p,
        &[
            &declarations.replace("validate(positive)", "validate(negative)"),
            &main,
        ],
    );
    assert!(p.incremental_stats().checked >= 3);
}

struct Group<'a>(&'a [&'a str]);
impl Loader for Group<'_> {
    fn resolve(&mut self, _: &str, _: &str) -> Result<String, String> {
        unreachable!()
    }
    fn load(&mut self, _: &str) -> Result<Sources, String> {
        Ok(self
            .0
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("f{i}.tyl"), s.as_bytes().to_vec()))
            .collect())
    }
}
fn graph(p: &mut Project, s: &[&str]) -> VerifiedModule {
    let m = p.compile("local", &mut Group(s), true).unwrap();
    let fresh = Project::default()
        .compile("local", &mut Group(s), true)
        .unwrap();
    assert_eq!(m.to_bytecode().unwrap(), fresh.to_bytecode().unwrap());
    m
}
#[test]
fn edits_recheck_the_entire_package() {
    let mut p = Project::incremental();
    p.enable_index();
    let mut files = [
        "fn f(x:i64=1)->i64{x} fn sibling()->bool{true}",
        "fn main()->i64{let value=f(1);value} fn other()->i64{9}",
        "fn independent()->bool{false}",
    ];
    assert_eq!(run(&graph(&mut p, &files)), 1);
    files[0] = "fn f(x:i64=1)->i64{x+41} fn sibling()->bool{true}";
    assert_eq!(run(&graph(&mut p, &files)), 42);
    assert_eq!(p.incremental_stats().checked, 5);
    assert_eq!(p.incremental_stats().reused, 0);
    files[0] = "fn f(x:i64=2)->i64{x+41} fn sibling()->bool{true}";
    assert_eq!(run(&graph(&mut p, &files)), 42);
    assert_eq!(p.incremental_stats().reused, 0);
    files[0] = "fn f(x:bool)->i64{0} fn sibling()->bool{true}";
    let err = p.compile("local", &mut Group(&files), true).unwrap_err();
    let cold = Project::default()
        .compile("local", &mut Group(&files), true)
        .unwrap_err();
    assert_eq!((err.code, err.span), (cold.code, cold.span));
    files[1] = "fn main()->i64{f(false)} fn other()->i64{9}";
    assert_eq!(run(&graph(&mut p, &files)), 0);
}

#[test]
fn cross_file_fold_and_named_types_are_fresh() {
    let mut p = Project::incremental();
    let mut files = [
        "struct S{x:i64} #[pure] fn double(x:i64)->i64{x+x}",
        "fn read(s:S)->i64{s.x} fn main()->i64{read(S{x:double(21)})}",
    ];
    let a = graph(&mut p, &files);
    files[0] = "struct S{x:i64} #[pure] fn double(x:i64)->i64{x+1}";
    let b = graph(&mut p, &files);
    assert_eq!(p.incremental_stats().reused, 0);
    assert_ne!(a.registry().lookup("S"), b.registry().lookup("S"));
    assert_eq!((run(&a), run(&b)), (42, 22));
}

#[test]
fn defaults_keep_their_cross_file_source_locations() {
    let mut p = Project::incremental();
    let mut files = [
        "fn f(x:i64=1)->i64{x}",
        "fn main()->i64{f()} fn sibling()->bool{true}",
    ];
    assert_eq!(run(&graph(&mut p, &files)), 1);
    files[0] = "// move default\nfn f(x:i64=1)->i64{x+41}";
    assert_eq!(run(&graph(&mut p, &files)), 42);
    files[0] = "fn f(x:i64=2)->i64{x+41}";
    assert_eq!(run(&graph(&mut p, &files)), 43);
}

// The root's two files are separated by the recursive load of lib.
struct Packages<'a> {
    api: &'a str,
    private: &'a str,
    root: &'a str,
}
impl Loader for Packages<'_> {
    fn resolve(&mut self, _: &str, s: &str) -> Result<String, String> {
        Ok(s.into())
    }
    fn load(&mut self, id: &str) -> Result<Sources, String> {
        let files = match id {
            "local" => [
                ("a.tyl", self.root),
                (
                    "b.tyl",
                    r#"import "local/other";fn sibling()->i64{other::n()}"#,
                ),
            ],
            "local/lib" => [("lib/a.tyl", self.api), ("lib/b.tyl", self.private)],
            "local/other" => [
                ("other/a.tyl", "pub fn n()->i64{2}"),
                ("other/b.tyl", "fn hidden(){}"),
            ],
            _ => return Err(id.into()),
        };
        Ok(files
            .into_iter()
            .map(|(name, src)| (name.into(), src.as_bytes().to_vec()))
            .collect())
    }
}
fn compare(p: &mut Project, files: &mut Packages, expected: i64, counts: (usize, usize)) {
    let m = p.compile("local", files, true).unwrap();
    let fresh = Project::default().compile("local", files, true).unwrap();
    assert_eq!(m.to_bytecode().unwrap(), fresh.to_bytecode().unwrap());
    assert_eq!(run(&m), expected);
    let s = p.incremental_stats();
    assert_eq!((s.checked, s.reused), counts);
}
#[test]
fn package_boundaries_follow_exports_and_imports() {
    let mut files = Packages {
        api: "pub fn value(x:i64)->i64{inner(x)}",
        private: "fn inner(x:i64)->i64{x}",
        root: r#"import "local/lib";fn main()->i64{lib::value(40)+sibling()}"#,
    };
    let mut p = Project::incremental();
    p.enable_index();
    compare(&mut p, &mut files, 42, (6, 0));
    compare(&mut p, &mut files, 42, (0, 6));
    files.private = "fn inner(x:i64)->i64{x+1}";
    compare(&mut p, &mut files, 43, (2, 4));
    assert_eq!(p.syntax_cache_hits(), 5);
    files.private = "fn inner(y:i64)->i64{y+2}";
    compare(&mut p, &mut files, 44, (2, 4));
    files.api = "pub fn value(y:i64)->i64{inner(y)}";
    compare(&mut p, &mut files, 44, (4, 2));
    files.api = "pub fn value(y:bool)->i64{inner(0)}";
    let bad = p.compile("local", &mut files, true).unwrap_err();
    let cold = Project::default()
        .compile("local", &mut files, true)
        .unwrap_err();
    assert_eq!((bad.code, bad.span), (cold.code, cold.span));
    files.root = r#"import "local/lib";fn main()->i64{lib::value(true)+sibling()}"#;
    compare(&mut p, &mut files, 4, (2, 4));
}

#[test]
fn prelude_is_an_implicit_dependency_and_pure_values_are_refolded() {
    let mut p = Project::incremental();
    let mut files = Packages {
        api: "#[pure] pub fn value(x:i64)->i64{x+2}",
        private: "fn unused(){}",
        root: "fn main()->i64{value(40)}",
    };
    let compile = |p: &mut Project, files: &mut Packages| {
        p.compile_with_prelude("local", files, true, "local/lib")
    };
    let first = compile(&mut p, &mut files).unwrap();
    files.api = "#[pure] pub fn value(x:i64)->i64{x+3}";
    let second = compile(&mut p, &mut files).unwrap();
    assert_eq!(p.incremental_stats().reused, 4);
    assert_eq!((run(&first), run(&second)), (42, 43));
    let fresh = compile(&mut Project::default(), &mut files).unwrap();
    assert_eq!(second.to_bytecode().unwrap(), fresh.to_bytecode().unwrap());
    files.api = "#[pure] pub fn value(x:bool)->i64{0}";
    let bad = compile(&mut p, &mut files).unwrap_err();
    let cold = compile(&mut Project::default(), &mut files).unwrap_err();
    assert_eq!((bad.code, bad.span), (cold.code, cold.span));
}

#[test]
fn cached_callers_follow_changes_in_reference_retention() {
    use tyle_vm::{Native, Op};
    let mut p = Project::incremental();
    let mut files = Packages {
        api: "pub fn value(x:&mut i64)->i64{x.*}",
        private: "import fn keep(p:&mut i64);",
        root: r#"import "local/lib";fn main()->i64{let mut n=42;lib::value(&mut n)}"#,
    };
    let simple = files.api;
    for (api, escapes) in [
        (simple, false),
        ("pub fn value(x:&mut i64)->i64{keep(x);x.*}", true),
        (simple, false),
    ] {
        files.api = api;
        let m = p.compile("local", &mut files, true).unwrap();
        let fresh = Project::default()
            .compile("local", &mut files, true)
            .unwrap();
        assert_eq!(m.to_bytecode().unwrap(), fresh.to_bytecode().unwrap());
        let allocated = m
            .function("main")
            .unwrap()
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _)));
        assert_eq!(allocated, escapes);
        if escapes {
            assert_eq!(p.incremental_stats().reused, 4);
        }
    }
}
