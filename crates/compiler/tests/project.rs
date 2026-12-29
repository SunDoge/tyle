use std::collections::BTreeMap;
use tyle_compiler::{Loader, Project};
use tyle_vm::*;

#[derive(Default)]
struct Files(BTreeMap<String, Vec<(String, Vec<u8>)>>);
impl Files {
    fn add(&mut self, package: &str, name: &str, source: &str) {
        self.0
            .entry(package.into())
            .or_default()
            .push((format!("{package}/{name}.tyl"), source.as_bytes().into()));
    }
}
impl Loader for Files {
    fn host_types(&self, id: &str) -> bool {
        id == "host/core"
    }
    fn load(&mut self, id: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.0
            .remove(id)
            .ok_or_else(|| format!("missing package {id}"))
    }
    fn resolve(&mut self, _: &str, specifier: &str) -> Result<String, String> {
        Ok(match specifier {
            "vfs:fixture with space" => "local/window",
            _ => specifier,
        }
        .to_owned())
    }
}
#[test]
fn identity_transitive_imports_and_per_file_aliases() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "vfs:fixture\u0020with space" as ui; fn main()->i64{ui::scale(width())}"#,
    );
    files.add(
        "local",
        "helper",
        "import \"local/base\" as ui; fn width()->ui::Size{ui::Size{value:21}}",
    );
    files.add(
        "local/window",
        "lib",
        "import \"local/base\"; pub fn scale(size:base::Size)->i64{twice(size.value)}",
    );
    files.add("local/window", "helper", "fn twice(x:i64)->i64{x*2}");
    files.add("local/base", "lib", "pub struct Size{pub value:i64}");
    let mut project = Project::default();
    let module = project.compile("local", &mut files, true).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
}
#[test]
fn module_import_requires_a_literal_and_a_valid_binding() {
    for statement in [
        r#"import "local/${"lib"}" as lib;"#,
        r#"import "" as lib;"#,
        r#"import "local/\u0000lib" as lib;"#,
        r#"import "local/lib" as fn;"#,
        r#"import "local/my-lib";"#,
        r#"import "local/fn";"#,
        r#"import "vfs:fixture with space";"#,
    ] {
        let mut files = Files::default();
        files.add("local", "main", statement);
        files.add("local/lib", "lib", "pub fn answer()->i64{42}");
        let err = Project::default()
            .compile("local", &mut files, false)
            .expect_err(statement);
        assert_eq!(err.code, "E250", "{statement}: {err:?}");
        assert!(files.0.contains_key("local/lib"), "{statement}");
    }
}
#[test]
fn default_package_bindings_can_be_disambiguated_with_as() {
    let compile = |second: &str| {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            &format!(
                r#"import "local/one/lib"; {second} fn main()->i64{{lib::value()+other::value()}}"#
            ),
        );
        files.add("local/one/lib", "lib", "pub fn value()->i64{20}");
        files.add("local/two/lib", "lib", "pub fn value()->i64{22}");
        Project::default().compile("local", &mut files, true)
    };
    let err = compile(r#"import "local/two/lib";"#).expect_err("duplicate name");
    assert_eq!(err.code, "E250");
    assert!(err.message.contains("use as"), "{err:?}");
    let module = compile(r#"import "local/two/lib" as other;"#).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
}
#[test]
fn invalid_projects() {
    for (root, lib) in [
        (r#"use "local/lib" as lib; fn main()->i64{0}"#, ""),
        ("use local::lib; fn main()->i64{0}", ""),
        (
            "import \"local/lib\"; fn main()->i64{lib::hidden()}",
            "fn hidden()->i64{1}",
        ),
        (
            "import \"local/lib\"; fn main()->i64{0}",
            "import \"local\";",
        ),
        (
            "import \"local/lib\"; fn main()->i64{0}",
            "struct S{} pub fn leak()->S{S{}}",
        ),
        (
            "import \"local/lib\"; fn main()->i64{lib::S{x:1}.x}",
            "pub struct S{x:i64}",
        ),
        (
            "import \"local/lib\"; fn main()->i64{lib::get_value()}",
            "pub fn get_value()->i64{main()}",
        ),
        (
            "import \"local/lib\"; import \"local/lib\"; fn main()->i64{0}",
            "",
        ),
        ("import \"local/lib\"; fn lib(){} fn main()->i64{0}", ""),
    ] {
        let mut files = Files::default();
        files.add("local", "main", root);
        files.add("local/lib", "lib", lib);
        assert!(
            Project::default()
                .compile("local", &mut files, true)
                .is_err(),
            "{root} {lib}"
        );
    }
}
#[test]
fn diagnostic_spans_are_byte_offsets_in_original_file() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        "import \"local/lib\"; fn main()->i64{lib::answer()}",
    );
    let src = "// 🦀\npub fn answer()->i64{missing}";
    files.add("local/lib", "answer", src);
    let mut p = Project::default();
    let e = p.compile("local", &mut files, true).unwrap_err();
    let (file, bytes, span) = p.locate(e.span).unwrap();
    assert_eq!(file, "local/lib/answer.tyl");
    assert_eq!(&bytes[span.start..span.end], b"missing");
}

