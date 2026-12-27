use std::process::Command;
use tyle_vm::{Frame, Slot, Type, Value, Vm};

#[test]
fn programs() {
    for (file, expected) in [("types", "true\n"), ("sum", "45\n")] {
        let path = format!("../../examples/{file}.tyl");
        let run = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .args(["run", &path])
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(run.stdout, expected.as_bytes());
    }
    let run = Command::new(env!("CARGO_BIN_EXE_tyle"))
        .args(["run", "--fuel", "1", "../../examples/sum.tyl"])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&run.stderr).contains("OutOfFuel"));
}

#[test]
fn dynamic_selection() {
    let m = tyle_compiler::compile(include_bytes!("../../../examples/types.tyl")).unwrap();
    let mut slots = [Slot::default(); 3];
    let mut frames = [Frame::default(); 1];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for (flag, t) in [(true, Type::Bool), (false, Type::I64)] {
        assert_eq!(
            vm.call(
                "select",
                &[
                    Value::Bool(flag),
                    Value::Type(Type::Bool),
                    Value::Type(Type::I64)
                ],
                10
            ),
            Ok(Value::Type(t))
        );
    }
}

#[test]
fn diagnostics_and_entry() {
    let path = std::env::temp_dir().join(format!("tyle-{}-cli.tyl", std::process::id()));
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tyle"))
            .args(args)
            .arg(&path)
            .output()
            .unwrap()
    };
    std::fs::write(&path, "// 中文\nfn f()->i64{return true;}").unwrap();
    let out = invoke(&["check", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let line = String::from_utf8(out.stderr).unwrap();
    assert_eq!(line.lines().count(), 1);
    assert!(line.contains("\"code\":\"E202\""));
    assert!(line.contains("\"start\":29,\"end\":33"), "{line}");
    assert!(
        String::from_utf8(invoke(&["check"]).stderr)
            .unwrap()
            .contains(":2:20: E202")
    );
    std::fs::write(&path, [0xff]).unwrap();
    assert_eq!(invoke(&["check"]).status.code(), Some(1));
    for src in [
        "fn f()->type{return type;}",
        "fn main(b:bool)->bool{return b;}",
    ] {
        std::fs::write(&path, src).unwrap();
        assert!(invoke(&["check"]).status.success());
        assert_eq!(invoke(&["run"]).status.code(), Some(1));
    }
    std::fs::write(&path, "fn main()->type{return type_of(type);}").unwrap();
    assert_eq!(invoke(&["run"]).stdout, b"type\n");
    assert_eq!(
        invoke(&["run", "--fuel", "18446744073709551616"])
            .status
            .code(),
        Some(3)
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn entry_diagnostic_points_to_name_and_trap_to_callee() {
    let path = std::env::temp_dir().join(format!("tyle-{}-position.tyl", std::process::id()));
    for (src, expected, status) in [
        (
            "// library\nfn main(x:i64)->i64 {\n    return x;\n}",
            ":2:4: E207",
            1,
        ),
        (
            "fn main()->type {return type_of(f());}\nfn f()->i64 {\n    return 1/0;\n}",
            ":3:12: T006 DivisionByZero",
            2,
        ),
        (
            "fn main()->i64 {\n    return -9223372036854775808/-1;\n}",
            ":2:12: T007 Overflow",
            2,
        ),
    ] {
        std::fs::write(&path, src).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .arg("run")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(status));
        assert!(run.stdout.is_empty());
        let diagnostic = String::from_utf8(run.stderr).unwrap();
        assert!(diagnostic.contains(expected), "{diagnostic}");
        if expected.contains("T006") {
            assert!(
                diagnostic.contains("at f (")
                    && diagnostic.contains("at main (")
                    && diagnostic.contains(":1:33)"),
                "{diagnostic}"
            );
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn release_identity_and_feature_aware_help() {
    for arg in ["--version", "-V", "--help", "-h"] {
        let out = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .arg(arg)
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty());
        let s = String::from_utf8(out.stdout).unwrap();
        let version = concat!("tyle ", env!("CARGO_PKG_VERSION"), "\n");
        if arg.ends_with('V') || arg.ends_with("version") {
            assert_eq!(s, version)
        } else {
            assert!(s.starts_with(version));
            for cmd in ["check", "run", "test", "fmt", "lsp", "init", "add", "fetch"] {
                assert!(s.contains(&format!("tyle {cmd}")));
            }
            assert_eq!(s.contains("--wasm"), cfg!(feature = "wasm"));
        }
    }
}

#[test]
fn native_profile_keeps_program_output_and_reports_heap_growth() {
    let path = std::env::temp_dir().join(format!("tyle-{}-profile.tyl", std::process::id()));
    std::fs::write(
        &path,
        r#"fn main() -> i64 { (0..128).map(|i| "row ${i}").collect().len() }"#,
    )
    .unwrap();
    let command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tyle"))
            .args(args)
            .arg(&path)
            .output()
            .unwrap()
    };
    let plain = command(&["run"]);
    let profiled = command(&["run", "--profile"]);
    std::fs::remove_file(path).unwrap();
    assert!(
        plain.status.success() && profiled.status.success(),
        "{profiled:?}"
    );
    assert_eq!(plain.stdout, b"128\n");
    assert_eq!(plain.stdout, profiled.stdout);
    assert!(plain.stderr.is_empty());
    let profile: serde_json::Value = serde_json::from_slice(&profiled.stderr).unwrap();
    assert_eq!(profile["type"], "tyle_profile");
    assert!(profile["incremental_steps"].as_u64().unwrap() > 0);
    assert!(profile["heap_growths"].as_u64().unwrap() > 0);
    assert!(profile["heap_growth_ns"].as_u64().unwrap() > 0);
}

#[test]
fn format_stdin_is_bounded_and_check_is_silent() {
    use std::{io::Write, process::Stdio};
    let run = |args: &[&str], src: &[u8]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tyle"))
            .arg("fmt")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(src).unwrap();
        child.wait_with_output().unwrap()
    };
    let src = b"fn main()->i64{1}";
    let formatted = run(&["-"], src);
    assert_eq!(formatted.stdout, b"fn main() -> i64 {\n    1\n}\n");
    let check = run(&["--check", "-"], src);
    assert_eq!(check.status.code(), Some(1));
    assert!(check.stdout.is_empty());
    assert!(run(&["--check", "-"], &formatted.stdout).status.success());
    assert_eq!(run(&["-", "foo.tyl"], b"").status.code(), Some(3));
    assert!(!run(&["-"], &[255]).status.success());
    assert!(
        !run(&["-"], &vec![b' '; tyle_compiler::MAX_BYTES + 1])
            .status
            .success()
    );
}

#[test]
fn output_is_routed_without_a_void_result() {
    check_output(&["run"]);
    #[cfg(feature = "wasm")]
    check_output(&["run", "--wasm"]);
}
fn check_output(args: &[&str]) {
    let out = Command::new(env!("CARGO_BIN_EXE_tyle"))
        .args(args)
        .arg("../../examples/output.tyl")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, "你好，Tyle!\n".as_bytes());
    assert_eq!(out.stderr, b"status: ok\n");
}

#[test]
fn dbg_keeps_source_location_and_stdout_separate() {
    let path = std::env::temp_dir().join(format!("tyle-{}-dbg.tyl", std::process::id()));
    std::fs::write(
        &path,
        "fn main()->i64 {\n    let _ = \"汉\"; dbg(40 + 2)\n}",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tyle"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"42\n");
    assert_eq!(
        out.stderr,
        format!("[{}:2:18] 40 + 2 = 42\n", path.display()).as_bytes()
    );
}
