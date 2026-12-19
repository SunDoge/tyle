//! Typed Rust bindings. The low-level VM remains usable without this crate.
use std::{marker::PhantomData, sync::Arc};
pub use tyle_compiler::{Diagnostic, Loader, MAX_BYTES, Project, Sources};
pub use tyle_macros::{Tyle, export};
pub use tyle_vm::{
    self as vm, Failure, Heap, HostPtr, Kind, Persistent, Profile, Registry, Runtime, Trap, Type,
    Value, Vm, WeakValue,
};
mod convert;
pub use convert::*;

#[derive(Clone)]
pub struct Module(Arc<vm::VerifiedModule>);
impl std::ops::Deref for Module {
    type Target = vm::VerifiedModule;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Module {
    pub fn compile(src: impl AsRef<[u8]>) -> Result<Self, Diagnostic> {
        tyle_compiler::compile(src.as_ref()).map(|m| Self(Arc::new(m)))
    }
    /// Compile a single module and discover its checked #[test] functions.
    /// Discovery does not run the tests. Hosts supply a VM and fuel per case.
    pub fn compile_with_tests(src: impl AsRef<[u8]>) -> Result<(Self, Vec<String>), Diagnostic> {
        let mut project = tyle_compiler::Project::default();
        let module = project.compile_file(src.as_ref(), false)?;
        let tests = project
            .tests()
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        Ok((Self(Arc::new(module)), tests))
    }

    /// Wrap a project module that has already passed bytecode verification.
    pub fn from_verified(module: vm::VerifiedModule) -> Self {
        Self(Arc::new(module))
    }

    /// Reuse checked Rust schemas while synchronously converting values from this module.
    pub fn with_schema_cache<R>(&self, convert: impl FnOnce() -> R) -> R {
        let _schemas = convert::SchemaCacheScope::new(self.registry());
        convert()
    }

    pub fn function<A: Arguments, R: Tyle>(&self, name: &str) -> Result<Callback<A, R>, Trap> {
        let id = self
            .functions()
            .iter()
            .position(|f| &*f.name == name)
            .ok_or(Trap::UnknownFunction)?;
        if !self.registry().is_public(name) {
            return Err(Trap::PermissionDenied);
        }
        let f = &self.functions()[id];
        A::check(self.registry(), &f.regs[..f.params])?;
        if f.result != R::ty(self.registry())? {
            return Err(Trap::SignatureMismatch);
        }
        Ok(Callback {
            module: self.clone(),
            id,
            marker: PhantomData,
        })
    }
}

/// Holds the code alive, never captures a VM or GC handles.
pub struct Callback<A, R> {
    module: Module,
    id: usize,
    marker: PhantomData<fn(A) -> R>,
}
impl<A, R> Clone for Callback<A, R> {
    fn clone(&self) -> Self {
        Self {
            module: self.module.clone(),
            id: self.id,
            marker: PhantomData,
        }
    }
}
fn failure(trap: Trap) -> Failure {
    Failure {
        trap,
        span: Default::default(),
    }
}
impl<A: Arguments, R: Tyle> Callback<A, R> {
    fn prepare(&self, vm: &mut Vm, args: A) -> Result<A::Values, Failure> {
        if !std::ptr::eq(vm.module(), &*self.module) {
            return Err(failure(Trap::InvalidHandle));
        }
        args.encode(&self.module, &mut vm.runtime.heap)
            .map_err(failure)
    }
    pub fn call<'h>(&'h self, vm: &'h mut Vm, args: A, fuel: u64) -> Result<R, Failure>
    where
        R: Read<'h>,
    {
        let values = self.prepare(vm, args)?;
        let v = vm.call_index(self.id, values.as_ref(), fuel)?;
        R::read(Input::new(&self.module, &vm.runtime.heap, v)).map_err(failure)
    }
    pub async fn call_async<'h>(
        &'h self,
        vm: &'h mut Vm<'_, '_>,
        args: A,
        fuel: u64,
    ) -> Result<R, Failure>
    where
        R: Read<'h>,
    {
        let values = self.prepare(vm, args)?;
        let v = vm
            .task_index(self.id, values.as_ref(), fuel)
            .drive()
            .await?;
        R::read(Input::new(&self.module, &vm.runtime.heap, v)).map_err(failure)
    }
}
impl<A: Arguments, T: Tyle> Callback<A, Vec<T>> {
    /// Convert array elements one at a time while the VM heap is borrowed.
    /// Reads share one copy budget, including borrowed buffers that the mapper may retain.
    pub fn map_array<'h, U, E>(
        &'h self,
        vm: &'h mut Vm,
        args: A,
        fuel: u64,
        map: impl FnMut(T) -> Result<U, E>,
    ) -> Result<Vec<U>, E>
    where
        T: Read<'h>,
        E: From<Failure>,
    {
        self.map_array_with_budget(vm, args, fuel, MAX_COPY_BYTES, map)
    }

    /// Map an array using a host-selected budget for retained output.
    /// A nested mapping shares the active outer budget.
    pub fn map_array_with_budget<'h, U, E>(
        &'h self,
        vm: &'h mut Vm,
        args: A,
        fuel: u64,
        copy_bytes: usize,
        mut map: impl FnMut(T) -> Result<U, E>,
    ) -> Result<Vec<U>, E>
    where
        T: Read<'h>,
        E: From<Failure>,
    {
        let values = self.prepare(vm, args)?;
        let value = vm.call_index(self.id, values.as_ref(), fuel)?;
        let _schemas = convert::SchemaCacheScope::new(self.module.registry());
        let input = Input::new(&self.module, &vm.runtime.heap, value);
        let inputs = input.array_inputs::<T>().map_err(failure)?;
        let bytes = inputs
            .len()
            .checked_mul(size_of::<U>().max(1))
            .ok_or_else(|| failure(Trap::HeapLimit))?;
        let _budget = convert::CopyBudget::charge_with_limit(bytes, copy_bytes).map_err(failure)?;
        let mut out = Vec::new();
        out.try_reserve_exact(inputs.len())
            .map_err(|_| failure(Trap::OutOfMemory))?;
        for child in inputs {
            let item = {
                let _borrowed = convert::BorrowedOutput::charge_borrowed_buffers();
                T::read_checked(child.map_err(failure)?).map_err(failure)?
            };
            out.push(map(item)?);
        }
        Ok(out)
    }
}

