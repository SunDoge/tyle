use super::*;
use codespan_reporting::{
    diagnostic::{Diagnostic as DisplayDiagnostic, Label},
    files::SimpleFile,
    term,
};
use tyle_analysis::{Analysis, Finding};

pub(super) fn run(
    opt: &Options,
    bytes: &[u8],
    index: &tyle_compiler::ProjectIndex,
    module: &VerifiedModule,
) -> ExitCode {
    let errors = if opt.deny_host.is_empty() {
        vec![]
    } else {
        let analysis = match Analysis::new(module, &[]) {
            Ok(value) => value,
            Err(d) => return report(opt, bytes, d),
        };
        analysis.denied_hosts(&opt.deny_host.iter().map(String::as_str).collect())
    };
    let warnings = tyle_analysis::lints(index);
    let failed = !errors.is_empty() || opt.strict && !warnings.is_empty();
    let error_count = errors.len();
    // Keep policy errors visible even on very noisy inputs.
    for (i, finding) in errors.into_iter().chain(warnings).take(100).enumerate() {
        emit(opt, bytes, finding, i < error_count || opt.strict);
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn emit(opt: &Options, bytes: &[u8], f: Finding, error: bool) {
    let fallback = opt.path.to_string_lossy();
    let (path, bytes, Span { start, end }) = opt
        .project
        .locate(f.span)
        .unwrap_or((&fallback, bytes, f.span));
    let severity = if error { "error" } else { "warning" };
    if opt.json {
        eprintln!(
            "{}",
            serde_json::json!({"file":path,"code":f.code,"message":f.message,"severity":severity,"start":start,"end":end})
        );
        return;
    }
    let d = if error {
        DisplayDiagnostic::error()
    } else {
        DisplayDiagnostic::warning()
    }
    .with_code(f.code)
    .with_message(&f.message)
    .with_label(Label::primary((), start..end));
    if let Ok(src) = std::str::from_utf8(bytes)
        && let Some(label) = src.get(start..end)
        && label.len() <= 4096
        && src[..start]
            .rsplit_once('\n')
            .map_or(start, |(_, s)| s.len())
            <= 4096
        && src[end..]
            .split('\n')
            .next()
            .is_some_and(|s| s.len() <= 4096)
        && !src.contains('\x1b')
        && let Ok(text) =
            term::emit_into_string(&Default::default(), &SimpleFile::new(path, src), &d)
    {
        eprint!("{text}");
    } else {
        let (line, column) = location(bytes, start);
        eprintln!(
            "{path}:{line}:{column}: {severity}[{}] {}",
            f.code, f.message
        );
    }
}
