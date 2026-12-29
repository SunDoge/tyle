//! One usage-rs declaration for argv, feature-gated flags and command help.
use super::Options;
use std::{env, path::PathBuf, process::ExitCode};
use tyle_build::package;
use usage_rs::{Cli, Subcommands};

/// Compile, inspect and run Tyle scripts, projects and source bundles
#[derive(Cli)]
#[usage(bin="tyle",version=env!("CARGO_PKG_VERSION"),unknown_flags="error",args_override_self=false)]
struct Tyle {
    #[usage(subcommand)]
    command: Command,
}

#[derive(Subcommands)]
enum Command {
    /// Generate Rust binding catalogs or check a host SDK
    #[cfg(feature = "bindgen")]
    Bindgen {
        #[usage(subcommand)]
        command: Bindgen,
    },
    /// Check a file, project directory or .tylb bundle
    Check(Check),
    /// Run main() with an instruction budget
    Run(Run),
    /// Run each test with a separate budget
    Test(Test),
    /// Inspect calls and host dependencies without invoking the entry point
    Inspect(Inspect),
    /// List source APIs and Markdown documentation without running scripts
    Doc(Doc),
    /// Build a portable .tylb source bundle
    Bundle(Bundle),
    /// Format sources or read a single '-' from stdin
    Fmt(Fmt),
    /// Serve the language protocol over stdin and stdout
    Lsp,
    /// Create a project manifest
    Init { module: String },
    /// Add a local directory or a Git dependency pinned by tag or commit
    Add(Add),
    /// Resolve Git dependencies and fill the shared module cache
    Fetch,
    /// Copy locked Git snapshots to vendor/tyle
    Vendor,
    /// Inspect the shared module cache
    Cache {
        #[usage(subcommand)]
        command: Cache,
    },
    /// Generate native code or Rust bindings
    #[cfg(feature = "aot")]
    Aot(Aot),
}
#[derive(Subcommands)]
enum Cache {
    /// Print the module cache directory
    Dir,
}

