//! Typed Rust bindings. The low-level VM remains usable without this crate.
use std::{marker::PhantomData, sync::Arc};
#[cfg(feature = "incremental")]
pub use tyle_compiler::IncrementalStats;
#[cfg(feature = "compiler")]
pub use tyle_compiler::{
    Diagnostic, Loader, MAX_BYTES, Project, Sources, Target, Width, bundle::Bundle,
};
#[cfg(feature = "compiler")]
pub use tyle_compiler::{extension, vfs};
mod imports;
pub use imports::{ImportError, Imported, Imports};
pub use tyle_macros::{Tyle, export, import, model};
pub use tyle_vm::{
    self as vm, Failure, Heap, Kind, Persistent, Profile, Registry, Runtime, Trap, Type, Value, Vm,
    WeakValue, ir,
};
/// Build a group of `#[tyle::export]` bindings with explicit fuel costs.
/// Pass the resulting array to `Host::exports`.
#[macro_export]
macro_rules! exports {
    ($($($name:ident)::+ => $cost:expr),+ $(,)?) => {
        [$($($name)::+::binding($cost)),+]
    };
}
#[cfg(feature = "compiler")]
mod config;
mod convert;
#[cfg(feature = "compiler")]
mod host;
#[cfg(feature = "compiler")]
pub use config::*;
#[cfg(feature = "compiler")]
extern crate self as tyle;
#[cfg(feature = "compiler")]
mod instance;
#[cfg(feature = "compiler")]
mod isolate;
#[cfg(feature = "compiler")]
pub use instance::{Instance, Method, TaskHandle};
#[cfg(feature = "compiler")]
pub use isolate::{Message, Route};
pub use vm::MessageLimits;
#[cfg(feature = "jit")]
mod host_jit;
#[cfg(feature = "compiler")]
pub use host::*;
#[cfg(feature = "jit")]
pub use tyle_jit as jit;
#[cfg(feature = "signals")]
pub mod signals;
pub use convert::*;

type CheckType = fn(&Registry) -> Result<Type, Trap>;

#[doc(hidden)]
#[derive(Default)]
pub struct Declarations {
    seen: std::collections::BTreeMap<String, &'static str>,
    checks: Vec<CheckType>,
    text: String,
    #[cfg(feature = "compiler")]
    public: Vec<fn() -> String>,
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
            #[cfg(feature = "compiler")]
            self.public.push(T::public_declaration);
            self.text.push_str(&declaration);
            self.text.push('\n');
        }
        T::dependencies(self);
    }
}

#[derive(Clone)]
pub struct Module(Arc<Code>);
struct Code {
    verified: vm::VerifiedModule,
    // Keep only function indices; names stay in the immutable module.
    by_name: Box<[usize]>,
}
impl std::ops::Deref for Module {
    type Target = vm::VerifiedModule;
    fn deref(&self) -> &Self::Target {
        &self.0.verified
    }
}
impl Module {
    /// Load trusted bytecode from the same build and reverify before execution.
    #[cfg(feature = "bytecode")]
    pub fn from_bytecode(bytes: &[u8]) -> Result<Self, ir::ImageError> {
        vm::VerifiedModule::from_bytecode(bytes).map(Self::from_verified)
    }

    #[cfg(feature = "compiler")]
    pub fn compile(src: impl AsRef<[u8]>) -> Result<Self, Diagnostic> {
        tyle_compiler::compile(src.as_ref()).map(Self::from_verified)
    }
    /// Compile a single module and list callable test IDs, excluding ignored cases.
    /// Discovery does not run the tests. Hosts supply a VM and fuel per case.
    #[cfg(feature = "compiler")]
    pub fn compile_with_tests(src: impl AsRef<[u8]>) -> Result<(Self, Vec<String>), Diagnostic> {
        let mut project = tyle_compiler::Project::default();
        let module = project.compile_file(src.as_ref(), false)?;
        let tests = project
            .tests()
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        Ok((Self::from_verified(module), tests))
    }

    /// Wrap a project module that has already passed bytecode verification.
    pub fn from_verified(module: vm::VerifiedModule) -> Self {
        let count = module.function_count();
        let mut by_name = Vec::new();
        if count > 16 {
            by_name.extend(0..count);
            by_name.sort_unstable_by_key(|&i| module.signature(i).unwrap().0);
        }
        Self(Arc::new(Code {
            verified: module,
            by_name: by_name.into(),
        }))
    }

    /// Reuse checked Rust schemas while synchronously converting values from this module.
    pub fn with_schema_cache<R>(&self, convert: impl FnOnce() -> R) -> R {
        let _schemas = convert::SchemaCacheScope::new(self.registry());
        convert()
    }

