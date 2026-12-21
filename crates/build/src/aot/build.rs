use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};
use tyle_compiler::{Target, Width};

pub fn target_width(triple: &str) -> Option<Width> {
    if !triple
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return None;
    }
    let (arch, rest) = triple.split_once('-')?;
    if rest.is_empty() {
        return None;
    }
    let abi = rest.split('-').nth(1).unwrap_or("").split('.').next()?;
    match arch {
        "x86" | "arm" | "armeb" | "thumb" | "thumbeb" | "riscv32" | "wasm32" | "powerpc"
        | "mips" | "mipsel" => Some(Width::W32),
        "x86_64" | "aarch64" | "aarch64_be" | "riscv64" | "powerpc64" | "powerpc64le" | "s390x"
        | "loongarch64" | "mips64" | "mips64el" => Some(match abi {
            "gnux32" | "muslx32" | "gnuabin32" | "muslabin32" | "gnuilp32" => Width::W32,
            _ => Width::W64,
        }),
        _ => None,
    }
}

fn cache_dir() -> io::Result<PathBuf> {
    let dir = ["TYLE_AOT_CACHE", "XDG_CACHE_HOME", "LOCALAPPDATA", "HOME"]
        .into_iter()
        .find_map(|key| {
            let base = PathBuf::from(env::var_os(key)?);
            if !base.is_absolute() {
                return None;
            }
            Some(match key {
                "TYLE_AOT_CACHE" => base,
                "HOME" => base.join(".cache/tyle/aot"),
                _ => base.join("tyle/aot"),
            })
        })
        .ok_or_else(|| io::Error::other("set TYLE_AOT_CACHE to an absolute private directory"))?;
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

// Preserve both the path and mtime for Zig's object cache. Concurrent builds
// publish complete files and never modify an input in use by another compiler.
fn source(dir: &Path, name: &str, text: &str) -> io::Result<PathBuf> {
    let ext = if name == "header" { "h" } else { "c" };
    let path = dir.join(format!("{name}-{:x}.{ext}", Sha256::digest(text)));
    let matches = || fs::read(&path).is_ok_and(|b| b == text.as_bytes());
    if !matches() {
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = file.write_all(text.as_bytes());
        drop(file);
        if let Err(err) = result.and_then(|_| fs::rename(&tmp, &path)) {
            let _ = fs::remove_file(&tmp);
            if !matches() {
                return Err(err);
            }
        }
    }
    Ok(path)
}

pub(crate) fn output(
    code: &super::Program,
    binary: Option<&Path>,
    target: Option<&str>,
    bindings: &super::Bindings,
    link: Option<&mut crate::cargo::Link>,
) -> io::Result<()> {
    let mut header = include_str!("runtime.h").replace("// STC_HEADERS", include_str!("stc.h"));
    if code.rust.is_some() || !bindings.cleanups.is_empty() {
        header.insert_str(0, "#define TY_DEFER\n");
    }
    if code.rust.is_some() {
        header.insert_str(0, "#define TY_RUST\n");
        if let Some(r) = &bindings.rust
            && r.provider_count() > 0
        {
            header.insert_str(
                0,
                &format!("#define TY_PROVIDER_COUNT {}\n", r.provider_count()),
            );
        }
        if let Some(r) = &bindings.rust
            && r.sites > 0
        {
            header.insert_str(0, &format!("#define TY_SELECT_SITES {}\n", r.sites));
        }
    }
    let ffi = bindings.preamble();
    let runtime = runtime(code.case);
    let Some(path) = binary else {
        let mut stdout = io::stdout().lock();
        for part in [&header[..], &runtime, &ffi, &code.entry]
            .into_iter()
            .chain(code.functions.iter().map(String::as_str))
        {
            stdout.write_all(part.as_bytes())?;
        }
        return Ok(());
    };
    if path.extension().is_some_and(|x| x == "tyl") {
        return Err(io::Error::other("refusing to overwrite a Tyle source file"));
    }
    let dir = cache_dir()?;
    let compiler = || {
        let mut zig = Command::new(crate::zig());
        zig.args(["cc", "-O2", "-g0", "-std=c11", "-ffp-contract=off"]);
        if let Some(t) = target {
            zig.args(["-target", t]);
        }
        zig
    };
    let mut zig = compiler();
    if code.rust.is_some() {
        let bits = target
            .and_then(target_width)
            .unwrap_or(Target::HOST.pointer)
            .bits();
        let unit = format!(
            "{header}{runtime}{ffi}\n_Static_assert(sizeof(void*)*8 == {bits}, \"target pointer width mismatch\");\n{}{}",
            code.entry,
            code.functions.concat()
        );
        let main = source(&dir, "rust", &unit)?;
        if let Some(link) = link {
            // Cargo can archive separate objects even on targets without -r.
            link.library_dirs.clone_from(&bindings.library_dirs);
            link.libraries.clone_from(&bindings.libraries);
            for (i, input) in std::iter::once(&main).chain(&bindings.sources).enumerate() {
                let object = if i == 0 {
                    path.to_owned()
                } else {
                    path.with_extension(format!("ffi{i}.o"))
                };
                let dep = object.with_extension("d");
                let mut cc = compiler();
                bindings.includes(&mut cc);
                cc.args(["-c", "-fPIC", "-MMD", "-MT", "input", "-MF"])
                    .arg(&dep)
                    .arg(input);
                finish(cc, &object)?;
                link.track(&dep, &main)?;
                if i != 0 {
                    link.objects.push(object);
                }
            }
            return Ok(());
        }
        bindings.includes(&mut zig);
        if bindings.sources.is_empty() {
            zig.arg("-c");
        } else {
            zig.args(["-r", "-nostdlib"]);
        }
        zig.arg("-fPIC").arg(main).args(&bindings.sources);
    } else {
        let common = source(&dir, "header", &format!("#define TY_SPLIT\n{header}"))?;
        let include = format!(
            "#include \"{}\"\n",
            common.file_name().unwrap().to_str().unwrap()
        );
        let rt = source(&dir, "runtime", &format!("{include}{runtime}"))?;
        let bits = target
            .and_then(target_width)
            .unwrap_or(Target::HOST.pointer)
            .bits();
        let mut entry = format!(
            "{include}{ffi}_Static_assert(sizeof(void*)*8 == {bits}, \"target pointer width mismatch\");\n{}",
            code.entry
        );
        let mut parts = Vec::new();
        // Bound compiler process fan-out for larger modules. Leave small
        // applications in one unit to let Clang inline the dispatch switch.
        if code.functions.len() <= 16 {
            for f in &code.functions {
                entry.push_str(f);
            }
        } else {
            for batch in code
                .functions
                .chunks(code.functions.len().div_ceil(12).max(16))
            {
                let mut unit = format!("{include}{ffi}extern const char *const ty_names[];\n");
                for f in batch {
                    unit.push_str(f);
                }
                parts.push(source(&dir, "functions", &unit)?);
            }
        }
        let app = source(&dir, "program", &entry)?;
        zig.arg(rt).arg(app).args(parts);
        bindings.link(&mut zig);
        zig.arg("-lm");
    }
    finish(zig, path)
}

fn finish(mut zig: Command, path: &Path) -> io::Result<()> {
    let status = zig
        .arg("-o")
        .arg(std::path::absolute(path)?)
        .status()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot start zig cc: {e}")))?;
    if !status.success() {
        return Err(io::Error::other(format!("zig cc failed ({status})")));
    }
    Ok(())
}

// Use exactly the VM's scalar mappings, independent of the target C locale.
// Only generate the tables referenced by the selected entry points.
fn runtime(case: [bool; 2]) -> String {
    use std::fmt::Write as _;
    let mut src = concat!(
        include_str!("runtime.inc"),
        "\n",
        include_str!("library.inc")
    )
    .to_owned();
    if !case.contains(&true) {
        return src;
    }
    src.push_str("static const struct { uint32_t key, start, len; } ty_cases[]={\n");
    let mut data = String::new();
    for (direction, used) in case.into_iter().enumerate() {
        if !used {
            continue;
        }
        for c in char::MIN..=char::MAX {
            let start = data.len();
            if direction == 0 {
                data.extend(c.to_lowercase());
            } else {
                data.extend(c.to_uppercase());
            }
            if data[start..].starts_with(c) && data.len() - start == c.len_utf8() {
                data.truncate(start);
                continue;
            }
            writeln!(
                src,
                "{{{},{start},{}}},",
                c as usize | (direction << 21),
                data.len() - start
            )
            .unwrap();
        }
    }
    src.push_str("};\nstatic const unsigned char ty_case_bytes[]={\n");
    for chunk in data.as_bytes().chunks(32) {
        for b in chunk {
            write!(src, "{b},").unwrap();
        }
        src.push('\n');
    }
    src.push_str("};\n");
    src.push_str(include_str!("case.inc"));
    src
}