pub trait Arguments: Sized {
    type Values: AsRef<[Value]>;
    fn names() -> Vec<String>;
    fn check(types: &Registry, params: &[Type]) -> Result<(), Trap>;
    fn encode(self, module: &Module, heap: &mut Heap) -> Result<Self::Values, Trap>;
}
macro_rules! tuple {
    ($n:literal; $($t:ident:$i:tt),*)=>{
        impl<$($t:Tyle),*> Arguments for ($($t,)*) {
            type Values=[Value;$n];
            fn names()->Vec<String>{vec![$($t::name()),*]}
            fn check(_types:&Registry,params:&[Type])->Result<(),Trap>{
                let expected:[Type;$n]=[$($t::ty(_types)?),*];
                if params!=expected {return Err(Trap::SignatureMismatch)} Ok(())
            }
            fn encode(self,_module:&Module,_heap:&mut Heap)->Result<Self::Values,Trap>{
                Ok([$(self.$i.write(_module,_heap)?),*])
            }
        }
    }
}
tuple!(0;);
tuple!(1;A:0);
tuple!(2;A:0,B:1);
tuple!(3;A:0,B:1,C:2);
tuple!(4;A:0,B:1,C:2,D:3);
tuple!(5;A:0,B:1,C:2,D:3,E:4);
tuple!(6;A:0,B:1,C:2,D:3,E:4,F:5);
tuple!(7;A:0,B:1,C:2,D:3,E:4,F:5,G:6);
tuple!(8;A:0,B:1,C:2,D:3,E:4,F:5,G:6,H:7);