#[test]
fn cached_imports_recheck_dependencies_and_relocate_diagnostics() {
    let library = r#"import "local/value"; pub fn answer()->i64{value::get()}"#;
    let files = |main: &str, value: &str| {
        let mut files = Files::default();
        files.add("local", "main", main);
        files.add("local/lib", "lib", library);
        files.add("local/value", "value", value);
        files
    };
    let main = r#"import "local/lib"; fn main()->i64{lib::answer()}"#;
    let value = "pub fn get()->i64{42}";
    let mut project = Project::with_syntax_cache();
    project
        .compile("local", &mut files(main, value), true)
        .unwrap();
    assert_eq!(project.syntax_cache_hits(), 0);
    let edited = format!("// shift the spans of every imported file\n{main}");
    project
        .compile("local", &mut files(&edited, value), true)
        .unwrap();
    assert_eq!(project.syntax_cache_hits(), 2);
    let changed = "pub fn get()->bool{true}";
    let err = project
        .compile("local", &mut files(&edited, changed), true)
        .unwrap_err();
    let actual = project.locate(err.span).unwrap();
    assert_eq!(project.syntax_cache_hits(), 1);
    let mut fresh = Project::default();
    let expected = fresh
        .compile("local", &mut files(&edited, changed), true)
        .unwrap_err();
    assert_eq!(err.code, expected.code);
    assert_eq!(actual, fresh.locate(expected.span).unwrap());
    assert_eq!(actual.0, "local/lib/lib.tyl");
}

#[test]
fn public_methods_can_use_private_state_but_cannot_expose_private_types() {
    let lib = "struct Inner{v:i64} pub struct S{inner:Inner}
        pub fn make()->S{S{inner:Inner{v:17}}}
        impl S{pub fn read(self)->i64{self.inner.v} fn secret(self)->i64{1}}";
    for (code, source, ok) in [
        ("lib::make().read()", lib.to_string(), true),
        ("lib::make().secret()", lib.to_string(), false),
        ("lib::make().inner.v", lib.to_string(), false),
        (
            "1",
            lib.replace(
                "pub fn read(self)->i64{self.inner.v}",
                "pub fn read(self)->Inner{self.inner}",
            ),
            false,
        ),
    ] {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            &format!("import \"local/lib\";fn main()->i64{{{code}}}"),
        );
        files.add("local/lib", "lib", &source);
        let result = Project::default().compile("local", &mut files, true);
        assert_eq!(result.is_ok(), ok, "{result:?}");
    }
}
#[test]
fn libraries_do_not_grant_imports_and_aliases_stay_local() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        "import \"local/lib\"; pub fn run()->i64{lib::answer()}",
    );
    files.add(
        "local/lib",
        "lib",
        r#"import fn external()->i64; import "local/helper";
pub fn answer()->i64{external()+helper::offset()}"#,
    );
    files.add("local/helper", "helper", "pub fn offset()->i64{1}");
    let module = Project::default()
        .compile("local", &mut files, false)
        .unwrap();
    assert_eq!(
        Runtime::default().check_links(&module).unwrap_err().trap,
        Trap::PermissionDenied
    );
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        "import \"local/lib\"; fn main()->i64{answer()}",
    );
    files.add("local", "helper", "fn answer()->i64{lib::value()}");
    files.add("local/lib", "lib", "pub fn value()->i64{1}");
    assert!(
        Project::default()
            .compile("local", &mut files, true)
            .is_err()
    );
}

