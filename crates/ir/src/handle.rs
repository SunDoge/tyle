use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

/// Only the owner can construct handles for its own heap. A handle never
/// exposes this capability, even when its slot bits are visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleOwner(u32);
impl HandleOwner {
    pub fn fresh() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self(
            NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
                .unwrap_or(0),
        )
    }
    pub fn id(self) -> u32 {
        self.0
    }
    /// Reject scalar tags so a reference cannot impersonate a scalar constant.
    pub fn handle(self, index: u32, generation: u32, ty: Type) -> Option<Handle> {
        if self.0 == 0 || !matches!(ty, Type::Str | Type::Bytes | Type::Atom | Type::Named(_)) {
            return None;
        }
        Some(Handle {
            owner: self.0,
            index,
            generation,
            ty,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handle {
    owner: u32,
    index: u32,
    generation: u32,
    ty: Type,
}
impl Handle {
    pub fn ty(self) -> Type {
        self.ty
    }

    pub fn owner(self) -> u32 {
        self.owner
    }
    pub fn index(self) -> u32 {
        self.index
    }
    pub fn generation(self) -> u32 {
        self.generation
    }
    pub fn from_bits(bits: u64, owner: HandleOwner, ty: Type) -> Option<Self> {
        owner.handle(bits as u32, (bits >> 32) as u32, ty)
    }
    pub fn bits(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }
}
