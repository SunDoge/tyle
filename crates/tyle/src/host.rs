//! Convenience layer for standalone calls. Stateful users can still supply
//! their own runtime, allocator and workspace through Module and Vm.
use super::*;
use std::collections::BTreeMap;
use vm::{Frame, Slot};

#[derive(Debug, snafu::Snafu)]
pub enum BindError {
    #[snafu(transparent)]
    Compile { source: Diagnostic },
    #[snafu(transparent)]
    Link { source: Failure },
    #[snafu(transparent)]
    Setup { source: Trap },
    #[snafu(display("Invalid import name {name:?}"))]
    InvalidName { name: String },
    #[snafu(display("Conflicting Rust types named {name}"))]
    TypeConflict { name: String },
}

type CheckType = fn(&Registry) -> Result<Type, Trap>;

#[doc(hidden)]
#[derive(Default)]
pub struct Declarations {
    seen: BTreeMap<String, &'static str>,
    checks: Vec<CheckType>,
    text: String,
    conflict: Option<String>,
}
impl Declarations {
    pub fn add<T: Tyle>(&mut self) {
        let declaration = T::declaration();
        if !declaration.is_empty() {
            let name = T::name();
            let rust = std::any::type_name::<T>();
            if let Some(old) = self.seen.insert(name.clone(), rust) {
                if old != rust {
                    self.conflict = Some(name);
                }
                return;
            }
            // Stop cycles before visiting children. T::ty checks the resolved
            // layout even for a type used only on the entry point.
            self.checks.push(T::ty);
            self.text.push_str(&declaration);
            self.text.push('\n');
        }
        T::dependencies(self);
    }
}

type Install = dyn Fn(&Module, &mut Runtime) -> Result<(), Trap> + Send + Sync;
/// A declaration paired with its explicit capability grant.
pub struct Binding {
    declaration: String,
    types: fn(&mut Declarations),
    install: Box<Install>,
}
impl Binding {
    #[doc(hidden)]
    pub fn new(
        declaration: String,
        types: fn(&mut Declarations),
        install: impl Fn(&Module, &mut Runtime) -> Result<(), Trap> + Send + Sync + 'static,
    ) -> Self {
        Self {
            declaration,
            types,
            install: Box::new(install),
        }
    }
}