#[test]
fn constant_visibility() {
    for (decl, ok) in [
        ("pub const VALUE:i64=41;", true),
        ("const VALUE=41;", false),
    ] {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            "import \"local/lib\"; const N=lib::VALUE+1;fn main()->i64{N}",
        );
        files.add("local/lib", "lib", decl);
        let result = Project::default().compile("local", &mut files, true);
        if ok {
            let module = result.unwrap();
            let mut slots = [Slot::default(); 16];
            let mut frames = [Frame::default(); 2];
            assert_eq!(
                Vm::new(&module, &mut slots, &mut frames).call("main", &[], 10),
                Ok(Value::I64(42))
            );
        } else {
            assert!(result.is_err());
        }
    }
}

#[test]
fn a_host_prelude_shares_identity_with_imported_packages() {
    let mut files = Files::default();
    files.add(
        "entry",
        "main",
        "import \"local/rules\"; fn main()->i64{let n:Input = rules::make(); n.value}",
    );
    files.add(
        "local/rules",
        "lib",
        "import \"sdk\"; pub fn make()->sdk::Input { sdk::Input{value:42} }",
    );
    files.add("sdk", "prelude", "pub struct Input{pub value:i64}");
    let mut project = Project::default();
    let module = project
        .compile_with_prelude("entry", &mut files, true, "sdk")
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));

    let mut files = Files::default();
    files.add("entry", "main", "fn main()->i64{ hidden() }");
    files.add("sdk", "prelude", "fn hidden()->i64{42}");
    assert!(
        project
            .compile_with_prelude("entry", &mut files, true, "sdk")
            .is_err()
    );
}

#[test]
fn imported_size_aliases_follow_project_target() {
    use tyle_compiler::{Target, Width};
    let mut project = Project::with_syntax_cache();
    for (pointer, hits) in [(Width::W64, 0), (Width::W64, 1), (Width::W32, 0)] {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            r#"import "local/lib"; fn main()->usize{lib::get()}"#,
        );
        files.add("local/lib", "lib", "pub fn get()->usize{1usize}");
        project.set_target(Target { pointer });
        let m = project.compile("local", &mut files, true).unwrap();
        assert_eq!(project.syntax_cache_hits(), hits);
        assert_eq!(
            m.functions()
                .iter()
                .find(|f| &*f.name == "main")
                .unwrap()
                .result,
            pointer.unsigned()
        );
    }
}

#[test]
fn independent_packages_use_signatures_and_layouts() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/lib"; fn main()->i64{lib::twice(lib::Num{n:21})}"#,
    );
    files.add(
        "local/lib",
        "num",
        "pub struct Num {pub n:i64} pub fn twice(x:Num)->i64{x.n*2}",
    );
    let mut project = Project::default();
    let arena = bumpalo::Bump::new();
    let plan = tyle_compiler::PackagePlan::load(&mut project, &arena, "local", &mut files)
        .unwrap()
        .unwrap();
    assert_eq!(plan.packages["local"].dependencies().len(), 1);
    assert_eq!(plan.packages["local"].external_functions().count(), 1);
    for id in ["local/lib", "local"] {
        plan.compile(id).unwrap();
    }
}

#[test]
fn package_cache_depends_on_referenced_api_and_transitive_layout() {
    fn inputs(implementation: &str, fields: &str, unused: &str) -> BTreeMap<String, Vec<u8>> {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            r#"import "local/adapter"; fn main()->i64{adapter::make().n}"#,
        );
        files.add(
            "local/adapter",
            "api",
            r#"import "local/data"; pub fn make()->data::Num{data::make()}"#,
        );
        files.add(
            "local/data",
            "api",
            &format!(
                "pub struct Num {{ {fields} }} pub fn make()->Num{{{implementation}}} {unused}"
            ),
        );
        let mut project = Project::default();
        let arena = bumpalo::Bump::new();
        let plan = tyle_compiler::PackagePlan::load(&mut project, &arena, "local", &mut files)
            .unwrap()
            .unwrap();
        plan.packages
            .iter()
            .map(|(id, unit)| {
                plan.compile(id).unwrap();
                (id.clone(), unit.cache_input())
            })
            .collect()
    }
    let a = inputs("Num{n:42}", "pub n:i64", "");
    let b = inputs("Num{n:1000}", "pub n:i64", "pub fn unused()->i64{3}");
    assert_ne!(a["local/data"], b["local/data"]);
    for id in ["local", "local/adapter"] {
        assert_eq!(a[id], b[id]);
    }
    let c = inputs("Num{n:42,x:true}", "pub n:i64,x:bool", "");
    for id in ["local", "local/adapter", "local/data"] {
        assert_ne!(a[id], c[id]);
    }
}

