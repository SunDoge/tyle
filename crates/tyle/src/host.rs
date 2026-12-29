//! Convenience layer for standalone calls. Stateful users can still supply
//! their own runtime, allocator and workspace through Module and Vm.
use super::*;
use vm::{Frame, Slot};

/// Shared by function and trait exports. Rust patterns may use Tyle keywords.
#[doc(hidden)]
pub fn export_params(args: &[(&str, String, &str)], method: bool) -> (String, String) {
    let mut names = std::collections::BTreeSet::new();
    let mut params = String::new();
    let mut inputs = String::new();
    for (i, (label, ty, default)) in args.iter().enumerate() {
        let mut name = if tyle_compiler::is_identifier(label)
            && !matches!(*label, "usize" | "isize" | "host_receiver" | "self")
        {
            (*label).to_owned()
        } else {
            format!("arg{i}")
        };
        while !names.insert(name.clone()) {
            name.push('_');
        }
        if method || i > 0 {
            params.push(',');
        }
        params.push_str(&name);
        params.push(':');
        params.push_str(ty);
        params.push_str(default);
        if method {
            inputs.push(',');
            inputs.push_str(&name);
        }
    }
    (params, inputs)
}

#[derive(Debug, snafu::Snafu)]
pub enum BindError {
    #[cfg(feature = "jit")]
    #[snafu(display("JIT compilation failed for {name}: {message}"))]
    Jit { name: String, message: String },
    #[snafu(display("Cannot read {}: {source}", path.display()))]
    File {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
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

type Install = dyn Fn(&Module, &mut Runtime) -> Result<(), Trap> + Send + Sync;
/// A declaration paired with its explicit capability grant.
pub struct Binding {
    declaration: String,
    types: Box<dyn Fn(&mut Declarations) + Send + Sync>,
    install: Box<Install>,
}
impl Binding {
    pub fn declaration(&self) -> &str {
        &self.declaration
    }
    #[doc(hidden)]
    pub fn new(
        declaration: String,
        types: impl Fn(&mut Declarations) + Send + Sync + 'static,
        install: impl Fn(&Module, &mut Runtime) -> Result<(), Trap> + Send + Sync + 'static,
    ) -> Self {
        Self {
            declaration,
            types: Box::new(types),
            install: Box::new(install),
        }
    }
}

/// Build a typed module without manually concatenating imports or allocating slots.
#[must_use]
pub struct Host {
    pub(crate) fs: Option<Arc<dyn vfs::Vfs>>,
    #[cfg(feature = "jit")]
    pub(crate) jit: Option<host_jit::Plan>,
    types: Declarations,
    imports: Vec<Binding>,
    depth: usize,
    pub(crate) limits: vm::Limits,
    step_limit: usize,
    tasks: usize,
    fuel: u64,
    compact: bool,
    invalid: Option<String>,
}
pub(crate) fn virtual_path(path: &std::path::Path) -> Result<&str, BindError> {
    path.to_str().ok_or_else(|| BindError::File {
        path: path.into(),
        source: std::io::ErrorKind::InvalidInput.into(),
    })
}
fn check_source_size(size: usize) -> Result<(), BindError> {
    if size > MAX_BYTES {
        return Err(Diagnostic {
            code: "E002",
            message: "compiler limit exceeded".into(),
            span: Default::default(),
        }
        .into());
    }
    Ok(())
}

impl Default for Host {
    fn default() -> Self {
        Self {
            #[cfg(feature = "jit")]
            jit: None,
            fs: None,
            types: Declarations::default(),
            imports: vec![],
            depth: 64,
            limits: vm::Limits::default(),
            tasks: 8,
            step_limit: 512,
            fuel: 1_000_000,
            compact: false,
            invalid: None,
        }
    }
}
impl Host {
    pub fn new() -> Self {
        Self::default()
    }
    /// Per-call default for Workspace::call and Workspace::call_async.
    pub fn fuel(mut self, fuel: u64) -> Self {
        self.fuel = fuel;
        self
    }
    /// Heap arenas only. Stack, compiler and Rust allocations are separate.
    pub fn heap_limits(mut self, limits: vm::Limits) -> Self {
        self.limits = limits;
        self
    }
    /// Incremental sweep size, clamped to 64..=512 cells.
    pub fn gc_step_limit(mut self, cells: usize) -> Self {
        self.step_limit = cells;
        self
    }
    /// Includes the entry task. Tasks share the configured stack.
    pub fn task_limit(mut self, tasks: usize) -> Self {
        self.tasks = tasks;
        self
    }
    pub fn load(mut self, source: &str) -> Result<Workspace, BindError> {
        self.compact = true;
        Ok(self.compile(source)?.workspace()?)
    }
    /// Replace the source provider only. Loading a script grants no runtime I/O.
    pub fn vfs(mut self, fs: impl vfs::Vfs + 'static) -> Self {
        self.fs = Some(Arc::new(fs));
        self
    }

    pub(crate) fn build_vfs(
        mut self,
        project: &mut Project,
        compiler: &extension::Compiler,
        path: &str,
    ) -> Result<(Script, extension::Artifacts), BindError> {
        let fs = self.fs.take().ok_or(Trap::InvalidHandle)?;
        self.types.text.clear();
        for declaration in &self.types.public {
            self.types.text.push_str(&declaration());
            self.types.text.push('\n');
        }
        let sdk = self.input("")?;
        let mut loader = vfs::VfsLoader::new(fs.as_ref(), path).with_sdk(&sdk);
        let (verified, artifacts) = compiler.compile_project(project, "local", &mut loader)?;
        Ok((self.link(verified)?, artifacts))
    }
    /// The host reads one bounded UTF-8 module. Scripts gain no file access.
    pub fn load_file(self, path: impl AsRef<std::path::Path>) -> Result<Workspace, BindError> {
        let path = path.as_ref();
        if self.fs.is_some() {
            let mut host = self;
            host.compact = true;
            let (script, _) = host.build_vfs(
                &mut Project::default(),
                &extension::Compiler::default(),
                virtual_path(path)?,
            )?;
            return Ok(script.workspace()?);
        }
        self.load(&Self::read_source(path)?)
    }
    pub(crate) fn read_source(path: &std::path::Path) -> Result<String, BindError> {
        use std::io::Read;
        let error = |source| BindError::File {
            path: path.to_owned(),
            source,
        };
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(error)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        check_source_size(bytes.len())?;
        String::from_utf8(bytes)
            .map_err(|e| error(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))
    }
    pub fn stack_depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }
    /// Include argument and result types from a `#[tyle::import]` group in
    /// the generated SDK. This grants no access to Rust functions.
    pub fn imports<I: Imports>(mut self) -> Self {
        I::collect_types(&mut self.types);
        self
    }
    /// Add a type used only by script entry points.
    pub fn ty<T: Tyle>(mut self) -> Self {
        self.types.add::<T>();
        self
    }
    /// Route print and println to a writer shared by all sessions.
    pub fn stdout(self, writer: impl std::io::Write + Send + 'static) -> Self {
        self.output(
            vm::OutputStream::Stdout,
            Arc::new(std::sync::Mutex::new(writer)),
        )
    }
    /// Route eprint and eprintln independently from standard output.
    pub fn stderr(self, writer: impl std::io::Write + Send + 'static) -> Self {
        self.output(
            vm::OutputStream::Stderr,
            Arc::new(std::sync::Mutex::new(writer)),
        )
    }
    /// Install an existing shared sink, for example an Arc<Mutex<Vec<u8>>>.
    pub fn output(self, stream: vm::OutputStream, writer: vm::OutputWriter) -> Self {
        self.output_with_flush(stream, writer, vm::OutputFlush::Always)
    }
    pub fn output_with_flush(
        self,
        stream: vm::OutputStream,
        writer: vm::OutputWriter,
        flush: vm::OutputFlush,
    ) -> Self {
        self.export(Binding::new(
            String::new(),
            |_| {},
            move |module, runtime| {
                runtime.grant_output_with_flush(module.registry(), stream, writer.clone(), flush);
                Ok(())
            },
        ))
    }

    /// Register an explicit group of imports with their individual fuel costs.
    pub fn exports(self, bindings: impl IntoIterator<Item = Binding>) -> Self {
        bindings.into_iter().fold(self, Self::export)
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
    fn validate_bindings(&self) -> Result<(), BindError> {
        if let Some(name) = &self.invalid {
            return Err(BindError::InvalidName { name: name.clone() });
        }
        if let Some(name) = &self.types.conflict {
            return Err(BindError::TypeConflict { name: name.clone() });
        }
        Ok(())
    }
    fn append_sdk(&self, input: &mut String) -> Result<(), BindError> {
        self.validate_bindings()?;
        if !self.types.text.is_empty() || !self.imports.is_empty() {
            if !input.is_empty() {
                input.push('\n');
            }
            input.push_str(&self.types.text);
            for binding in &self.imports {
                input.push_str(&binding.declaration);
                input.push('\n');
            }
        }
        check_source_size(input.len())
    }
    /// Emit a standalone, checked .tyl prelude containing only granted imports.
    pub fn sdk(&self) -> Result<String, BindError> {
        let mut source = String::new();
        self.append_sdk(&mut source)?;
        let module = Module::compile(&source)?;
        for check in &self.types.checks {
            check(module.registry())?;
        }
        Ok(source)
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
        self.compile_with(&extension::Compiler::default(), source)
            .map(|(script, _)| script)
    }

    /// Use registered compiler extensions with the same type and grant checks.
    pub fn compile_with(
        self,
        compiler: &extension::Compiler,
        source: &str,
    ) -> Result<(Script, extension::Artifacts), BindError> {
        let (script, artifacts) = self.build(compiler, source)?;
        script.runtime()?;
        Ok((script, artifacts))
    }

    pub(crate) fn build(
        self,
        compiler: &extension::Compiler,
        source: &str,
    ) -> Result<(Script, extension::Artifacts), BindError> {
        let input = self.input(source)?;
        let (verified, artifacts) = compiler.compile(input)?;
        Ok((self.attach(verified)?, artifacts))
    }

    /// Reuse compilation across edits. Host grants are linked anew each time.
    #[cfg(feature = "incremental")]
    pub fn compile_with_in(
        self,
        project: &mut crate::Project,
        compiler: &extension::Compiler,
        source: &str,
    ) -> Result<(Script, extension::Artifacts), BindError> {
        let input = self.input(source)?;
        let (verified, artifacts) = compiler.compile_in(project, input)?;
        Ok((self.link(verified)?, artifacts))
    }

    fn input(&self, source: &str) -> Result<String, BindError> {
        if self.depth == 0 {
            return Err(Trap::StackLimit.into());
        }
        // Keep diagnostics in the user's original byte coordinates.
        check_source_size(source.len())?;
        let mut input = source.to_owned();
        self.append_sdk(&mut input)?;
        Ok(input)
    }

    /// Attach explicit grants to an already verified module. The source must
    /// include its own SDK declarations. All links are checked before return.
    pub fn link(self, verified: vm::VerifiedModule) -> Result<Script, BindError> {
        let script = self.attach(verified)?;
        script.runtime()?;
        Ok(script)
    }

    fn attach(self, verified: vm::VerifiedModule) -> Result<Script, BindError> {
        self.validate_bindings()?;
        if self.depth == 0 {
            return Err(Trap::StackLimit.into());
        }
        let grants: Vec<_> = self.imports.into_iter().map(|b| b.install).collect();
        // Compile before packing the IR to avoid retaining an expanded copy.
        #[cfg(feature = "jit")]
        let jit = host_jit::Entries::compile(self.jit, &verified, self.depth)?;
        let module = Module::from_verified(if self.compact {
            verified.compact_ir()
        } else {
            verified
        });
        for check in self.types.checks {
            check(module.registry())?;
        }
        if !(1..=vm::MAX_TASKS).contains(&self.tasks) {
            return Err(Trap::TaskLimit.into());
        }
        let slots = module.slots_for_depth(self.depth).ok_or(Trap::SlotLimit)?;
        let script = Script {
            #[cfg(feature = "jit")]
            jit,
            module,
            grants: grants.into(),
            slots,
            depth: self.depth,
            limits: self.limits,
            tasks: self.tasks,
            step_limit: self.step_limit,
            fuel: self.fuel,
        };
        Ok(script)
    }
}

/// Reuses verified code. Each invocation gets an independent heap and stack.
#[derive(Clone)]
pub struct Script {
    #[cfg(feature = "jit")]
    jit: host_jit::Entries,
    module: Module,
    grants: Arc<[Box<Install>]>,
    slots: usize,
    depth: usize,
    limits: vm::Limits,
    step_limit: usize,
    tasks: usize,
    pub(crate) fuel: u64,
}
fn buffer<T: Default + Clone>(len: usize) -> Result<Vec<T>, Failure> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| failure(Trap::OutOfMemory))?;
    buf.resize(len, T::default());
    Ok(buf)
}
impl Script {
    /// Generated code size, or None for an interpreted entry.
    #[cfg(feature = "jit")]
    pub fn jit_code_bytes(&self, name: &str) -> Option<usize> {
        self.jit.get(name).map(jit::Executable::code_bytes)
    }

