mod checks;
mod cli;
mod format;
mod lsp;
use std::{fs::File, io::Read, path::PathBuf, process::ExitCode};
use tyle_build::package;
use tyle_compiler::{
    Diagnostic, MAX_BYTES,
    bundle::{Bundle, MAX_BUNDLE_BYTES},
};
use tyle_vm::*;

#[derive(Default)]
struct Options {
    strict: bool,
    deny_host: Vec<String>,
    tree_shake: bool,
    bundle_out: Option<PathBuf>,
    inspect: bool,
    entries: Vec<String>,
    rules: Option<PathBuf>,
    bindings: bool,
    #[cfg(feature = "aot")]
    routes: Option<Vec<String>>,
    #[cfg(feature = "aot")]
    binary: Option<PathBuf>,
    #[cfg(feature = "aot")]
    target: Option<String>,
    #[cfg(feature = "aot")]
    ffi: Option<PathBuf>,
    #[cfg(feature = "aot")]
    rust_out: Option<PathBuf>,
    #[cfg(feature = "aot")]
    exports: Vec<String>,
    #[cfg(feature = "aot")]
    rust_types: Vec<(String, String)>,
    run: bool,
    test: bool,
    #[cfg(feature = "wasm")]
    wasm: bool,
    json: bool,
    fuel: u64,
    profile: bool,
    path: PathBuf,
    project: tyle_compiler::Project,
}
fn read(path: &PathBuf) -> std::io::Result<Vec<u8>> {
    read_limited(path, MAX_BYTES)
}
fn read_limited(path: &PathBuf, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}
fn quoted(text: &str) -> String {
    use std::fmt::Write;
    let mut s = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                s.push('\\');
                s.push(c)
            }
            '\0'..='\x1f' => write!(s, "\\u{:04x}", c as u32).unwrap(),
            _ => s.push(c),
        }
    }
    s.push('"');
    s
}
fn location(bytes: &[u8], start: usize) -> (usize, usize) {
    let prefix = String::from_utf8_lossy(&bytes[..start.min(bytes.len())]);
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap().chars().count() + 1;
    (line, column)
}
fn report(opt: &Options, bytes: &[u8], d: Diagnostic) -> ExitCode {
    let fallback = opt.path.to_string_lossy();
    let (path, bytes, Span { start, end }) = opt
        .project
        .locate(d.span)
        .unwrap_or((&fallback, bytes, d.span));
    if opt.json {
        eprintln!(
            r#"{{"file":{},"code":{},"message":{},"start":{},"end":{}}}"#,
            quoted(path),
            quoted(d.code),
            quoted(&d.message),
            start,
            end
        );
    } else {
        let (line, column) = location(bytes, start);
        eprintln!("{path}:{line}:{column}: {} {}", d.code, d.message);
    }
    ExitCode::FAILURE
}
fn workspace<T: Default + Clone>(n: usize) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).ok()?;
    v.resize(n, T::default());
    Some(v)
}
fn grant_stdio(runtime: &mut Runtime, module: &VerifiedModule) {
    use std::sync::{Arc, Mutex};
    runtime.grant_output(
        module.registry(),
        OutputStream::Stdout,
        Arc::new(Mutex::new(std::io::stdout())),
    );
    runtime.grant_output(
        module.registry(),
        OutputStream::Stderr,
        Arc::new(Mutex::new(std::io::stderr())),
    );
}