#[test]
fn package_checks_preserve_field_access_and_parameter_types() {
    for (body, expected) in [
        ("lib::get(true).n", "E251"),
        ("lib::get(1).n", "E202"),
        ("lib::read(.{n:1})", "E251"),
    ] {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            &format!(r#"import "local/lib"; fn main()->i64{{{body}}}"#),
        );
        files.add(
            "local/lib",
            "lib",
            "pub struct Num {n:i64} pub fn get(ok:bool)->Num{Num{n:42}} pub fn read(v:Num)->i64{v.n}",
        );
        let mut project = Project::default();
        let arena = bumpalo::Bump::new();
        let plan = tyle_compiler::PackagePlan::load(&mut project, &arena, "local", &mut files)
            .unwrap()
            .unwrap();
        assert_eq!(plan.compile("local").unwrap_err().code, expected);
    }
}

#[test]
fn update_cannot_copy_private_fields_across_packages() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/lib";fn main()->i64{let p=lib::make();let q=lib::Data{n:2,..p};q.n}"#,
    );
    files.add(
        "local/lib",
        "data",
        "pub struct Data{pub n:i64,secret:i64} pub fn make()->Data{Data{n:1,secret:42}}",
    );
    let err = Project::default()
        .compile("local", &mut files, true)
        .unwrap_err();
    assert_eq!(err.code, "E251");
    assert!(err.message.contains("secret"), "{err}");
}

#[test]
fn imported_defaults_and_derived_eq() {
    let mut files = Files::default();
    files.add(
        "app",
        "main",
        r#"import "ui"; fn main()->bool{ui::Prefs{}==ui::prefs()}"#,
    );
    files.add("ui","lib","#[derive(Eq)] pub struct Prefs{pub size:i64=16} pub fn prefs(size:i64=16)->Prefs{Prefs{size}}");
    let module = Project::default().compile("app", &mut files, true).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    assert_eq!(
        Vm::new(&module, &mut slots, &mut [Frame::default(); 8]).call("main", &[], 500),
        Ok(Value::Bool(true))
    );
}

#[test]
fn inferred_structs_and_parameter_defaults_cross_packages() {
    let mut files = Files::default();
    files.add(
        "app",
        "main",
        r#"import "ui";fn main()->i64{ui::size()+ui::size(.{x:22})}"#,
    );
    files.add(
        "ui",
        "lib",
        "pub struct Size{pub x:i64=1} pub fn size(s:Size=.{x:20})->i64{s.x}",
    );
    let mut project = Project::default();
    let arena = bumpalo::Bump::new();
    let plan =
        tyle_compiler::PackagePlan::load(&mut project, &arena, "app", &mut Files(files.0.clone()))
            .unwrap()
            .unwrap();
    plan.compile("app").unwrap();
    let module = Project::default().compile("app", &mut files, true).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    assert_eq!(
        Vm::new(&module, &mut slots, &mut [Frame::default(); 8]).call("main", &[], 500),
        Ok(Value::I64(42))
    );
}

#[test]
fn indexed_project_reuses_unchanged_siblings_but_rechecks_bindings() {
    let mut p = Project::with_syntax_cache();
    p.enable_index();
    let src = "fn entry(){let n=value();let _=n;}";
    for (ty, literal, hits) in [("i64", "1", 0), ("bool", "true", 1), ("bool", "true", 2)] {
        let mut files = Files::default();
        files.add("local", "a", &format!("fn value()->{ty}{{{literal}}}"));
        files.add("local", "b", src);
        p.compile("local", &mut files, false).unwrap();
        assert_eq!(p.syntax_cache_hits(), hits);
        let (decl, name) = p
            .local_at(Some("local/b.tyl"), src.rfind('n').unwrap())
            .unwrap();
        assert_eq!(name, ty);
        assert_eq!(decl.start, src.find("n=").unwrap());
    }
}