    pub fn module(&self) -> &Module {
        &self.module
    }
    pub(crate) fn grants(
        &self,
        mut runtime: Runtime<'static>,
    ) -> Result<Runtime<'static>, Failure> {
        runtime.heap.set_gc_step_limit(self.step_limit);
        for install in self.grants.iter() {
            install(&self.module, &mut runtime).map_err(failure)?;
        }
        Ok(runtime)
    }
    fn runtime(&self) -> Result<Runtime<'static>, Failure> {
        let runtime = self.grants(Runtime::new(self.limits))?;
        runtime.check_links(&self.module)?;
        Ok(runtime)
    }
    pub(crate) fn stack(&self) -> Result<(Vec<Slot>, Vec<Frame>), Failure> {
        Ok((buffer(self.slots)?, buffer(self.depth)?))
    }

    fn vm<'a>(
        &'a self,
        slots: &'a mut [Slot],
        frames: &'a mut [Frame],
    ) -> Result<Vm<'a, 'static>, Failure> {
        let mut vm = Vm::with_runtime(&self.module, slots, frames, self.runtime()?);
        vm.set_task_limit(self.tasks).map_err(failure)?;
        Ok(vm)
    }

    /// Reserve stack storage once, then start independent sessions on it.
    pub fn workspace(&self) -> Result<Workspace, Failure> {
        let (slots, frames) = self.stack()?;
        Ok(Workspace {
            script: self.clone(),
            slots,
            frames,
        })
    }

    pub fn call<R: for<'h> Read<'h>>(
        &self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<R, Failure> {
        let entry = self.module.function::<_, R>(name).map_err(failure)?;
        let (mut slots, mut frames) = self.stack()?;
        let mut vm = self.vm(&mut slots, &mut frames)?;
        self.invoke(&entry, &mut vm, args, fuel)
    }

    fn invoke<A: Arguments, R: for<'h> Read<'h>>(
        &self,
        entry: &Callback<A, R>,
        vm: &mut Vm,
        args: A,
        fuel: u64,
    ) -> Result<R, Failure> {
        #[cfg(feature = "jit")]
        if let Some((name, params, result)) = self.module.signature(entry.id)
            && let Some(code) = self.jit.get(name)
            && vm.profile().is_none()
        {
            let values = entry.prepare(vm, args)?;
            vm.runtime.check_links(&self.module)?;
            let args = values.as_ref();
            if args.len() != params.len() || args.iter().zip(params).any(|(v, t)| v.ty() != *t) {
                return Err(failure(Trap::SignatureMismatch));
            }
            let value = code.call(args, fuel)?;
            if value.ty() != result {
                return Err(failure(Trap::SignatureMismatch));
            }
            return R::read(Input::new(&self.module, &vm.runtime.heap, value)).map_err(failure);
        }
        entry.call(vm, args, fuel)
    }

    pub async fn call_async<R: for<'h> Read<'h>>(
        &self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<R, Failure> {
        let entry = self.module.function::<_, R>(name).map_err(failure)?;
        let (mut slots, mut frames) = self.stack()?;
        let mut vm = self.vm(&mut slots, &mut frames)?;
        entry.call_async(&mut vm, args, fuel).await
    }
}

/// Reusable slots and frames, sized for one compiled script.
pub struct Workspace {
    script: Script,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
}

impl Workspace {
    /// Generated code size, or None for an interpreted entry.
    #[cfg(feature = "jit")]
    pub fn jit_code_bytes(&self, name: &str) -> Option<usize> {
        self.script.jit_code_bytes(name)
    }

    /// Reuse stack storage with a fresh heap and fresh grants per call.
    pub fn call<R: for<'h> Read<'h>>(
        &mut self,
        name: &str,
        args: impl Arguments,
    ) -> Result<R, Failure> {
        let fuel = self.script.fuel;
        self.session()?.call(name, args, fuel)
    }
    pub async fn call_async<R: for<'h> Read<'h>>(
        &mut self,
        name: &str,
        args: impl Arguments,
    ) -> Result<R, Failure> {
        let fuel = self.script.fuel;
        self.session()?.call_async(name, args, fuel).await
    }
    pub fn stack_bytes(&self) -> usize {
        std::mem::size_of_val(self.slots.as_slice()) + std::mem::size_of_val(self.frames.as_slice())
    }

    /// Start an isolated VM with no imports granted. Use session() when
    /// intentionally installing this script's configured host bindings.
    pub fn isolate(&mut self) -> Result<Isolate<'_>, Failure> {
        let mut runtime = Runtime::new(self.script.limits);
        runtime.heap.set_gc_step_limit(self.script.step_limit);
        runtime.check_links(&self.script.module)?;
        let mut vm = Vm::with_runtime(
            &self.script.module,
            &mut self.slots,
            &mut self.frames,
            runtime,
        );
        vm.set_task_limit(self.script.tasks).map_err(failure)?;
        Ok(Isolate {
            script: &self.script,
            vm,
            message_limits: MessageLimits::default(),
        })
    }

    /// A new session resets heap and host closures without reallocating the stack.
    pub fn session(&mut self) -> Result<Session<'_>, Failure> {
        let vm = self.script.vm(&mut self.slots, &mut self.frames)?;
        Ok(Session {
            script: &self.script,
            message_limits: MessageLimits::default(),
            vm,
        })
    }
}