fn main() -> ExitCode {
    let mut opt = match cli::parse() {
        Ok(opt) => opt,
        Err(exit) => return exit,
    };
    let project = opt.path.is_dir();
    let bundled = !project && opt.path.extension().is_some_and(|s| s == "tylb");
    let failure = |message: String| Diagnostic {
        code: "E401",
        message: message.into(),
        span: Span::default(),
    };
    let mut bytes = Vec::new();
    let mut loader = if project {
        match package::Packages::open(&opt.path) {
            Ok(loader) => Some(loader),
            Err(e) => return report(&opt, &[], failure(e)),
        }
    } else {
        let limit = if bundled { MAX_BUNDLE_BYTES } else { MAX_BYTES };
        let Ok(data) = read_limited(&opt.path, limit) else {
            return report(
                &opt,
                &[],
                Diagnostic {
                    code: "E003",
                    message: "cannot read file".into(),
                    span: Span::default(),
                },
            );
        };
        bytes = data;
        None
    };
    if let Some(output) = &opt.bundle_out {
        let entries: Vec<_> = opt.entries.iter().map(String::as_str).collect();
        let roots = opt.tree_shake.then_some(entries.as_slice());
        let bundle = match &mut loader {
            Some(loader) => {
                Bundle::project_with_entries(&mut opt.project, &loader.entry.clone(), loader, roots)
            }
            None => Bundle::file_with_entries(&mut opt.project, &bytes, roots),
        };
        return match bundle
            .and_then(|b| b.encode())
            .and_then(|b| package::atomic_write(output, &b).map_err(failure))
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => report(&opt, &bytes, e),
        };
    }
    let built = if let Some(mut loader) = loader {
        opt.project
            .compile(&loader.entry.clone(), &mut loader, opt.run)
    } else if bundled {
        let bundle = match Bundle::decode(&bytes) {
            Ok(b) => b,
            Err(e) => return report(&opt, &[], e),
        };
        bytes = bundle
            .single_source()
            .unwrap_or_default()
            .as_bytes()
            .to_vec();
        bundle.compile(&mut opt.project, opt.run)
    } else {
        opt.project.compile_file(&bytes, opt.run)
    };
    let module = match built {
        Ok(m) => m,
        Err(e) => return report(&opt, &bytes, e),
    };
    if let Some(index) = opt.project.index() {
        return checks::run(&opt, &bytes, index, &module);
    }
    if opt.inspect {
        return match inspect_module(&opt, &module) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => report(&opt, &bytes, e),
        };
    }
    #[cfg(feature = "aot")]
    if let Some(routes) = &opt.routes {
        let native = tyle_build::Native {
            output: opt.binary.as_deref(),
            target: opt.target.as_deref(),
            fuel: opt.fuel,
            routes,
            ffi: opt.ffi.as_deref(),
            rust_out: opt.rust_out.as_deref(),
            exports: &opt.exports,
        };
        return match native.compile_with_types(&module, &opt.rust_types) {
            Ok(()) => ExitCode::SUCCESS,
            Err(d) => report(&opt, &bytes, d),
        };
    }
    if opt.test {
        return run_tests(&opt, &bytes, &module);
    }
    if !opt.run {
        return ExitCode::SUCCESS;
    }
    const DEPTH: usize = 128;
    let Some(capacity) = module.slots_for_depth(DEPTH) else {
        eprintln!("T000 workspace capacity overflow");
        return ExitCode::from(2);
    };
    #[cfg(feature = "wasm")]
    if opt.wasm {
        let mut runtime = Runtime::default();
        grant_stdio(&mut runtime, &module);
        if let Err(e) = runtime.check_links(&module) {
            return finish(&opt, &bytes, &module, &runtime, Err(e));
        }
        let program = match tyle_wasm::Program::compile(&module, capacity, DEPTH) {
            Ok(p) => p,
            Err(message) => {
                return report(
                    &opt,
                    &bytes,
                    Diagnostic {
                        code: "E301",
                        message: message.into(),
                        span: Span::default(),
                    },
                );
            }
        };
        let mut vm = match program.instantiate(runtime) {
            Ok(vm) => vm,
            Err(message) => {
                return report(
                    &opt,
                    &bytes,
                    Diagnostic {
                        code: "E302",
                        message: message.into(),
                        span: Span::default(),
                    },
                );
            }
        };
        let result = vm.call("main", &[], opt.fuel);
        return finish(&opt, &bytes, &module, vm.runtime(), result);
    }
    let (Some(mut slots), Some(mut frames)) = (workspace(capacity), workspace(DEPTH)) else {
        eprintln!("T000 cannot allocate workspace");
        return ExitCode::from(2);
    };
    let mut trace = [TraceFrame::default(); 32];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    grant_stdio(&mut vm.runtime, &module);
    vm.set_trace_buffer(&mut trace);
    vm.set_profiling(opt.profile);
    let result = vm.call("main", &[], opt.fuel);
    print_profile("main", &vm);
    let status = finish(&opt, &bytes, &module, &vm.runtime, result);
    for frame in vm.trace() {
        let name = &module.functions()[frame.function].name;
        let fallback = opt.path.to_string_lossy();
        let (file, src, span) = opt
            .project
            .locate(frame.span)
            .unwrap_or((&fallback, &bytes, frame.span));
        let (line, column) = location(src, span.start);
        eprintln!("  at {name} ({file}:{line}:{column})");
    }
    if vm.trace_truncated() {
        eprintln!("  ...");
    }
    status
}
fn print_profile(entry: &str, vm: &Vm<'_, '_>) {
    if let Some(profile) = vm.profile() {
        eprintln!(
            "{}",
            serde_json::json!({
                "type": "tyle_profile",
                "entry": entry,
                "calls": profile.calls,
                "failed_calls": profile.failed_calls,
                "execution_ns": profile.execution_time.as_nanos(),
                "heap_growths": profile.heap_growths,
                "heap_growth_bytes": profile.heap_growth_bytes,
                "heap_growth_ns": profile.heap_growth_time.as_nanos(),
                "collections": profile.collections,
                "incremental_steps": vm.runtime.heap.incremental_steps(),
                "dispatch_bytes": vm.module().instruction_bytes(),
                "interrupted_steps": profile.interrupted_steps,
                "full_collections": profile.full_collections,
                "max_collection_ns": profile.max_collection_time.as_nanos(),
                "incremental_cells": profile.incremental_cells,
                "incremental_edges": profile.incremental_edges,
                "max_incremental_cells": profile.max_incremental_cells,
                "stack_scan_units": profile.stack_scan_units,
                "gc_fuel": profile.gc_fuel,
                "collection_ns": profile.collection_time.as_nanos(),
            })
        );
    }
}