#[test]
fn incremental_tokens_match_fresh_compilation_after_errors_and_interpolation() {
    let mut project = Project::with_syntax_cache();
    let prefix = r#"fn label(n:usize)->str { "n=${n} ; }" } // comment
"#;
    for (i, tail) in [
        "fn f()->i64{1}",
        "fn f()->i64{let x=2;@}",
        "fn f()->i64{let x=2;x}",
        "fn f()->i64{let x=2;false}",
        "fn f()->i64{3}",
    ]
    .iter()
    .enumerate()
    {
        let src = format!("{prefix}{tail}");
        let actual = project.compile_file(src.as_bytes(), false);
        assert_eq!(project.reused_tokens() > 0, i > 0);
        match (actual, tyle_compiler::compile(src.as_bytes())) {
            (Ok(a), Ok(b)) => assert_eq!(
                format!("{:?}", a.functions()),
                format!("{:?}", b.functions())
            ),
            (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string()),
            _ => panic!("incremental mismatch"),
        }
    }
    project.set_target(tyle_compiler::Target {
        pointer: tyle_compiler::Width::W32,
    });
    let m = project.compile_file(prefix.as_bytes(), false).unwrap();
    assert_eq!(m.functions()[0].regs[0], Type::U32);
    assert_eq!(project.reused_tokens(), 0);
}

#[test]
fn imported_methods_obey_package_visibility_even_when_deferred() {
    for call in ["w.close();", "defer w.close();"] {
        for visibility in ["pub ", ""] {
            let mut files = Files::default();
            files.add(
                "local",
                "main",
                &format!(r#"import "local/ui";fn f(w:ui::Window){{{call}}}"#),
            );
            files.add(
                "local/ui",
                "lib",
                &format!("pub opaque Window;impl Window{{{visibility}import fn close(self);}}"),
            );
            let result = Project::default().compile("local", &mut files, false);
            if visibility.is_empty() {
                assert_eq!(result.unwrap_err().code, "E251");
            } else {
                result.unwrap();
            }
        }
    }
}

#[test]
fn receiver_index_filters_foreign_methods_and_preserves_source_locations() {
    let mut files = Files::default();
    let source = r#"import "local/ui";fn f(w:ui::Window){w.close();}"#;
    files.add("local", "main", source);
    files.add(
        "local/ui",
        "lib",
        "pub opaque Window;impl Window{pub import fn close(self);import fn private(self);}",
    );
    let mut project = Project::default();
    project.enable_index();
    project.compile("local", &mut files, false).unwrap();
    let methods = project
        .receiver_methods(Some("local/main.tyl"), source.find("w.close").unwrap())
        .unwrap();
    assert_eq!(methods.len(), 1);
    assert_eq!(methods[0].0, "close");
    let (file, bytes, span) = project.locate(methods[0].1).unwrap();
    assert_eq!(file, "local/ui/lib.tyl");
    assert_eq!(&bytes[span.start..span.end], b"close");
}

#[test]
fn pipeline_keeps_imported_function_in_shaken_bundle() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/helper" as h; fn main()->i64{21 |> h::twice()}"#,
    );
    files.add("local/helper", "math", "pub fn twice(n:i64)->i64{n*2}");
    let mut project = Project::default();
    let bundle = tyle_compiler::bundle::Bundle::project_with_entries(
        &mut project,
        "local",
        &mut files,
        Some(&[]),
    )
    .unwrap();
    let module = bundle.compile(&mut Project::default(), true).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
}

#[test]
fn imported_script_function_mutates_only_its_copy() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/lib"; fn main()->i64{let x=20; lib::inc(x)+x+1}"#,
    );
    files.add("local/lib", "lib", "pub fn inc(mut x:i64)->i64{x+=1;x}");
    let module = Project::default()
        .compile("local", &mut files, true)
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 500), Ok(Value::I64(42)));
}

