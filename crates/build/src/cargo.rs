use crate::{Native, package, target_width};
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use tyle_compiler::{Diagnostic, MAX_BYTES, Project, Target};

#[derive(Default)]
pub(crate) struct Link {
    pub objects: Vec<PathBuf>,
    pub library_dirs: Vec<PathBuf>,
    pub libraries: Vec<String>,
    inputs: std::collections::BTreeSet<PathBuf>,
}

impl Link {
    pub(crate) fn track(&mut self, dep: &Path, generated: &Path) -> io::Result<()> {
        for input in dependencies(&fs::read_to_string(dep)?)? {
            if input != generated {
                self.inputs.insert(input);
            }
        }
        Ok(())
    }
}

// Zig CC writes Make syntax. -MT input fixes the target even for drive paths.
fn dependencies(data: &str) -> io::Result<Vec<PathBuf>> {
    let data = data
        .strip_prefix("input:")
        .ok_or_else(|| io::Error::other("invalid Zig dependency file"))?;
    let mut chars = data.chars().peekable();
    let mut words = Vec::new();
    let mut word = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\\' if matches!(chars.peek(), Some(' ' | '\t' | '#')) => {
                word.push(chars.next().unwrap())
            }
            '\\' if matches!(chars.peek(), Some('\n' | '\r')) => (),
            '$' if chars.next_if_eq(&'$').is_some() => word.push('$'),
            c if c.is_ascii_whitespace() => {
                if !word.is_empty() {
                    words.push(PathBuf::from(std::mem::take(&mut word)));
                }
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word.into());
    }
    Ok(words)
}

/// Compile one script or project in a Cargo build script. The input file
/// stem or directory name determines the generated Rust module filename.
pub fn compile(input: impl AsRef<Path>) -> io::Result<()> {
    let path = input.as_ref();
    let name = if path.is_dir() {
        path.file_name()
    } else {
        path.file_stem()
    };
    let name = name
        .and_then(|s| s.to_str())
        .ok_or_else(|| io::Error::other("missing Tyle module name"))?;
    Builder::new(name).compile(path)
}