/// Calls within a session share a VM. Each still has its own fuel budget.
pub struct Isolate<'a> {
    pub(crate) message_limits: MessageLimits,
    pub(crate) script: &'a Script,
    pub(crate) vm: Vm<'a, 'static>,
}
/// An isolate with the host bindings selected by Workspace::session.
pub use Isolate as Session;
impl Isolate<'_> {
    /// Offer idle time between calls without triggering a full collection.
    pub fn gc_step(&mut self, cells: usize) -> vm::GcStep {
        self.vm.runtime.gc_step(&[], cells)
    }
    /// Trace and compact at a host-selected safe point between calls.
    pub fn collect(&mut self) {
        self.vm.runtime.collect(&[]);
    }
    pub fn set_profiling(&mut self, enabled: bool) {
        self.vm.set_profiling(enabled);
    }
    pub fn profile(&self) -> Option<Profile> {
        self.vm.profile()
    }
    pub fn call<R: for<'h> Read<'h>>(
        &mut self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<R, Failure> {
        let entry = self.script.module.function::<_, R>(name).map_err(failure)?;
        self.prepare_input();
        self.script.invoke(&entry, &mut self.vm, args, fuel)
    }
    pub async fn call_async<R: for<'h> Read<'h>>(
        &mut self,
        name: &str,
        args: impl Arguments,
        fuel: u64,
    ) -> Result<R, Failure> {
        let entry = self.script.module.function::<_, R>(name).map_err(failure)?;
        self.prepare_input();
        entry.call_async(&mut self.vm, args, fuel).await
    }
}

