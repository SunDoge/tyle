pub mod bundle;
pub mod docs;
pub mod extension;
pub mod inspect;
mod tail_recursion;
mod target;
pub mod vfs;
pub use target::{Target, Width};
mod constants;
mod constructors;
mod literals;
mod local_refs;
mod lower;
#[cfg(feature = "incremental")]
pub use lower::incremental::IncrementalStats;
mod parse;
pub use parse::project::valid as is_identifier;
pub use parse::project::{
    Loader, PackagePlan, PackageUnit, Project, ProjectIndex, Sources, TestArgument, TestCase,
};
pub use parse::source_spans;
mod pure;
pub mod reload;
use tyle_ir::{VerifiedModule as VerifiedIr, *};
use tyle_vm::{Heap, VerifiedModule, evaluate_closed, evaluate_constant};
pub const MAX_BYTES: usize = 1 << 20;
#[derive(Debug, snafu::Snafu)]
#[snafu(display("{code} {message} at bytes {}..{}", span.start, span.end))]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: std::borrow::Cow<'static, str>,
    pub span: Span,
}
impl From<VerifyError> for Diagnostic {
    fn from(error: VerifyError) -> Self {
        diag("E300", error.message, error.span)
    }
}
type Result<T> = std::result::Result<T, Diagnostic>;
fn diag(code: &'static str, message: &'static str, span: Span) -> Diagnostic {
    Diagnostic {
        code,
        message: message.into(),
        span,
    }
}
fn limit(span: Span) -> Diagnostic {
    diag("E002", "compiler limit exceeded", span)
}
/// Check a library, including modules without an entry point.
pub fn compile(bytes: &[u8]) -> Result<VerifiedModule> {
    compile_module(bytes, false, Registry::default()).map(|(module, _)| module)
}

/// Compile to verified register IR without lowering the final module for the VM.
/// Compile-time evaluation, when required, still uses a bounded interpreter.
pub fn compile_ir(bytes: &[u8]) -> Result<VerifiedIr> {
    let arena = bumpalo::Bump::new();
    let checked = parse_file(bytes, &arena, Registry::default(), Target::HOST)?;
    finish_with(checked, false, |_, _| Ok(())).map(|(ir, _)| ir)
}

/// Resolve pointer-sized integer aliases before specialization and verification.
pub fn compile_for_target(bytes: &[u8], target: Target) -> Result<VerifiedModule> {
    let arena = bumpalo::Bump::new();
    let checked = parse_file(bytes, &arena, Registry::default(), target)?;
    finish(checked, false).map(|(module, _)| module)
}

/// Compile a script and require a zero-argument main. Keep this check
/// next to the AST so diagnostics can identify the actual declaration.
pub fn compile_script(bytes: &[u8]) -> Result<VerifiedModule> {
    compile_module(bytes, true, Registry::default()).map(|(module, _)| module)
}

/// Compile a host-named and versioned unit; external IDs include both fields.
pub fn compile_named(bytes: &[u8], name: &str, version: u32) -> Result<VerifiedModule> {
    if name.is_empty() || name.len() > 256 {
        return Err(limit(Span::default()));
    }
    compile_module(bytes, false, Registry::new(name, version)).map(|(module, _)| module)
}

fn compile_module(
    bytes: &[u8],
    require_main: bool,
    registry: Registry,
) -> Result<(VerifiedModule, Option<Type>)> {
    let arena = bumpalo::Bump::new();
    finish(
        parse_file(bytes, &arena, registry, Target::HOST)?,
        require_main,
    )
}
fn parse_file<'a>(
    bytes: &'a [u8],
    arena: &'a bumpalo::Bump,
    registry: Registry,
    target: Target,
) -> Result<parse::Checked<'a>> {
    parse::module(source_text(bytes)?, arena, registry, target, None)
}
fn source_text(bytes: &[u8]) -> Result<&str> {
    if bytes.len() > MAX_BYTES {
        return Err(limit(Span::default()));
    }
    std::str::from_utf8(bytes).map_err(|e| {
        let start = e.valid_up_to();
        diag(
            "E001",
            "invalid UTF-8",
            Span {
                start,
                end: e.error_len().map_or(bytes.len(), |len| start + len),
            },
        )
    })
}
fn finish(checked: parse::Checked, require_main: bool) -> Result<(VerifiedModule, Option<Type>)> {
    finish_with(checked, require_main, |_, _| Ok(()))
        .map(|(ir, state)| (VerifiedModule::from_ir(ir), state))
}
fn finish_with(
    checked: parse::Checked,
    require_main: bool,
    inspect: impl FnOnce(&[parse::Decl], &VerifiedIr) -> Result<()>,
) -> Result<(VerifiedIr, Option<Type>)> {
    let parse::Checked {
        state,
        functions,
        types,
        ir,
        ..
    } = checked;
    if let Some(ty) = state {
        let init = functions.iter().find(|f| f.name.text == "init");
        if !init.is_some_and(|f| f.pure && f.params.is_empty() && f.result.ty == ty) {
            return Err(diag(
                "E237",
                "state requires #[pure] fn init() returning the state struct",
                init.map_or(Span::default(), |f| f.name.span),
            ));
        }
        if types
            .variant(ty, 0)
            .unwrap()
            .fields
            .iter()
            .any(|(_, t)| !t.is_numeric() && !matches!(t, Type::Bool | Type::Str | Type::Bytes))
        {
            return Err(diag(
                "E237",
                "state fields must be numeric, bool, str or bytes",
                init.unwrap().name.span,
            ));
        }
    }
    let module = constants::fold(verify_with(types, ir)?)?;
    if require_main {
        let entry = functions.iter().find(|f| f.name.text == "main");
        if entry.is_none_or(|f| f.callback.is_some() || !f.params.is_empty()) {
            return Err(diag(
                "E207",
                "run requires a zero-argument main",
                entry.map(|f| f.name.span).unwrap_or_default(),
            ));
        }
    }
    let module = literals::fold(pure::fold(&functions, module)?)?;
    let module = constructors::optimize(module);
    let module = local_refs::optimize(module);
    let module = tail_recursion::optimize(module);
    inspect(&functions, &module)?;
    Ok((module, state))
}

/// Share the unchanged module when no site matches or verification exceeds a limit.
fn apply_patches(module: VerifiedIr, patches: Vec<Option<Function>>) -> VerifiedIr {
    let fs = module.functions();
    if patches.iter().all(Option::is_none) {
        return module;
    }
    let functions = patches
        .into_iter()
        .zip(fs)
        .map(|(patch, f)| {
            patch.unwrap_or_else(|| Function {
                name: f.name.clone(),
                params: f.params,
                result: f.result,
                regs: f.regs.clone(),
                code: f.code.clone(),
            })
        })
        .collect();
    module.try_rewrite(functions)
}
