//! Host-selected compilation only. No JIT decision comes from script text.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Plan {
    engine: Box<dyn jit::Engine>,
    names: BTreeSet<String>,
}

type CodeMap = BTreeMap<String, Box<dyn jit::Executable>>;

#[derive(Clone, Default)]
pub(crate) struct Entries(Option<Arc<CodeMap>>);

impl Host {
    /// Select public synchronous entry points. Replaces any previous selection.
    /// Unsupported functions remain interpreted. Errors abort compilation.
    pub fn jit(
        mut self,
        engine: impl jit::Engine + 'static,
        functions: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.jit = Some(Plan {
            engine: Box::new(engine),
            names: functions.into_iter().map(Into::into).collect(),
        });
        self
    }
}

impl Entries {
    pub(crate) fn compile(
        plan: Option<Plan>,
        module: &ir::VerifiedModule,
        depth: usize,
    ) -> Result<Self, BindError> {
        let Some(plan) = plan else {
            return Ok(Self::default());
        };
        let mut entries = BTreeMap::new();
        for name in plan.names {
            if module.function(&name).is_none() {
                return Err(Trap::UnknownFunction.into());
            }
            if !module.registry().is_public(&name) {
                return Err(Trap::PermissionDenied.into());
            }
            // Inlining a call must not bypass a host's one-frame limit.
            if depth == 1
                && module
                    .function(&name)
                    .is_some_and(|f| f.code.iter().any(|i| matches!(i.op, ir::Op::Call(..))))
            {
                continue;
            }
            if let Some(code) =
                plan.engine
                    .compile(module, &name)
                    .map_err(|message| BindError::Jit {
                        name: name.clone(),
                        message,
                    })?
            {
                entries.insert(name, code);
            }
        }
        Ok(Self(Some(Arc::new(entries))))
    }
    pub(crate) fn get(&self, name: &str) -> Option<&dyn jit::Executable> {
        Some(&**self.0.as_ref()?.get(name)?)
    }
}