impl Host {
    /// Declare a snapshot and pure descriptor constructors. No instance or grant is stored.
    pub fn model<M: Model>(mut self) -> Self {
        use std::fmt::Write;
        self.types.add::<M::Snapshot>();
        self.types.add::<M::Action>();
        self.types.add::<M::Widget>();
        let snapshot = M::Snapshot::name();
        let model = std::any::type_name::<M>();
        if let Some(old) = self.types.seen.insert(format!("impl {snapshot}"), model) {
            if old != model {
                self.types.conflict = Some(M::NAME.into());
            }
            return self;
        }
        let sdk = &mut self.types.text;
        if !M::METHODS.is_empty() {
            writeln!(sdk, "impl {snapshot} {{").unwrap();
            for m in M::METHODS {
                let args: Vec<_> = m.args.iter().map(|(n, t)| (*n, t(), "")).collect();
                let (params, inputs) = export_params(&args, true);
                let payload = inputs
                    .strip_prefix(',')
                    .map(|names| format!("({names})"))
                    .unwrap_or_default();
                writeln!(
                    sdk,
                    "fn {}(self{params})->{} {{ .{}{payload} }}",
                    m.name, m.output, m.variant
                )
                .unwrap();
            }
            sdk.push_str("}\n");
        }
        self
    }
}
