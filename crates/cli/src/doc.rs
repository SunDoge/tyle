use super::{Options, report};
use std::{
    io::{self, Write},
    process::ExitCode,
};
use tyle_compiler::{
    Diagnostic,
    docs::{self, Documentation},
};
use tyle_vm::Span;

#[derive(serde::Serialize)]
pub(super) struct File {
    file: String,
    #[serde(flatten)]
    api: Documentation,
}

fn file(path: &str, bytes: &[u8], offset: usize) -> Result<File, Diagnostic> {
    let src = std::str::from_utf8(bytes).map_err(|e| Diagnostic {
        code: "E001",
        message: "invalid UTF-8".into(),
        span: Span {
            start: offset + e.valid_up_to(),
            end: offset + e.valid_up_to() + e.error_len().unwrap_or(0),
        },
    })?;
    let api = docs::extract(src).map_err(|mut e| {
        e.span.start += offset;
        e.span.end += offset;
        e
    })?;
    Ok(File {
        file: path.into(),
        api,
    })
}

pub(super) fn files(opt: &Options, bytes: &[u8]) -> Result<Vec<File>, Diagnostic> {
    let mut files = opt
        .project
        .sources()
        .map(|(path, source, start)| file(path, source, start))
        .collect::<Result<Vec<_>, _>>()?;
    if files.is_empty() {
        files.push(file(&opt.path.to_string_lossy(), bytes, 0)?);
    }
    Ok(files)
}

fn render(files: &[File], json: bool) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer(&mut out, files)?;
        return writeln!(out);
    }
    for file in files {
        writeln!(out, "# {}\n", file.file)?;
        if !file.api.module.is_empty() {
            writeln!(out, "{}\n", file.api.module)?;
        }
        for item in &file.api.items {
            writeln!(out, "## {}\n\n```tyl\n{}\n```\n", item.name, item.signature)?;
            if !item.docs.is_empty() {
                writeln!(out, "{}\n", item.docs)?;
            }
        }
    }
    Ok(())
}

pub(super) fn show(opt: &Options, bytes: &[u8]) -> ExitCode {
    let mut files = match files(opt, bytes) {
        Ok(files) => files,
        Err(e) => return report(opt, bytes, e),
    };
    if let Some(name) = &opt.name {
        for file in &mut files {
            file.api
                .items
                .retain(|item| item.name == *name || item.name.rsplit("::").next() == Some(name));
        }
        files.retain(|f| !f.api.items.is_empty());
        if files.is_empty() {
            return report(
                opt,
                bytes,
                Diagnostic {
                    code: "E414",
                    message: format!("unknown API {name}").into(),
                    span: Span::default(),
                },
            );
        }
    }
    match render(&files, opt.json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => report(
            opt,
            bytes,
            Diagnostic {
                code: "E413",
                message: e.to_string().into(),
                span: Span::default(),
            },
        ),
    }
}
