//! Typed calls into verified modules, also available to bytecode-only hosts.
use crate::{Arguments, Callback, Declarations, Failure, Module, Read, Trap, Vm, vm};

/// A group of script entry points declared with [`macro@crate::import`].
pub trait Imports {
    #[doc(hidden)]
    fn collect_types(types: &mut Declarations);
}

/// A public function could not be bound. No script code has run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, snafu::Snafu)]
#[snafu(display("{name}: {source}"))]
pub struct ImportError {
    pub name: &'static str,
    pub source: Trap,
}

/// Implementation of one generated method. The callback owns the verified
/// module, so a subsequent reload cannot change its indices or stack size.
#[doc(hidden)]
pub struct Imported<A, R> {
    callback: Callback<A, R>,
    slots: usize,
    depth: usize,
    fuel: u64,
}

impl<A: Arguments, R: for<'h> Read<'h>> Imported<A, R> {
    pub fn bind(
        module: &Module,
        name: &'static str,
        depth: usize,
        fuel: u64,
    ) -> Result<Self, ImportError> {
        let error = |source| ImportError { name, source };
        let callback = module.function(name).map_err(error)?;
        let slots = module
            .slots_for_depth(depth)
            .ok_or_else(|| error(Trap::SlotLimit))?;
        Ok(Self {
            callback,
            slots,
            depth,
            fuel,
        })
    }

    pub fn call(&self, args: A) -> Result<R, Failure> {
        let mut slots = vec![vm::Slot::default(); self.slots];
        let mut frames = vec![vm::Frame::default(); self.depth];
        let mut vm = Vm::new(&self.callback.module, &mut slots, &mut frames);
        self.callback.call(&mut vm, args, self.fuel)
    }
}
