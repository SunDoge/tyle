//! Optional synchronous reactive state. Script callbacks use ordinary Tyle
//! frames and share the caller's fuel. No scheduler or VM reentry is needed.
use super::*;
use std::sync::Mutex;
mod pool;

/// Append the library so source byte offsets in the user's code stay intact.
pub fn compile(source: &str) -> Result<Module, Diagnostic> {
    if source.len() > MAX_BYTES {
        return Module::compile(source);
    }
    Module::compile(with_library(source))
}

fn with_library(source: &str) -> String {
    let mut code = source.to_owned();
    code.push('\n');
    code.push_str(include_str!("base.tyl"));
    code.push_str(include_str!("graph.tyl"));
    for (name, variant, default) in [
        ("i64", "Int", "0"),
        ("bool", "Flag", "false"),
        ("str", "Text", "\"\""),
        ("f64", "Real", "0.0"),
    ] {
        let suffix = if name == "i64" {
            String::new()
        } else {
            format!("_{name}")
        };
        for template in [include_str!("typed.tyl"), include_str!("graph_typed.tyl")] {
            code.push_str(
                &template
                    .replace("_TYPE", name)
                    .replace("_NAME", name)
                    .replace("_SUFFIX", &suffix)
                    .replace("_VARIANT", variant)
                    .replace("_DEFAULT", default),
            );
        }
    }
    code
}

/// Owns one VM and one graph. Register other host imports before wrapping.
pub struct ReactiveVm<'a, 'mem> {
    vm: Vm<'a, 'mem>,
    pool: Arc<Mutex<pool::Pool>>,
}

impl<'a, 'mem> ReactiveVm<'a, 'mem> {
    /// Bound live nodes and at most eight times as many dependency edges.
    /// One synchronous task owns the tracking stack for the entire call.
    pub fn new(mut vm: Vm<'a, 'mem>, max_nodes: usize) -> Result<Self, Trap> {
        if !(1..=65536).contains(&max_nodes) {
            return Err(Trap::HeapLimit);
        }
        vm.set_task_limit(1)?;
        let pool = pool::bind(&mut vm, max_nodes)?;
        vm.runtime.link(vm.module())?;
        Ok(Self { vm, pool })
    }
    /// Trap rolls back cell edits and registrations, not external host effects.
    pub fn call(&mut self, name: &str, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        self.vm.runtime.heap.begin_cell_edits().map_err(failure)?;
        let result = self.vm.call(name, args, fuel);
        self.vm
            .runtime
            .heap
            .finish_cell_edits(result.is_ok())
            .map_err(failure)?;
        self.pool
            .lock()
            .map_err(|_| failure(Trap::HostError))?
            .finish(result.is_ok());
        result
    }
    pub fn persist(&mut self, value: Value) -> Result<Persistent<Value>, Trap> {
        self.vm.persist(value)
    }
    pub fn text(&mut self, text: &str) -> Result<Value, Trap> {
        self.vm.runtime.heap.text(text)
    }
    pub fn heap(&self) -> &Heap<'mem> {
        &self.vm.runtime.heap
    }
    /// Retain host-held values. Script storage sweeps dead keys on allocation.
    pub fn collect(&mut self, roots: &[Value]) -> Result<(), Trap> {
        self.vm.runtime.collect(roots);
        Ok(())
    }
}

/// A long-lived heap and dependency graph with a reusable, owned VM stack.
/// Each transaction can run several typed callbacks before accepting the edits.
pub struct ReactiveWorkspace {
    script: Script,
    slots: Vec<vm::Slot>,
    frames: Vec<vm::Frame>,
    runtime: Option<Runtime<'static>>,
    pool: Arc<Mutex<pool::Pool>>,
}

/// Resource policy for an isolated reactive workspace.
#[derive(Clone, Copy)]
pub struct ReactiveHeap {
    pub limits: vm::Limits,
    pub incremental: bool,
}

impl Default for ReactiveHeap {
    fn default() -> Self {
        Self {
            limits: vm::Limits::default(),
            incremental: true,
        }
    }
}

impl Host {
    pub fn compile_reactive_with(
        self,
        compiler: &extension::Compiler,
        source: &str,
        limit: usize,
    ) -> Result<(ReactiveWorkspace, extension::Artifacts), BindError> {
        let heap = ReactiveHeap {
            limits: self.limits,
            ..ReactiveHeap::default()
        };
        self.compile_reactive_with_heap(compiler, source, limit, heap)
    }

    /// Use a fresh, bounded heap for long-lived interactive sessions.
    pub fn compile_reactive_with_heap(
        self,
        compiler: &extension::Compiler,
        source: &str,
        limit: usize,
        heap: ReactiveHeap,
    ) -> Result<(ReactiveWorkspace, extension::Artifacts), BindError> {
        if source.len() > MAX_BYTES {
            return Err(Trap::HeapLimit.into());
        }
        let (script, artifacts) = self.build(compiler, &with_library(source))?;
        let (mut slots, mut frames) = script.stack()?;
        let mut runtime = Runtime::new(heap.limits);
        if !heap.incremental {
            runtime.heap.disable_incremental_gc();
        }
        let vm = Vm::with_runtime(
            script.module(),
            &mut slots,
            &mut frames,
            script.grants(runtime)?,
        );
        let ReactiveVm { vm, pool } = ReactiveVm::new(vm, limit)?;
        let runtime = Some(vm.runtime);
        Ok((
            ReactiveWorkspace {
                script,
                slots,
                frames,
                runtime,
                pool,
            },
            artifacts,
        ))
    }
}
impl ReactiveWorkspace {
    /// Perform pending heap maintenance outside script fuel. All values that
    /// survive this boundary must be persisted, as for automatic collection.
    pub fn compact_if_pending(&mut self) {
        if let Some(runtime) = &mut self.runtime
            && runtime.heap.compaction_pending()
        {
            runtime.collect(&[]);
        }
    }

    /// Returning Err rolls back Signal subscriptions and Ref writes. The host
    /// must stage any external effects until the last fallible operation.
    pub fn transaction<T, E: From<Failure>>(
        &mut self,
        run: impl FnOnce(&mut Session<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let module = self.script.module();
        let runtime = self
            .runtime
            .take()
            .ok_or_else(|| failure(Trap::HostError))?;
        let mut vm = Vm::with_runtime(module, &mut self.slots, &mut self.frames, runtime);
        vm.set_task_limit(1).map_err(failure)?;
        vm.runtime.heap.begin_cell_edits().map_err(failure)?;
        let mut session = Session {
            message_limits: MessageLimits::default(),
            script: &self.script,
            vm,
        };
        let result = run(&mut session);
        session.cancel_tasks();
        let mut runtime = std::mem::take(&mut session.vm.runtime);
        drop(session);
        let finish = runtime.heap.finish_cell_edits(result.is_ok());
        self.runtime = Some(runtime);
        self.pool
            .lock()
            .map_err(|_| failure(Trap::HostError))?
            .finish(result.is_ok());
        finish.map_err(failure)?;
        result
    }
}
impl Session<'_> {
    pub fn persist<T: vm::RootValue>(&mut self, value: T) -> Result<Persistent<T>, Failure> {
        self.vm.runtime.heap.persist(value).map_err(failure)
    }
    pub fn invoke<A: Arguments, R: for<'h> Read<'h>>(
        &mut self,
        callback: &Closure<A, R>,
        args: A,
        fuel: u64,
    ) -> Result<R, Failure> {
        callback.call(&mut self.vm, args, fuel)
    }
}