/// Configure one generated module. Use distinct names when compiling multiple
/// modules in a single build script.
pub struct Builder {
    name: String,
    exports: Vec<String>,
    rust_types: Vec<(String, String)>,
    fuel: u64,
    ffi: Option<PathBuf>,
}
impl Builder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            exports: Vec::new(),
            rust_types: Vec::new(),
            fuel: 1_000_000,
            ffi: None,
        }
    }
    /// Select one public entry point. Repeat to export several functions.
    /// With no explicit selection, all public functions are available.
    pub fn export(mut self, name: impl Into<String>) -> Self {
        self.exports.push(name.into());
        self
    }
    /// Use an existing public Rust type for a concrete boundary record,
    /// enum or opaque object. The Rust path must start with `crate::`.
    pub fn rust_type(mut self, tyle: impl Into<String>, rust: impl Into<String>) -> Self {
        self.rust_types.push((tyle.into(), rust.into()));
        self
    }
    /// Route named synchronous imports through a trusted C manifest.
    /// Other imports remain methods on the generated Rust Host trait.
    pub fn ffi(mut self, manifest: impl Into<PathBuf>) -> Self {
        self.ffi = Some(manifest.into());
        self
    }
    pub fn fuel(mut self, n: u64) -> Self {
        self.fuel = n;
        self
    }
    /// Emit bindings to OUT_DIR, link the companion archive and tell Cargo
    /// what to invalidate. This never fetches packages or runs the script.
    pub fn compile(&self, input: impl AsRef<Path>) -> io::Result<()> {
        self.compile_in(&mut Project::default(), input)
    }

    /// Reuse a host's compiler session for repeated builds in one process.
    pub fn compile_in(&self, project: &mut Project, input: impl AsRef<Path>) -> io::Result<()> {
        let name = &self.name;
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(io::Error::other(
                "expected an ASCII module name containing only letters, digits and underscores",
            ));
        }
        let out = env::var_os("OUT_DIR")
            .ok_or_else(|| io::Error::other("run inside a Cargo build script"))?;
        let out = Path::new(&out);
        let input = input.as_ref();
        let source = metadata_path(input)?;
        let dest = metadata_path(out)?;
        println!("cargo::rerun-if-changed={source}");
        println!("cargo::rerun-if-env-changed=TYLE_TARGET");
        // Cargo prepends per-build directories to PATH. Watching the full
        // variable invalidates otherwise unchanged builds on some wrappers.
        println!("cargo::rerun-if-env-changed=TYLE_ZIG");
        let zig = crate::zig();
        let executable = Path::new(&zig);
        if executable.components().count() > 1 {
            println!("cargo::rerun-if-changed={}", metadata_path(executable)?);
        } else if let Some(path) = env::var_os("PATH").and_then(|path| {
            let mut file = executable.to_owned();
            if cfg!(windows) && file.extension().is_none() {
                file.set_extension("exe");
            }
            env::split_paths(&path)
                .map(|dir| dir.join(&file))
                .find(|path| path.is_file())
        }) {
            println!("cargo::rerun-if-changed={}", metadata_path(&path)?);
        }
        let rust = env::var("TARGET").map_err(io::Error::other)?;
        let host = env::var("HOST").map_err(io::Error::other)?;
        let target = match env::var("TYLE_TARGET") {
            Ok(explicit) => Some(explicit),
            Err(env::VarError::NotPresent) if rust == host => None,
            Err(env::VarError::NotPresent) => Some(zig_target(&rust).ok_or_else(|| {
                io::Error::other(format!("no Zig target mapping for {rust}, set TYLE_TARGET"))
            })?),
            Err(e) => return Err(io::Error::other(e)),
        };
        let pointer = match target.as_deref() {
            Some(t) => target_width(t)
                .ok_or_else(|| io::Error::other(format!("invalid Zig target {t}")))?,
            None => Target::HOST.pointer,
        };
        if env::var("CARGO_CFG_TARGET_POINTER_WIDTH").map_err(io::Error::other)?
            != pointer.bits().to_string()
        {
            return Err(io::Error::other(
                "Tyle and Cargo target pointer widths differ",
            ));
        }
        project.set_target(Target { pointer });
        let mut bytes = Vec::new();
        let module = if input.is_dir() {
            // Cargo watches directories recursively, including new package
            // files, the manifest, lock and content-addressed snapshots.
            let mut packages = package::Packages::open(input).map_err(io::Error::other)?;
            let entry = packages.entry.clone();
            project.compile_ir(&entry, &mut packages, false)
        } else {
            bytes = package::read_file(input, MAX_BYTES).map_err(io::Error::other)?;
            project.set_source_name(source);
            project.compile_file_ir(&bytes, false)
        };
        let diagnostic = |e: Diagnostic| {
            let (path, bytes, span) = project.locate(e.span).unwrap_or((source, &bytes, e.span));
            let prefix = String::from_utf8_lossy(&bytes[..span.start.min(bytes.len())]);
            let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
            let col = prefix.rsplit('\n').next().unwrap().chars().count() + 1;
            io::Error::other(format!("{path}:{line}:{col}: {} {}", e.code, e.message))
        };
        let module = module.map_err(diagnostic)?;
        // Two dependencies may both build a module named "ui". Keep both
        // archive lookup and bridge symbols independent of OUT_DIR.
        let package = env::var("CARGO_PKG_NAME").map_err(io::Error::other)?;
        let version = env::var("CARGO_PKG_VERSION").map_err(io::Error::other)?;
        let namespace = format!("{package}@{version}/{name}");
        let key = format!("{:x}", Sha256::digest(namespace.as_bytes()));
        let lib = format!("tyle_{name}_{}", &key[..16]);
        let object = out.join(format!("{lib}.o"));
        let mut link = Link::default();
        if let Some(path) = &self.ffi {
            link.inputs.insert(path.clone());
        }
        Native {
            output: Some(&object),
            target: target.as_deref(),
            fuel: self.fuel,
            routes: &[],
            ffi: self.ffi.as_deref(),
            rust_out: Some(&out.join(format!("{name}.rs"))),
            exports: &self.exports,
        }
        .compile_inner(
            &module,
            namespace.as_bytes(),
            &self.rust_types,
            self.ffi.as_ref().map(|_| &mut link),
        )
        .map_err(diagnostic)?;

        // A bundled static library also travels in an rlib to downstream
        // binaries. A rustc-link-arg for a loose object would stop here.
        let archive = out.join(if rust.ends_with("-msvc") {
            format!("{lib}.lib")
        } else {
            format!("lib{lib}.a")
        });
        if archive.try_exists()? {
            fs::remove_file(&archive)?;
        }
        let status = Command::new(zig)
            .args(["ar", "rcs"])
            .arg(&archive)
            .arg(&object)
            .args(link.objects)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("zig ar failed ({status})")));
        }
        println!("cargo::rustc-link-search=native={dest}");
        println!("cargo::rustc-link-lib=static={lib}");
        for dir in link.library_dirs {
            println!("cargo::rustc-link-search=native={}", metadata_path(&dir)?);
        }
        for lib in link.libraries {
            println!("cargo::rustc-link-lib={lib}");
        }
        for file in link.inputs {
            println!("cargo::rerun-if-changed={}", metadata_path(&file)?);
        }
        Ok(())
    }
}

