mod format;
mod lsp;
use std::{env, fs::File, io::Read, path::PathBuf, process::ExitCode};
use tyle_build::package;
use tyle_compiler::{
    Diagnostic, MAX_BYTES,
    bundle::{Bundle, MAX_BUNDLE_BYTES},
};
use tyle_vm::*;

struct Options {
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
fn options() -> Option<Options> {
    let mut args = env::args_os().skip(1);
    let command = args.next()?;
    let bundle = command == "bundle";
    let mut bundle_out = None;
    let inspect = command == "inspect";
    let mut entries = vec![];
    let mut rules = None;
    let mut bindings = false;
    let test = command == "test";
    let emit = cfg!(feature = "aot") && command == "aot";
    #[cfg(feature = "aot")]
    let mut routes = emit.then(Vec::new);
    #[cfg(feature = "aot")]
    let mut binary = None;
    #[cfg(feature = "aot")]
    let mut target = None;
    #[cfg(feature = "aot")]
    let mut ffi = None;
    #[cfg(feature = "aot")]
    let mut rust_out = None;
    #[cfg(feature = "aot")]
    let mut exports = Vec::new();
    #[cfg(feature = "aot")]
    let mut rust_types = Vec::new();
    let run = match command.to_str()? {
        "run" => true,
        "aot" if emit => false,
        "check" | "test" | "inspect" | "bundle" => false,
        _ => return None,
    };
    #[cfg(feature = "wasm")]
    let mut wasm = false;
    let mut width = None;
    let mut json = false;
    let mut fuel = None;
    let mut profile = false;
    let mut path = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            #[cfg(feature = "wasm")]
            Some("--wasm") if run && !wasm => wasm = true,
            Some("--pointer-width") if emit && width.is_none() => {
                width = Some(match args.next()?.to_str()? {
                    "32" => tyle_compiler::Width::W32,
                    "64" => tyle_compiler::Width::W64,
                    _ => return None,
                });
            }
            #[cfg(feature = "aot")]
            Some("--target") if emit && target.is_none() => {
                target = Some(args.next()?.into_string().ok()?)
            }
            #[cfg(feature = "aot")]
            Some("--rust-out") if emit && rust_out.is_none() => {
                rust_out = Some(PathBuf::from(args.next()?))
            }
            #[cfg(feature = "aot")]
            Some("--rust-type") if emit => {
                let mapping = args.next()?.into_string().ok()?;
                let (ty, path) = mapping.split_once('=')?;
                rust_types.push((ty.to_owned(), path.to_owned()));
            }
            #[cfg(feature = "aot")]
            Some("--export") if emit => exports.push(args.next()?.into_string().ok()?),
            #[cfg(feature = "aot")]
            Some("--ffi") if emit && ffi.is_none() => ffi = Some(PathBuf::from(args.next()?)),
            #[cfg(feature = "aot")]
            Some("-o") if emit && binary.is_none() => binary = Some(PathBuf::from(args.next()?)),
            #[cfg(feature = "aot")]
            Some("--route") if emit => routes.as_mut()?.push(args.next()?.into_string().ok()?),
            Some("-o") if bundle && bundle_out.is_none() => {
                bundle_out = Some(PathBuf::from(args.next()?))
            }
            Some("--entry") if inspect => entries.push(args.next()?.into_string().ok()?),
            Some("--rules") if inspect && rules.is_none() => {
                rules = Some(PathBuf::from(args.next()?))
            }
            Some("--bindings") if inspect && !bindings => bindings = true,
            Some("--json") if !bundle && !emit && !run && !test && !json => json = true,
            Some("--profile") if (run || test) && !profile => profile = true,
            Some("--fuel") if (run || test || emit) && fuel.is_none() => {
                fuel = Some(args.next()?.to_str()?.parse().ok()?)
            }
            Some(s) if s.starts_with('-') => return None,
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return None,
        }
    }
    #[cfg(feature = "wasm")]
    if profile && wasm {
        return None;
    }
    #[cfg(feature = "aot")]
    if let Some(rs) = &rust_out {
        if rs.extension()? != "rs"
            || !routes.as_ref()?.is_empty()
            || binary
                .as_ref()
                .is_some_and(|p| !p.extension().is_some_and(|e| e == "o" || e == "obj"))
            || path.as_ref() == Some(rs)
        {
            return None;
        }
    } else if !exports.is_empty() || !rust_types.is_empty() {
        return None;
    }
    #[cfg(feature = "aot")]
    if binary.is_some() || target.is_some() {
        binary.as_ref()?;
        let pointer = match target.as_deref() {
            Some(triple) => tyle_build::target_width(triple)?,
            None => tyle_compiler::Target::HOST.pointer,
        };
        if width.is_some_and(|w| w != pointer) {
            return None;
        }
        width = Some(pointer);
    }
    let mut project = tyle_compiler::Project::default();
    if let Some(pointer) = width {
        project.set_target(tyle_compiler::Target { pointer });
    }
    if bindings && (json || rules.is_none()) {
        return None;
    }
    if bundle
        && (bundle_out.as_ref()?.extension()? != "tylb"
            || path.as_ref()?.extension().is_some_and(|s| s == "tylb"))
    {
        return None;
    }
    Some(Options {
        bundle_out,
        inspect,
        entries,
        rules,
        bindings,
        #[cfg(feature = "aot")]
        routes,
        #[cfg(feature = "aot")]
        binary,
        #[cfg(feature = "aot")]
        target,
        #[cfg(feature = "aot")]
        ffi,
        #[cfg(feature = "aot")]
        rust_out,
        #[cfg(feature = "aot")]
        exports,
        #[cfg(feature = "aot")]
        rust_types,
        run,
        test,
        #[cfg(feature = "wasm")]
        wasm,
        json,
        fuel: fuel.unwrap_or(1_000_000),
        profile,
        path: if test {
            path.unwrap_or_else(|| ".".into())
        } else {
            path?
        },
        project,
    })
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
const VERSION: &str = concat!("tyle ", env!("CARGO_PKG_VERSION"));
fn help() {
    let aot = if cfg!(feature = "aot") {
        "  tyle aot [-o EXECUTABLE [--target TRIPLE]] [--fuel N] [--pointer-width 32|64] [--ffi BINDINGS.toml] [--rust-out FILE.rs [--export NAME] [--rust-type TYPE=crate::PATH]] [--route PRODUCER:HANDLER] FILE_OR_PROJECT\n"
    } else {
        ""
    };
    let backend = if cfg!(feature = "wasm") {
        " [--wasm]"
    } else {
        ""
    };
    println!(
        "{VERSION}

Usage:
{aot}  tyle check [--json] FILE_OR_PROJECT
  tyle bundle FILE_OR_PROJECT -o OUTPUT.tylb
  tyle inspect [--entry NAME]... [--rules FILE] [--json | --bindings] FILE_OR_PROJECT
  tyle run [--fuel N] [--profile]{backend} FILE_OR_PROJECT
  tyle test [--fuel N] [--profile] [FILE_OR_PROJECT]
  tyle fmt [--check] [PATH ... | -]
  tyle lsp
  tyle init MODULE
  tyle add ALIAS --path DIR [--package PATH]
  tyle add ALIAS --git URL (--tag TAG | --rev SHA) [--package PATH]
  tyle fetch
  tyle vendor
  tyle cache dir
  tyle --version
  tyle --help

FILE_OR_PROJECT accepts .tyl sources, project directories or .tylb bundles (except when bundling).
run requires main(). test runs #[test] functions. Default fuel: 1000000.
--profile reports VM statistics as JSON on stderr on the native backend.
fmt writes files unless --check is set. Use - for stdin/stdout. lsp uses stdin and stdout."
    );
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
    if env::args_os().len() == 2 {
        match env::args_os().nth(1).as_deref().and_then(|s| s.to_str()) {
            Some("-V" | "--version") => {
                println!("{VERSION}");
                return ExitCode::SUCCESS;
            }
            Some("-h" | "--help") => {
                help();
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }
    if env::args_os().nth(1).is_some_and(|s| s == "lsp") {
        return lsp::command();
    }
    if env::args_os().nth(1).is_some_and(|s| s == "fmt") {
        return format::command(env::args_os().skip(2));
    }
    if env::args_os().nth(1).is_some_and(|s| {
        matches!(
            s.to_str(),
            Some("init" | "add" | "fetch" | "vendor" | "cache")
        )
    }) {
        let Some(args) = env::args_os()
            .skip(1)
            .map(|s| s.into_string().ok())
            .collect::<Option<Vec<_>>>()
        else {
            return ExitCode::from(3);
        };
        return match package::manage(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("E401 {e}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(mut opt) = options() else {
        eprintln!("E400 invalid arguments. Run tyle --help for usage.");
        return ExitCode::from(3);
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
        let bundle = match &mut loader {
            Some(loader) => Bundle::project(&mut opt.project, &loader.entry.clone(), loader),
            None => Bundle::file(&mut opt.project, &bytes),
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
