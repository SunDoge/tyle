//! Optional host-owned state. Prepare a new module and heap before swapping.
use super::Diagnostic;
#[cfg(not(feature = "incremental"))]
use super::compile_module;
use std::sync::Arc;
use tyle_vm::*;

use snafu::OptionExt;

#[derive(Debug, snafu::Snafu)]
pub enum ReloadError {
    #[snafu(context(false), display("compilation failed: {source}"))]
    Compile { source: Diagnostic },
    #[snafu(display("missing state declaration"))]
    MissingState,
    #[snafu(display("incompatible state: {name}"))]
    Incompatible { name: String },
    #[snafu(context(false), display("{source}"))]
    Trap { source: Trap },
    #[snafu(context(false), display("execution failed: {source}"))]
    Execution { source: Failure },
}

pub struct Workspace<'a> {
    pub slots: &'a mut [Slot],
    pub frames: &'a mut [Frame],
    /// Reset for each host operation. Copy and migration share one budget.
    pub fuel: u64,
}
pub struct LiveModule<'mem> {
    module: Arc<VerifiedModule>,
    // The VM owns the runtime only for the duration of call().
    runtime: Option<Runtime<'mem>>,
    input: Vec<Value>,
    state: Value,
    version: u32,
    #[cfg(feature = "incremental")]
    compiler: Option<Box<crate::Project>>,
}
impl<'mem> LiveModule<'mem> {
    pub fn module(&self) -> &Arc<VerifiedModule> {
        &self.module
    }
    pub fn runtime(&self) -> &Runtime<'mem> {
        self.runtime.as_ref().unwrap()
    }
    pub fn state(&self) -> Value {
        self.state
    }
    pub fn version(&self) -> u32 {
        self.version
    }
    pub fn collect(&mut self, other_roots: &[Value]) {
        self.runtime
            .as_mut()
            .unwrap()
            .collect_roots(other_roots.iter().copied().chain([self.state]));
    }
    pub fn text(&mut self, s: &str) -> Result<Value, Trap> {
        self.runtime.as_mut().unwrap().heap.text(s)
    }
    pub fn bytes(&mut self, b: &[u8]) -> Result<Value, Trap> {
        self.runtime.as_mut().unwrap().heap.bytes(b)
    }
    /// The host supplies a fresh runtime, including its grants and allocator.
    pub fn load(
        src: &[u8],
        configure: impl FnOnce(&VerifiedModule) -> Result<Runtime<'mem>, Trap>,
        workspace: &mut Workspace,
    ) -> Result<Self, ReloadError> {
        Self::prepare(None, src, configure, workspace)
    }
    /// Exclusive commit. The previous generation is returned to the host.
    pub fn reload(
        &mut self,
        src: &[u8],
        configure: impl FnOnce(&VerifiedModule) -> Result<Runtime<'mem>, Trap>,
        workspace: &mut Workspace,
    ) -> Result<Self, ReloadError> {
        let candidate = Self::prepare(Some(self), src, configure, workspace)?;
        Ok(std::mem::replace(self, candidate))
    }
    fn prepare(
        old: Option<&mut Self>,
        src: &[u8],
        configure: impl FnOnce(&VerifiedModule) -> Result<Runtime<'mem>, Trap>,
        w: &mut Workspace,
    ) -> Result<Self, ReloadError> {
        let version = old
            .as_deref()
            .map_or(0, Self::version)
            .checked_add(1)
            .ok_or(Trap::Overflow)?;
        // Keep the session on the live generation even if compilation or
        // migration fails. Only transfer it once the candidate is ready.
        #[cfg(feature = "incremental")]
        let mut old = old;
        #[cfg(feature = "incremental")]
        let mut initial = None;
        #[cfg(feature = "incremental")]
        let (module, state_type) = {
            let slot = old.as_deref_mut().map_or(&mut initial, |m| &mut m.compiler);
            let project = slot.get_or_insert_with(|| Box::new(crate::Project::incremental()));
            let arena = bumpalo::Bump::new();
            let checked = project.check_file(src, &arena, Registry::new("main", version), None)?;
            let (ir, state) = crate::finish_with(checked, false, |_, _| Ok(()))?;
            (project.lower_verified(ir), state)
        };
        #[cfg(not(feature = "incremental"))]
        let (module, state_type) = compile_module(src, false, Registry::new("main", version))?;
        let ty = state_type.context(MissingStateSnafu)?;
        let mut input = Vec::new();
        let arity = module
            .functions()
            .iter()
            .map(|f| f.params)
            .max()
            .unwrap_or(0);
        input
            .try_reserve_exact(arity)
            .map_err(|_| Trap::OutOfMemory)?;
        let runtime = configure(&module)?;
        runtime.check_links(&module)?;
        let mut vm = Vm::with_runtime(&module, w.slots, w.frames, runtime);
        let mut state = vm.call("init", &[], w.fuel)?;
        if let Some(old) = &old {
            let prev = old.module.registry();
            let next = module.registry();
            if prev.name(old.state.ty()) != next.name(ty) {
                return IncompatibleSnafu {
                    name: next.name(ty),
                }
                .fail();
            }
            let old_fields = &prev.variant(old.state.ty(), 0).unwrap().fields;
            let heap = &old.runtime().heap;
            let values = heap.values(old.state)?;
            // All permitted fields are one slot wide, after the struct tag.
            let mut fields = vm.runtime.heap.values(state)?[1..].to_vec();
            for (i, (name, t)) in next.variant(ty, 0).unwrap().fields.iter().enumerate() {
                let Some(j) = old_fields.iter().position(|(key, _)| key == name) else {
                    continue;
                };
                if old_fields[j].1 != *t {
                    return IncompatibleSnafu { name: name.clone() }.fail();
                }
                fields[i] = match t {
                    Type::Str => vm.runtime.heap.text(heap.as_str(values[j + 1])?)?,
                    Type::Bytes => vm.runtime.heap.bytes(heap.as_bytes(values[j + 1])?)?,
                    _ => values[j + 1],
                };
            }
            state = vm.runtime.pack(next, ty, 0, &fields)?;
        }
        let runtime = vm.runtime;
        Ok(Self {
            #[cfg(feature = "incremental")]
            compiler: old.and_then(|m| m.compiler.take()).or(initial),
            module: Arc::new(module),
            runtime: Some(runtime),
            input,
            state,
            version,
        })
    }
    /// Pass state as argument zero. Only a successful state-typed result
    /// replaces the root. Other return types are queries.
    pub fn call(
        &mut self,
        name: &str,
        args: &[Value],
        w: &mut Workspace,
    ) -> Result<Value, Failure> {
        let failure = |trap| Failure {
            trap,
            span: Span::default(),
        };
        if args.len() >= self.input.capacity() {
            return Err(failure(Trap::SignatureMismatch));
        }
        self.input.clear();
        self.input.push(self.state);
        self.input.extend_from_slice(args);
        let vm = Vm::with_runtime(
            &self.module,
            w.slots,
            w.frames,
            self.runtime.take().unwrap(),
        );
        let mut lease = Lease {
            vm: Some(vm),
            owner: &mut self.runtime,
        };
        let v = lease.vm.as_mut().unwrap().call(name, &self.input, w.fuel)?;
        if v.ty() == self.state.ty() {
            self.state = v;
        }
        Ok(v)
    }
}

// Return the runtime even if a trusted host callback unwinds.
struct Lease<'a, 'mem> {
    vm: Option<Vm<'a, 'mem>>,
    owner: &'a mut Option<Runtime<'mem>>,
}
impl Drop for Lease<'_, '_> {
    fn drop(&mut self) {
        *self.owner = self.vm.take().map(|vm| vm.runtime);
    }
}