fn finish(
    opt: &Options,
    bytes: &[u8],
    module: &VerifiedModule,
    runtime: &Runtime,
    result: Result<Value, Failure>,
) -> ExitCode {
    match result {
        Ok(v) if module.registry().lookup("void") == Some(v.ty()) => {}
        Ok(v @ Value::Ref(_)) => {
            if let Ok(text) = runtime.heap.as_str(v) {
                println!("{text}")
            } else {
                println!("{}", module.registry().name(v.ty()))
            }
        }
        Ok(Value::Bool(v)) => println!("{v}"),
        Ok(Value::F64(v)) => println!("{v}"),
        Ok(Value::I8(v)) => println!("{v}"),
        Ok(Value::I16(v)) => println!("{v}"),
        Ok(Value::I32(v)) => println!("{v}"),
        Ok(Value::U8(v)) => println!("{v}"),
        Ok(Value::U16(v)) => println!("{v}"),
        Ok(Value::U32(v)) => println!("{v}"),
        Ok(Value::U64(v)) => println!("{v}"),
        Ok(Value::F32(v)) => println!("{v}"),
        Ok(Value::I64(v)) => println!("{v}"),
        Ok(Value::Type(v)) => println!("{}", module.registry().name(v)),
        Err(e) => {
            let code = e.trap.code();
            let _ = report(
                opt,
                bytes,
                Diagnostic {
                    code,
                    message: e.trap.to_string().into(),
                    span: e.span,
                },
            );
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

fn run_tests(opt: &Options, bytes: &[u8], module: &VerifiedModule) -> ExitCode {
    let cases = opt.project.tests();
    if cases.is_empty() {
        eprintln!("E402 no #[test] functions found");
        return ExitCode::FAILURE;
    }
    let Some(n) = module.slots_for_depth(128) else {
        return ExitCode::FAILURE;
    };
    let Some(mut slots) = workspace(n) else {
        eprintln!("T000 cannot allocate workspace");
        return ExitCode::from(2);
    };
    let mut frames = [Frame::default(); 128];
    let mut failures = 0;
    let mut trapped = false;
    for (name, span) in cases {
        let mut vm = Vm::new(module, &mut slots, &mut frames);
        grant_stdio(&mut vm.runtime, module);
        vm.set_profiling(opt.profile);
        let result = vm.call(name, &[], opt.fuel);
        print_profile(name, &vm);
        match result {
            Ok(Value::Bool(true)) => {
                println!("ok {name}");
                continue;
            }
            Ok(_) => {
                let _ = report(
                    opt,
                    bytes,
                    Diagnostic {
                        code: "E403",
                        message: format!("test {name} returned false").into(),
                        span: *span,
                    },
                );
            }
            Err(e) => {
                trapped = true;
                let _ = finish(opt, bytes, module, &vm.runtime, Err(e));
            }
        }
        println!("FAILED {name}");
        failures += 1;
    }
    println!("{} passed, {failures} failed", cases.len() - failures);
    if trapped {
        ExitCode::from(2)
    } else if failures > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn inspect_module(opt: &Options, module: &VerifiedModule) -> Result<(), Diagnostic> {
    use tyle_compiler::inspect::{Rules, analyze};
    let entries: Vec<_> = opt.entries.iter().map(String::as_str).collect();
    let mut analysis = analyze(module, &entries)?;
    let rules: Rules = if let Some(path) = &opt.rules {
        let error = |message: String| Diagnostic {
            code: "E412",
            message: format!("{}: {message}", path.display()).into(),
            span: Span::default(),
        };
        let data = read(path).map_err(|e| error(e.to_string()))?;
        if data.len() > MAX_BYTES {
            return Err(error("rules file too large".into()));
        }
        serde_json::from_slice(&data).map_err(|e| error(e.to_string()))?
    } else {
        Rules::new()
    };
    if opt.bindings {
        println!("{}", analysis.bindings(&rules)?);
    } else {
        let fallback = opt.path.to_string_lossy();
        for call in &mut analysis.calls {
            let span = Span {
                start: call.start,
                end: call.end,
            };
            let (path, _, local) = opt.project.locate(span).unwrap_or((&fallback, &[], span));
            call.file = Some(path);
            call.start = local.start;
            call.end = local.end;
        }
        #[derive(serde::Serialize)]
        struct Output<'a> {
            #[serde(flatten)]
            report: &'a tyle_compiler::inspect::Report<'a>,
            #[serde(flatten)]
            metadata: tyle_compiler::inspect::Metadata<'a>,
        }
        let value = Output {
            report: &analysis,
            metadata: analysis.metadata(&rules),
        };
        let mut out = std::io::stdout().lock();
        use std::io::Write;
        let result = if opt.json {
            serde_json::to_writer(&mut out, &value)
        } else {
            serde_json::to_writer_pretty(&mut out, &value)
        };
        if result.is_err() || writeln!(out).is_err() {
            return Err(Diagnostic {
                code: "E413",
                message: "cannot write inspection output".into(),
                span: Span::default(),
            });
        }
    }
    Ok(())
}