fn manage(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("E401 {message}");
            ExitCode::FAILURE
        }
    }
}
fn invalid(message: &str) -> ExitCode {
    eprintln!("E400 {message}");
    ExitCode::from(3)
}
pub(super) fn parse() -> Result<Options, ExitCode> {
    let words: Vec<_> = env::args_os().collect();
    let argv: Vec<_> = words.iter().map(|s| s.as_os_str()).collect();
    let version = concat!("tyle ", env!("CARGO_PKG_VERSION"));
    let command = match Tyle::try_parse_from(&argv) {
        Ok(cli) => cli.command,
        Err(usage_rs::Error::Help { cmd, long }) => {
            if std::ptr::eq(cmd, Tyle::command()) {
                println!("{version}");
                println!("\nUsage:");
                for meta in Tyle::spec().root.subcommands() {
                    let line = usage_rs::help::usage_line(&["tyle", meta.cmd.name], meta);
                    println!("  {line}");
                }
                #[cfg(feature = "wasm")]
                println!("\nUse tyle run --wasm to run the WebAssembly backend.");
                println!("\nUse tyle <COMMAND> --help for details.");
            } else if let Some(page) = Tyle::render_help(cmd, long) {
                print!("{page}");
            }
            return Err(ExitCode::SUCCESS);
        }
        Err(usage_rs::Error::Version { .. }) => {
            println!("{version}");
            return Err(ExitCode::SUCCESS);
        }
        Err(e) => {
            return Err(invalid(&usage_rs::render_failure(
                Tyle::spec(),
                &argv[1..],
                &e,
            )));
        }
    };
    let mut opt = Options {
        fuel: 1_000_000,
        ..Default::default()
    };
    let root = std::path::Path::new(".");
    opt.path = match command {
        #[cfg(feature = "bindgen")]
        Command::Bindgen { command } => return Err(manage(command.run())),
        Command::Lsp => return Err(super::lsp::command()),
        Command::Fmt(Fmt { check, paths }) => return Err(super::format::command(check, paths)),
        Command::Init { module } => return Err(manage(package::init(root, &module))),
        Command::Fetch => return Err(manage(package::fetch(root))),
        Command::Vendor => return Err(manage(package::vendor(root))),
        Command::Cache {
            command: Cache::Dir,
        } => {
            return Err(manage(
                package::cache_dir().map(|path| println!("{}", path.display())),
            ));
        }
        Command::Add(Add {
            alias,
            git,
            path,
            tag,
            rev,
            package,
        }) => {
            let source = match (git, path) {
                (None, Some(path)) if tag.is_none() && rev.is_none() => {
                    package::Source::Path { path, package }
                }
                (Some(git), None) => package::Source::Git(package::Dependency {
                    git,
                    tag,
                    rev,
                    package,
                }),
                (None, None) => return Err(manage(Err("missing --git or --path".into()))),
                _ => {
                    return Err(manage(Err(
                        "--path cannot be combined with Git options".into()
                    )));
                }
            };
            return Err(manage(package::add(root, &alias, source)));
        }
        Command::Check(Check {
            path,
            json,
            strict,
            deny_host,
        }) => {
            opt.project.enable_index();
            opt.strict = strict;
            opt.deny_host = deny_host;
            opt.json = json;
            path
        }
        Command::Test(mut test) => {
            opt.profile = test.profile;
            opt.json = test.json;
            opt.fuel = test.fuel.unwrap_or(opt.fuel);
            let path = test.path.take().unwrap_or_else(|| ".".into());
            opt.test = Some(test);
            path
        }
        Command::Run(Run {
            path,
            profile,
            fuel,
            #[cfg(feature = "wasm")]
            wasm,
        }) => {
            opt.run = true;
            opt.profile = profile;
            opt.fuel = fuel.unwrap_or(opt.fuel);
            #[cfg(feature = "wasm")]
            {
                opt.wasm = wasm;
            }
            path
        }
        Command::Doc(Doc { path, name, json }) => {
            opt.doc = true;
            opt.json = json;
            opt.name = name;
            path
        }
        Command::Inspect(Inspect {
            docs,
            path,
            json,
            bindings,
            rules,
            entry,
        }) => {
            if bindings && rules.is_none() {
                return Err(invalid("--bindings requires --rules"));
            }
            if docs && bindings {
                return Err(invalid("--docs conflicts with --bindings"));
            }
            opt.inspect = true;
            opt.docs = docs;
            opt.json = json;
            opt.rules = rules;
            opt.entries = entry;
            opt.bindings = bindings;
            path
        }
        Command::Bundle(Bundle {
            path,
            output,
            tree_shake,
            entry,
        }) => {
            if !output.extension().is_some_and(|x| x == "tylb")
                || path.extension().is_some_and(|x| x == "tylb")
            {
                return Err(invalid("bundle requires source input and a .tylb output"));
            }
            opt.bundle_out = Some(output);
            opt.tree_shake = tree_shake || !entry.is_empty();
            opt.entries = entry;
            path
        }
        #[cfg(feature = "aot")]
        Command::Aot(Aot {
            path,
            output,
            target,
            pointer_width,
            ffi,
            rust_out,
            rust_type,
            export,
            route,
            fuel,
        }) => {
            use tyle_compiler::{Target, Width};
            if let Some(rs) = &rust_out {
                if !rs.extension().is_some_and(|e| e == "rs")
                    || !route.is_empty()
                    || output
                        .as_ref()
                        .is_some_and(|p| !p.extension().is_some_and(|e| e == "o" || e == "obj"))
                    || path == *rs
                {
                    return Err(invalid("invalid --rust-out combination"));
                }
            } else if !export.is_empty() || !rust_type.is_empty() {
                return Err(invalid("--export and --rust-type require --rust-out"));
            }
            let mut width = match pointer_width {
                Some(32) => Some(Width::W32),
                Some(64) => Some(Width::W64),
                None => None,
                _ => return Err(invalid("expected pointer width 32 or 64")),
            };
            if output.is_some() || target.is_some() {
                if output.is_none() {
                    return Err(invalid("--target requires -o"));
                }
                let pointer = match target.as_deref() {
                    Some(t) => tyle_build::target_width(t)
                        .ok_or_else(|| invalid("unknown target width"))?,
                    None => Target::HOST.pointer,
                };
                if width.is_some_and(|w| w != pointer) {
                    return Err(invalid("pointer width conflicts with target"));
                }
                width = Some(pointer);
            }
            if let Some(pointer) = width {
                opt.project.set_target(Target { pointer });
            }
            for item in rust_type {
                let (name, ty) = item
                    .split_once('=')
                    .ok_or_else(|| invalid("expected TYPE=PATH"))?;
                opt.rust_types.push((name.into(), ty.into()));
            }
            opt.binary = output;
            opt.target = target;
            opt.ffi = ffi;
            opt.rust_out = rust_out;
            opt.exports = export;
            opt.routes = Some(route);
            opt.fuel = fuel.unwrap_or(opt.fuel);
            path
        }
    };
    Ok(opt)
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Run {
    #[usage(long)]
    fuel: Option<u64>,
    /// Write VM statistics as JSON to stderr
    #[usage(long)]
    profile: bool,
    #[cfg(feature = "wasm")]
    #[usage(long, conflicts = "--profile")]
    wasm: bool,
    path: PathBuf,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Check {
    /// Treat static analysis warnings as errors
    #[usage(long)]
    strict: bool,
    /// Reject reachable calls to this host import (repeatable)
    #[usage(long = "deny-host")]
    deny_host: Vec<String>,
    #[usage(long)]
    json: bool,
    path: PathBuf,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
pub(super) struct Test {
    /// Discover cases without executing them
    #[usage(long)]
    pub list: bool,
    /// Emit a machine-readable test manifest or report
    #[usage(long)]
    pub json: bool,
    /// Select IDs containing this substring
    #[usage(long, conflicts = "--exact")]
    pub filter: Option<String>,
    /// Select one complete test ID
    #[usage(long, conflicts = "--filter")]
    pub exact: Option<String>,
    /// Select only ignored cases
    #[usage(long)]
    pub ignored: bool,
    #[usage(long)]
    fuel: Option<u64>,
    #[usage(long)]
    profile: bool,
    path: Option<PathBuf>,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Doc {
    /// Emit structured documentation and source positions
    #[usage(long)]
    json: bool,
    /// Exact short or qualified name, e.g. Window::show
    #[usage(long)]
    name: Option<String>,
    path: PathBuf,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Inspect {
    /// Include source declarations and documentation
    #[usage(long)]
    docs: bool,
    #[usage(long)]
    json: bool,
    /// Root function, repeat for multiple entries
    #[usage(long)]
    entry: Vec<String>,
    #[usage(long)]
    rules: Option<PathBuf>,
    /// Emit Rust bindings using the supplied rules
    #[usage(long, conflicts = "--json")]
    bindings: bool,
    path: PathBuf,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Bundle {
    #[usage(short = 'o', long)]
    output: PathBuf,
    /// Remove unreachable functions and unused imports
    #[usage(long)]
    tree_shake: bool,
    /// Select a root and enable tree shaking. Repeat for additional roots
    #[usage(long)]
    entry: Vec<String>,
    path: PathBuf,
}

#[cfg(feature = "aot")]
#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Aot {
    #[usage(short = 'o', long)]
    output: Option<PathBuf>,
    #[usage(long)]
    target: Option<String>,
    #[usage(long)]
    pointer_width: Option<u8>,
    #[usage(long)]
    ffi: Option<PathBuf>,
    #[usage(long)]
    rust_out: Option<PathBuf>,
    #[usage(long)]
    rust_type: Vec<String>,
    #[usage(long)]
    export: Vec<String>,
    #[usage(long)]
    route: Vec<String>,
    #[usage(long)]
    fuel: Option<u64>,
    path: PathBuf,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Fmt {
    #[usage(long)]
    check: bool,
    paths: Vec<PathBuf>,
}

#[derive(usage_rs::Args)]
#[usage(args_override_self = false)]
struct Add {
    alias: String,
    #[usage(long)]
    git: Option<String>,
    #[usage(long)]
    path: Option<String>,
    #[usage(long)]
    tag: Option<String>,
    #[usage(long)]
    rev: Option<String>,
    #[usage(long)]
    package: Option<String>,
}

#[cfg(feature = "bindgen")]
#[derive(Subcommands)]
enum Bindgen {
    /// Scan explicit exports from a Rust crate root
    Rust {
        source: PathBuf,
        #[usage(short = 'o', long)]
        output: PathBuf,
        /// Fail if the output is missing or stale
        #[usage(long)]
        check: bool,
        /// Use unqualified names imported at the include site
        #[usage(long)]
        flat: bool,
        /// Generate a host macro invocation instead of a binding factory
        #[usage(long)]
        callback: Option<String>,
        /// Match a custom attribute path for the host macro
        #[usage(long)]
        attribute: Option<String>,
    },
    /// Execute a trusted host with --tyle-sdk and validate its stdout
    Sdk {
        host: PathBuf,
        #[usage(short = 'o', long)]
        output: PathBuf,
        #[usage(long)]
        check: bool,
    },
}

#[cfg(feature = "bindgen")]
impl Bindgen {
    fn run(self) -> Result<(), String> {
        let (output, check, content, header) = match self {
            Self::Rust {
                source,
                output,
                check,
                flat,
                callback,
                attribute,
            } => {
                let code = tyle_bindgen::generate(
                    &source,
                    &tyle_bindgen::Options {
                        flat,
                        callback,
                        attribute,
                    },
                )?;
                (output, check, code, tyle_bindgen::HEADER)
            }
            Self::Sdk {
                host,
                output,
                check,
            } => {
                let data =
                    std::process::Command::new(host.canonicalize().map_err(|e| e.to_string())?)
                        .arg("--tyle-sdk")
                        .output()
                        .map_err(|e| e.to_string())?;
                if !data.status.success() {
                    return Err(format!(
                        "SDK host exited with {}: {}",
                        data.status,
                        String::from_utf8_lossy(&data.stderr)
                    ));
                }
                let code = String::from_utf8(data.stdout).map_err(|e| e.to_string())?;
                if code.trim().is_empty() {
                    return Err("empty SDK".into());
                }
                tyle_compiler::compile(code.as_bytes())
                    .map_err(|e| format!("invalid SDK: {e}. Rebuild the host with the matching Tyle version and regenerate the SDK."))?;
                let header = "// Generated by tyle bindgen sdk. Do not edit.\n";
                (output, check, format!("{header}{code}"), header)
            }
        };
        match std::fs::read(&output) {
            Ok(old) if old == content.as_bytes() => return Ok(()),
            Ok(_) if check => return Err(format!("{} is stale", output.display())),
            Ok(old) if !old.starts_with(header.as_bytes()) => {
                return Err(format!(
                    "refusing to replace non-generated {}",
                    output.display()
                ));
            }
            Err(e) if check || e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {e}", output.display()));
            }
            _ => {}
        }
        std::fs::write(&output, content).map_err(|e| format!("{}: {e}", output.display()))
    }
}