fn metadata_path(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|s| !s.contains(['\n', '\r']))
        .ok_or_else(|| io::Error::other("Cargo requires single-line UTF-8 paths"))
}

// Keep unknown ABIs explicit. In particular, do not infer the C ABI from
// pointer width alone.
fn zig_target(rust: &str) -> Option<String> {
    let (arch, rest) = rust.split_once('-')?;
    let arch = match arch {
        "i586" | "i686" => "x86",
        "armv7" | "armv7a" => "arm",
        "riscv64gc" => "riscv64",
        a => a,
    };
    let abi = match rest {
        "unknown-linux-gnu" => "linux-gnu",
        "unknown-linux-musl" => "linux-musl",
        "unknown-linux-gnueabihf" => "linux-gnueabihf",
        "unknown-linux-musleabihf" => "linux-musleabihf",
        "apple-darwin" => "macos",
        "pc-windows-gnu" => "windows-gnu",
        "pc-windows-msvc" => "windows-msvc",
        _ => return None,
    };
    let triple = format!("{arch}-{abi}");
    target_width(&triple).map(|_| triple)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_zig_depfiles_with_escaped_paths() {
        let deps =
            dependencies("input: C:\\project\\a.c \\\r\n a\\ b/\\#c.h $$root/file.h\n").unwrap();
        assert_eq!(
            deps,
            [
                PathBuf::from(r"C:\project\a.c"),
                PathBuf::from("a b/#c.h"),
                PathBuf::from("$root/file.h")
            ]
        );
        assert!(dependencies("missing target").is_err());
    }

    #[test]
    fn maps_rust_targets_without_silently_changing_abi() {
        for (rust, zig) in [
            ("aarch64-unknown-linux-musl", "aarch64-linux-musl"),
            ("x86_64-unknown-linux-gnu", "x86_64-linux-gnu"),
            ("i686-pc-windows-gnu", "x86-windows-gnu"),
            ("aarch64-apple-darwin", "aarch64-macos"),
            ("armv7-unknown-linux-gnueabihf", "arm-linux-gnueabihf"),
        ] {
            assert_eq!(zig_target(rust).as_deref(), Some(zig));
        }
        assert_eq!(zig_target("aarch64-linux-android"), None);
        assert_eq!(zig_target("x86_64-unknown-linux-gnux32"), None);
    }
    #[test]
    fn rejects_invalid_metadata_and_output_paths() {
        assert!(metadata_path(Path::new("x\ncargo::rustc-link-lib=bad")).is_err());
        assert!(
            Builder::new("../escape")
                .compile("x.tyl")
                .unwrap_err()
                .to_string()
                .contains("module name")
        );
    }
}
