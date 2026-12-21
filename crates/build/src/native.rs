use crate::aot;
use std::path::Path;
use tyle_compiler::Diagnostic;
use tyle_ir::{Span, VerifiedModule};

/// Lower a verified module to C. Set `output` to invoke Zig CC, or leave it
/// unset to stream the C translation unit to stdout.
pub struct Native<'a> {
    pub output: Option<&'a Path>,
    pub target: Option<&'a str>,
    pub fuel: u64,
    pub routes: &'a [String],
    pub ffi: Option<&'a Path>,
    pub rust_out: Option<&'a Path>,
    pub exports: &'a [String],
}

fn error(code: &'static str, message: impl ToString) -> Diagnostic {
    Diagnostic {
        code,
        message: message.to_string().into(),
        span: Span::default(),
    }
}

impl Native<'_> {
    pub fn compile(&self, module: &VerifiedModule) -> Result<(), Diagnostic> {
        self.compile_with_types(module, &[])
    }

    /// Compile with application-owned Rust boundary types, as in Builder::rust_type.
    pub fn compile_with_types(
        &self,
        module: &VerifiedModule,
        mappings: &[(String, String)],
    ) -> Result<(), Diagnostic> {
        let name = self.rust_out.and_then(Path::file_stem).unwrap_or_default();
        self.compile_inner(module, name.as_encoded_bytes(), mappings, None)
    }

    pub(crate) fn compile_inner(
        &self,
        module: &VerifiedModule,
        namespace: &[u8],
        mappings: &[(String, String)],
        link: Option<&mut crate::cargo::Link>,
    ) -> Result<(), Diagnostic> {
        if self.rust_out.is_some() && !self.routes.is_empty()
            || self.rust_out.is_none() && (!self.exports.is_empty() || !mappings.is_empty())
            || self
                .target
                .is_some_and(|t| self.output.is_none() || aot::target_width(t).is_none())
            || self.rust_out.is_some_and(|p| {
                p.extension().is_none_or(|ext| ext != "rs") || Some(p) == self.output
            })
        {
            return Err(error("E400", "incompatible native output options"));
        }
        let mut bindings = aot::Bindings::read(self.ffi).map_err(|e| error("E411", e))?;
        let code = aot::emit(
            module,
            self.routes,
            self.fuel,
            &mut bindings,
            self.rust_out.map(|_| self.exports),
            namespace,
            mappings,
        )?;
        aot::output(&code, self.output, self.target, &bindings, link)
            .map_err(|e| error("E402", e))?;
        if let (Some(path), Some(rs)) = (self.rust_out, code.rust) {
            std::fs::write(path, rs)
                .map_err(|e| error("E402", format!("{}: {e}", path.display())))?;
        }
        Ok(())
    }
}
