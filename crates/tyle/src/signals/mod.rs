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
    Module::compile(code)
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
