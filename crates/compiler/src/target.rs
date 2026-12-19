//! Scalar layout of the compilation target, independent of the build machine.
use tyle_vm::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    W32,
    W64,
}
impl Width {
    pub const fn bits(self) -> u8 {
        match self {
            Self::W32 => 32,
            Self::W64 => 64,
        }
    }
    pub const fn unsigned(self) -> Type {
        match self {
            Self::W32 => Type::U32,
            Self::W64 => Type::U64,
        }
    }
    pub const fn signed(self) -> Type {
        match self {
            Self::W32 => Type::I32,
            Self::W64 => Type::I64,
        }
    }
}

/// Width used to resolve usize and isize before type checking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub pointer: Width,
}
impl Target {
    pub const HOST: Self = Self {
        pointer: if usize::BITS == 64 {
            Width::W64
        } else {
            Width::W32
        },
    };
    pub const fn usize_type(self) -> Type {
        self.pointer.unsigned()
    }
    pub const fn isize_type(self) -> Type {
        self.pointer.signed()
    }
}

impl Default for Target {
    fn default() -> Self {
        Self::HOST
    }
}