/// Build a typed module without manually concatenating imports or allocating slots.
#[must_use]
pub struct Host {
    types: Declarations,
    imports: Vec<Binding>,
    depth: usize,
    invalid: Option<String>,
}
impl Default for Host {
    fn default() -> Self {
        Self {
            types: Declarations::default(),
            imports: vec![],
            depth: 64,
            invalid: None,
        }
    }
}
impl Host {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn stack_depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }
    /// Add a type used only by script entry points.
    pub fn ty<T: Tyle>(mut self) -> Self {
        self.types.add::<T>();
        self
    }
    /// Include an existing #[tyle::export] function via name::binding(cost).
    pub fn export(mut self, binding: Binding) -> Self {
        (binding.types)(&mut self.types);
        self.imports.push(binding);
        self
    }
    fn import<A: Arguments, R: Tyle>(
        mut self,
        name: &str,
        suspend: bool,
        install: impl Fn(&Module, &mut Runtime) -> Result<(), Trap> + Send + Sync + 'static,
    ) -> Self {
        if name.is_empty()
            || name.as_bytes()[0].is_ascii_digit()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            self.invalid = Some(name.to_owned());
            return self;
        }
        let marker = if suspend { "#[suspend] " } else { "" };
        let args = A::names()
            .iter()
            .enumerate()
            .map(|(i, n)| format!("arg{i}:{n}"))
            .collect::<Vec<_>>()
            .join(",");
        self.export(Binding::new(
            format!("{marker}import fn {name}({args})->{};", R::name()),
            |types| {
                A::collect_types(types);
                types.add::<R>();
            },
            install,
        ))
    }
    /// Each call receives a clone of the closure. Use Arc to share captured state.
    pub fn bind<A: Arguments, H: HostFn<A> + Clone>(self, name: &str, cost: u64, host: H) -> Self
    where
        H::Output: Tyle,
    {
        let key = name.to_owned();
        self.import::<A, H::Output>(name, false, move |module, runtime| {
            let params = H::parameters(module.registry())?;
            let out = H::Output::ty(module.registry())?;
            runtime.bind_registry(module.registry())?;
            let module = module.clone();
            let mut host = host.clone();
            runtime.grant(&key, &params, out, cost, move |heap, args| {
                host.start(&module, heap, args)?.write(&module, heap)
            });
            Ok(())
        })
    }
    pub fn bind_async<A: Arguments, H: HostFn<A> + Clone>(
        self,
        name: &str,
        cost: u64,
        host: H,
    ) -> Self
    where
        H::Output: Future + Send + 'static,
        <H::Output as Future>::Output: Tyle + Send + 'static,
    {
        let key = name.to_owned();
        self.import::<A, <H::Output as Future>::Output>(name, true, move |module, runtime| {
            module.register_async(runtime, &key, cost, host.clone())
        })
    }
    pub fn compile(self, source: &str) -> Result<Script, BindError> {
        if let Some(name) = self.invalid {
            return Err(BindError::InvalidName { name });
        }
        if let Some(name) = self.types.conflict {
            return Err(BindError::TypeConflict { name });
        }
        if self.depth == 0 {
            return Err(Trap::StackLimit.into());
        }
        // Keep diagnostics in the user's original byte coordinates.
        if source.len() > MAX_BYTES {
            return Err(Diagnostic {
                code: "E002",
                message: "compiler limit exceeded".into(),
                span: Default::default(),
            }
            .into());
        }
        let mut input = source.to_owned();
        if !self.types.text.is_empty() || !self.imports.is_empty() {
            input.push('\n');
        }
        input.push_str(&self.types.text);
        let mut grants = Vec::new();
        for binding in self.imports {
            input.push_str(&binding.declaration);
            input.push('\n');
            grants.push(binding.install);
        }
        let module = Module::compile(input)?;
        for check in self.types.checks {
            check(module.registry())?;
        }
        let slots = module.slots_for_depth(self.depth).ok_or(Trap::SlotLimit)?;
        let script = Script {
            module,
            grants: grants.into(),
            slots,
            depth: self.depth,
        };
        script.runtime()?;
        Ok(script)
    }
}

/// Reuses verified code. Each invocation gets an independent heap and stack.
#[derive(Clone)]
pub struct Script {
    module: Module,
    grants: Arc<[Box<Install>]>,
    slots: usize,
    depth: usize,
}
fn buffer<T: Default + Clone>(len: usize) -> Result<Vec<T>, Failure> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| failure(Trap::OutOfMemory))?;
    buf.resize(len, T::default());
    Ok(buf)
}
impl Script {
    pub fn module(&self) -> &Module {
        &self.module
    }
    fn runtime(&self) -> Result<Runtime<'static>, Failure> {
        let mut runtime = Runtime::default();
        for install in self.grants.iter() {
            install(&self.module, &mut runtime).map_err(failure)?;
        }
        runtime.check_links(&self.module)?;
        Ok(runtime)
    }
    fn workspace(&self) -> Result<(Vec<Slot>, Vec<Frame>), Failure> {
        Ok((buffer(self.slots)?, buffer(self.depth)?))
    }
    /// Reuse the same workspace, heap and grants for a batch of calls.
    pub fn with_vm<T>(
        &self,
        run: impl FnOnce(&mut Vm) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let (mut slots, mut frames) = self.workspace()?;
        let mut vm = Vm::with_runtime(&self.module, &mut slots, &mut frames, self.runtime()?);
        run(&mut vm)
    }
    pub fn call<R: for<'h> Read<'h>>(
        &self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<R, Failure> {
        let f = self.module.function::<_, R>(name).map_err(failure)?;
        self.with_vm(|vm| f.call(vm, args, fuel))
    }
    pub async fn call_async<R: for<'h> Read<'h>>(
        &self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<R, Failure> {
        let f = self.module.function::<_, R>(name).map_err(failure)?;
        let (mut slots, mut frames) = self.workspace()?;
        let mut vm = Vm::with_runtime(&self.module, &mut slots, &mut frames, self.runtime()?);
        f.call_async(&mut vm, args, fuel).await
    }
}