#[test]
fn reference_permissions_cross_package_boundaries() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/edit"; fn main()->i64{let mut x=41;edit::bump(&mut x);edit::read(&x)}"#,
    );
    files.add(
        "local/edit",
        "lib",
        "pub fn bump(n:&mut i64){n.*+=1;} pub fn read(n:&i64)->i64{n.*}",
    );
    let arena = bumpalo::Bump::new();
    let mut project = Project::default();
    let plan = tyle_compiler::PackagePlan::load(
        &mut project,
        &arena,
        "local",
        &mut Files(files.0.clone()),
    )
    .unwrap()
    .unwrap();
    plan.compile("local/edit").unwrap();
    plan.compile("local").unwrap();
    let module = Project::default()
        .compile("local", &mut files, true)
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    assert_eq!(
        Vm::new(&module, &mut slots, &mut frames).call("main", &[], 500),
        Ok(Value::I64(42))
    );
}

#[test]
fn entry_function_does_not_reserve_locals_in_sdk_or_dependencies() {
    for prelude in [true, false] {
        let mut files = Files::default();
        let entry = if prelude {
            "fn flag()->i64{40} fn main()->i64{flag()+strip()}"
        } else {
            r#"import "sdk"; fn flag()->i64{40} fn main()->i64{flag()+sdk::strip()}"#
        };
        files.add("entry", "main", entry);
        let sdk = "pub fn strip()->i64{let flag=2;flag}";
        files.add("sdk", "sdk", sdk);
        let mut p = Project::default();
        p.enable_index();
        let m = if prelude {
            p.compile_with_prelude("entry", &mut files, true, "sdk")
        } else {
            p.compile("entry", &mut files, true)
        }
        .unwrap();
        let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
        let mut frames = [Frame::default(); 8];
        assert_eq!(
            Vm::new(&m, &mut slots, &mut frames).call("main", &[], 1000),
            Ok(Value::I64(42))
        );
        assert_eq!(
            p.local_at(Some("sdk/sdk.tyl"), sdk.rfind("flag").unwrap())
                .unwrap()
                .1,
            "i64"
        );
    }
}

#[test]
fn sdk_locals_keep_lexical_scope_when_entry_defines_a_function() {
    let compile = |sdk: &str| {
        let mut files = Files::default();
        files.add(
            "entry",
            "main",
            "fn flag()->i64{40} fn main()->i64{flag()+strip()}",
        );
        files.add("sdk", "sdk", sdk);
        Project::default().compile_with_prelude("entry", &mut files, true, "sdk")
    };
    let m = compile(
        "struct Options{flag:i64}
        fn read(flag:i64)->i64{Options{flag}.flag}
        pub fn strip()->i64{let mut flag=1;let p=&mut flag;p.*+=1;read(flag:flag)}",
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut frames).call("main", &[], 1000),
        Ok(Value::I64(42))
    );
    for body in ["flag()", "if false {let flag=1;} flag()", "let f=flag;f()"] {
        let e = compile(&format!("pub fn strip()->i64{{{body}}}")).unwrap_err();
        assert_eq!(e.code, "E251", "{body} {e:?}");
        assert!(!e.message.contains('$'));
    }
}

#[test]
fn dbg_preserves_package_file_and_original_expression() {
    use std::sync::{Arc, Mutex};
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/lib"; fn main()->i64{lib::answer()}"#,
    );
    files.add(
        "local/lib",
        "math",
        "fn n()->i64{41}\npub fn answer()->i64{dbg(n() + 1)}",
    );
    let module = Project::default()
        .compile("local", &mut files, true)
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let log = Arc::new(Mutex::new(Vec::new()));
    vm.runtime
        .grant_output(module.registry(), OutputStream::Stderr, log.clone());
    assert_eq!(vm.call("main", &[], 5000), Ok(Value::I64(42)));
    assert_eq!(
        *log.lock().unwrap(),
        b"[local/lib/math.tyl:2:22] n() + 1 = 42\n"
    );
}

#[test]
fn package_qualified_generic_type_expressions() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "model"; fn main()->i64{
        let p:model::Pair<i64>=model::Pair::<i64>{first:40,second:2};
        p.first+p.second
    }"#,
    );
    files.add(
        "model",
        "lib",
        "pub struct Pair<T>{pub first:T,pub second:T}",
    );
    let module = Project::default()
        .compile("local", &mut files, true)
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    assert_eq!(
        Vm::new(&module, &mut slots, &mut frames).call("main", &[], 500),
        Ok(Value::I64(42))
    );
}

