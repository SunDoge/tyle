use super::*;
pub fn verify(functions: Box<[Function]>) -> Result<VerifiedModule, VerifyError> {
    tyle_ir::verify(functions).map(VerifiedModule::from_ir)
}
pub fn verify_with(
    types: Registry,
    functions: Box<[Function]>,
) -> Result<VerifiedModule, VerifyError> {
    tyle_ir::verify_with(types, functions).map(VerifiedModule::from_ir)
}

impl VerifiedModule {
    /// Load trusted bytecode from the same build and reverify before execution.
    #[cfg(feature = "bytecode")]
    pub fn from_bytecode(bytes: &[u8]) -> Result<Self, ir::ImageError> {
        tyle_ir::VerifiedModule::from_bytecode(bytes).map(Self::from_ir)
    }

    pub fn try_rewrite(self, functions: Box<[Function]>) -> Self {
        Self::from_ir(self.ir.try_rewrite(functions))
    }
    /// Lower already verified register code to VM-specific dispatch and slot layouts.
    pub fn from_ir(mut ir: tyle_ir::VerifiedModule) -> Self {
        let functions = ir.functions();
        let types = ir.registry();
        let mut imports = vec![];
        for (id, f) in functions.iter().enumerate() {
            for (pc, i) in f.code.iter().enumerate() {
                if matches!(
                    i.op,
                    Op::Select(..)
                        | Op::Native(
                            _,
                            Native::Provider(..)
                                | Native::Action
                                | Native::Start(..)
                                | Native::Suspend(..)
                                | Native::Host(..)
                                | Native::Defer(..),
                            _
                        )
                ) {
                    imports.push((id, pc))
                }
            }
        }
        let mut layouts = Vec::with_capacity(functions.len());
        let mut streams = Vec::with_capacity(functions.len());
        for f in functions {
            let (layout, pinned) = bytecode::allocate(f, types);
            streams.push(bytecode::Stream::lower(f, types, &layout, &pinned));
            layouts.push(layout);
        }

        // Packed inputs only need the full instruction cache during lowering.
        ir.clear_expansion();
        Self {
            ir,
            layouts: layouts.into(),
            imports: imports.into(),
            streams: streams.into(),
        }
    }
}
