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

// Keep verification independent of the selected runtime. Even an
// unreachable use of a disabled operation prevents linking this module.
pub(crate) fn missing_native(
    n: &Native,
    types: &Registry,
    receiver: Option<Type>,
) -> Option<&'static str> {
    use Native::*;
    match n {
        Encode(_) | Decode(..) if !cfg!(feature = "json") => Some("json"),
        Fields | Methods | Variants | Name if !cfg!(feature = "reflection") => Some("reflection"),
        Library(crate::Library::Merge) if !cfg!(feature = "collections") => Some("collections"),
        Library(_) if !cfg!(feature = "stdlib") => Some("stdlib"),
        Channel(_) | ChannelClose | CancelTask | ScopeBegin | ScopeEnd | TryWait(_)
        | ChannelSend | Recv(_) | Suspend(..) | Start(..) | Wait(_) | Cancel
            if !cfg!(feature = "tasks") =>
        {
            Some("tasks")
        }
        Get | Length
            if !cfg!(feature = "collections")
                && receiver
                    .and_then(|t| types.descriptor(t))
                    .is_some_and(|d| matches!(d.kind, Kind::Array(_) | Kind::Map(..))) =>
        {
            Some("collections")
        }
        Array(_) | Map(_) | Push | Put | Keys(_) | KeyAt | ValueAt | RefPush | RefRemoveValue
        | RefInsertUnique | CollectPush | CollectFinish
            if !cfg!(feature = "collections") =>
        {
            Some("collections")
        }
        _ => None,
    }
}

impl VerifiedModule {
    /// First Cargo feature needed to link this module, with its source location.
    pub fn missing_feature(&self) -> Option<(&'static str, Span)> {
        self.unsupported
    }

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
        let mut unsupported = None;
        for (id, f) in functions.iter().enumerate() {
            for (pc, i) in f.code.iter().enumerate() {
                if unsupported.is_none() {
                    let missing = match &i.op {
                        Op::Select(..)
                        | Op::Spawn(..)
                        | Op::Fork(..)
                        | Op::Yield(_)
                        | Op::Exchange(..)
                            if !cfg!(feature = "tasks") =>
                        {
                            Some("tasks")
                        }
                        Op::Native(_, n, args) => {
                            missing_native(n, types, args.first().map(|&r| f.regs[r]))
                        }
                        _ => None,
                    };
                    unsupported = missing.map(|feature| (feature, i.span));
                }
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
            unsupported,
            streams: streams.into(),
        }
    }
}