    fn entry_index(&self, name: &str) -> Result<usize, Trap> {
        let name_at = |i| self.signature(i).unwrap().0;
        let index = &self.0.by_name;
        let id = if index.is_empty() {
            (0..self.function_count())
                .find(|&i| name_at(i) == name)
                .ok_or(Trap::UnknownFunction)?
        } else {
            let pos = index
                .binary_search_by(|&i| name_at(i).cmp(name))
                .map_err(|_| Trap::UnknownFunction)?;
            index[pos]
        };
        Ok(id)
    }
    fn public_entry(&self, name: &str) -> Result<usize, Trap> {
        let id = self.entry_index(name)?;
        if !self.registry().is_public(name) {
            return Err(Trap::PermissionDenied);
        }
        Ok(id)
    }

    pub fn function<A: Arguments, R: Tyle>(&self, name: &str) -> Result<Callback<A, R>, Trap> {
        let id = self.public_entry(name)?;
        let (_, params, result) = self.signature(id).unwrap();
        A::check(self.registry(), params)?;
        if result != R::ty(self.registry())? {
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

/// Adapter implemented for closures taking up to eight owned Tyle arguments.
#[doc(hidden)]
pub trait HostFn<Args>: Send + Sync + 'static {
    type Output;
    fn parameters(types: &Registry) -> Result<Vec<Type>, Trap>;
    fn start(&mut self, module: &Module, heap: &Heap, args: &[Value])
    -> Result<Self::Output, Trap>;
}

impl Module {
    /// Bind a capturing closure to a #[suspend] import. Call runtime.link after
    /// registering all capabilities. The executor polls futures via call_async.
    pub fn register_async<A, H: HostFn<A>>(
        &self,
        runtime: &mut Runtime,
        name: &str,
        cost: u64,
        mut host: H,
    ) -> Result<(), Trap>
    where
        H::Output: Future + Send + 'static,
        <H::Output as Future>::Output: Tyle + Send + 'static,
    {
        let params = H::parameters(self.registry())?;
        let out = <H::Output as Future>::Output::ty(self.registry())?;
        runtime.bind_registry(self.registry())?;
        let module = self.clone();
        runtime.grant_suspend(name, &params, out, cost, move |heap, args, _| {
            let future = host.start(&module, heap, args)?;
            Ok(module.host_future(future))
        });
        Ok(())
    }

    /// Shared by register_async and #[tyle::export] async functions.
    #[doc(hidden)]
    pub fn host_future<R: Tyle + Send + 'static>(
        &self,
        future: impl Future<Output = R> + Send + 'static,
    ) -> vm::HostResult {
        let module = self.clone();
        vm::HostResult::Future(Box::pin(async move {
            let result = future.await;
            let resolve: vm::Resolve = Box::new(move |heap| result.write(&module, heap));
            resolve
        }))
    }
}

pub trait Arguments: Sized {
    #[doc(hidden)]
    fn collect_types(_types: &mut Declarations) {}
    type Values: AsRef<[Value]>;
    fn names() -> Vec<String>;
    fn check(types: &Registry, params: &[Type]) -> Result<(), Trap>;
    fn encode(self, module: &Module, heap: &mut Heap) -> Result<Self::Values, Trap>;
}
macro_rules! tuple {
    ($n:literal; $($t:ident:$i:tt),*)=>{
        impl<Func, R, $($t,)*> HostFn<($($t,)*)> for Func
        where
            Func: FnMut($($t),*) -> R + Send + Sync + 'static,
            $($t: for<'h> Read<'h> + 'static,)*
        {
            type Output = R;
            fn parameters(_types: &Registry) -> Result<Vec<Type>, Trap> {
                Ok(vec![$($t::ty(_types)?),*])
            }
            fn start(&mut self, _module: &Module, _heap: &Heap, args: &[Value]) -> Result<R, Trap> {
                if args.len() != $n { return Err(Trap::SignatureMismatch); }
                Ok(self($($t::read(Input::new(_module, _heap, args[$i]))?),*))
            }
        }
        impl<$($t:Tyle),*> Arguments for ($($t,)*) {
            type Values=[Value;$n];
            fn collect_types(_types:&mut Declarations){$(_types.add::<$t>();)*}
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

/// A snapshot crosses the VM boundary by value. The host retains the model
/// and decides whether to honor each untrusted descriptor returned by a view.
pub trait Model {
    const NAME: &'static str;
    const METHODS: &'static [ModelMethod];
    type Snapshot: Tyle + Clone + PartialEq;
    type Action: Tyle;
    type Widget: Tyle;
    type Ui<'frame>;
    fn snapshot(&self) -> Self::Snapshot;
    fn dispatch(&mut self, action: Self::Action);
    fn render(&self, widget: Self::Widget, ui: &mut Self::Ui<'_>);
}

type ModelArg = (&'static str, fn() -> String);

#[doc(hidden)]
pub struct ModelMethod {
    pub name: &'static str,
    pub variant: &'static str,
    pub output: &'static str,
    pub args: &'static [ModelArg],
}