#[test]
fn explicit_host_types_keep_abi_names_without_becoming_globals() {
    for ty in ["core::Context", "Context"] {
        let mut files = Files::default();
        files.add(
            "host/core",
            "types",
            "pub struct Context { pub value: i64 }",
        );
        files.add(
            "local",
            "main",
            &format!(r#"import "host/core"; pub fn run(ctx: {ty}) -> i64 {{ ctx.value }}"#),
        );
        let mut project = Project::default();
        let result = project.compile("local", &mut files, false);
        if ty == "Context" {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().registry().lookup("Context").is_some());
        }
    }
}

#[test]
fn selected_imports_support_aliases_types_and_shaken_bundles() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "local/helper"::{Size, twice as scale, unused,};
        fn main()->i64{scale(Size{value:21})}"#,
    );
    files.add(
        "local/helper",
        "lib",
        "pub struct Size{pub value:i64} pub fn twice(s:Size)->i64{s.value*2} pub fn unused(){}",
    );
    let bundle = tyle_compiler::bundle::Bundle::project_with_entries(
        &mut Project::default(),
        "local",
        &mut files,
        Some(&[]),
    )
    .unwrap();
    let module = bundle.compile(&mut Project::default(), true).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    assert_eq!(
        Vm::new(&module, &mut slots, &mut [Frame::default(); 8]).call("main", &[], 500),
        Ok(Value::I64(42))
    );
}

#[test]
fn selected_imports_are_checked_even_when_unused() {
    for stmt in [
        "{}",
        "{hidden}",
        "{unknown}",
        "{one,one}",
        "{one as fn}",
        "{one as main}",
        "{one,,}",
        "{one as x, one as x}",
    ] {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            &format!("import \"local/helper\"::{stmt}; fn main(){{}}"),
        );
        files.add("local/helper", "lib", "pub fn one(){} fn hidden(){}");
        assert!(
            Project::default()
                .compile("local", &mut files, true)
                .is_err(),
            "{stmt}"
        );
    }
}

#[test]
fn sdk_exports_result_alias_without_exposing_private_types() {
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        r#"import "sdk"::{BuildResult, build as run};
        fn configure()->BuildResult {run()?; .Ok(void {})}
        fn main()->bool{configure().is_ok()}"#,
    );
    files.add(
        "sdk",
        "lib",
        "pub type BuildResult = Result<void,str>; pub fn build()->BuildResult{.Ok(void {})}",
    );
    let module = Project::default()
        .compile("local", &mut files, true)
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    assert_eq!(
        Vm::new(&module, &mut slots, &mut [Frame::default(); 8]).call("main", &[], 500),
        Ok(Value::Bool(true))
    );
    let mut files = Files::default();
    files.add(
        "local",
        "main",
        "struct Secret{} pub type Bad = Result<void,Secret>;",
    );
    assert_eq!(
        Project::default()
            .compile("local", &mut files, false)
            .unwrap_err()
            .code,
        "E251"
    );
}

#[test]
fn selected_names_are_file_local_and_indexed() {
    let mut project = Project::with_syntax_cache();
    project.enable_index();
    for n in [1, 2] {
        let mut files = Files::default();
        files.add(
            "local",
            "main",
            r#"import "sdk"::{Flag as Mode, count, skip}; fn main()->i64{let _=Mode::On;count()}"#,
        );
        files.add(
            "sdk",
            "lib",
            &format!("pub enum Flag{{On,Off}} pub fn count()->i64{{{n}}} pub fn skip(){{}}"),
        );
        let m = project.compile("local", &mut files, true).unwrap();
        let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
        assert_eq!(
            Vm::new(&m, &mut slots, &mut [Frame::default(); 8]).call("main", &[], 500),
            Ok(Value::I64(n))
        );
        let index = project.index().unwrap();
        assert_eq!(index.variants("local/main.tyl", "Mode").len(), 2);
        assert_eq!(
            index
                .unused_imports()
                .map(|(_, name)| name)
                .collect::<Vec<_>>(),
            ["skip"]
        );
    }
    let mut files = Files::default();
    files.add("local", "main", r#"import "sdk"::{count};"#);
    files.add("local", "other", "fn main()->i64{count()}");
    files.add("sdk", "lib", "pub fn count()->i64{42}");
    assert!(project.compile("local", &mut files, true).is_err());
}
