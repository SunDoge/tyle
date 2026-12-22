//! Register interpreter. Shared IR types remain available via tyle_vm.
pub use tyle_ir as ir;
pub use tyle_ir::*;
pub use verify::{verify, verify_with};
mod batch;
pub use batch::*;
mod bytecode;
mod forward;
mod numeric;
mod provider;
pub use provider::ProviderSnapshot;
mod heap;
mod profile;
pub use profile::Profile;
mod reduction;
pub use heap::*;
mod native;
pub use native::*;
mod execute;
mod liveness;
mod verify;
pub use execute::*;
#[derive(Debug)]
pub(crate) struct Layout {
    pub roots: crate::liveness::RootMap,
    pub offsets: Box<[usize]>,
    pub size: usize,
}

/// Verified IR with VM-specific execution metadata.
#[derive(Debug)]
pub struct VerifiedModule {
    ir: tyle_ir::VerifiedModule,
    layouts: Box<[Layout]>,
    unsupported: Option<(&'static str, Span)>,
    imports: Box<[(usize, usize)]>,
    streams: Box<[bytecode::Stream]>,
}
impl std::ops::Deref for VerifiedModule {
    type Target = tyle_ir::VerifiedModule;
    fn deref(&self) -> &Self::Target {
        &self.ir
    }
}
impl VerifiedModule {
    pub fn into_verified_ir(self) -> tyle_ir::VerifiedModule {
        self.ir
    }
    pub fn into_ir(self) -> (Registry, Box<[Function]>) {
        self.ir.into_ir()
    }
    pub fn compact_ir(mut self) -> Self {
        self.ir = self.ir.compact_ir();
        self
    }
    /// Dispatch words including wide escapes, excluding IR, constants and metadata.
    pub fn instruction_bytes(&self) -> usize {
        self.streams.iter().map(bytecode::Stream::code_bytes).sum()
    }
    pub fn slot_offsets(&self, id: usize) -> Option<&[usize]> {
        self.layouts.get(id).map(|l| l.offsets.as_ref())
    }
    pub fn frame_size(&self, id: usize) -> Option<usize> {
        self.layouts.get(id).map(|l| l.size)
    }
    /// Conservative slot count for arbitrary call chains of the given depth.
    pub fn slots_for_depth(&self, depth: usize) -> Option<usize> {
        self.layouts
            .iter()
            .map(|f| f.size)
            .max()
            .unwrap_or(0)
            .checked_mul(depth)
    }
}
