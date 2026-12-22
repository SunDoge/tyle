//! Typed in-memory instructions. Only verification can construct a runnable module.
mod batch;
pub use batch::*;
mod numeric;
mod text_cases;
pub use text_cases::TextCases;
mod archive;
mod bytecode;
mod forward;
mod provider;
pub use provider::ProviderSnapshot;
mod heap;
mod profile;
pub use profile::Profile;
mod reduction;
pub use heap::*;
mod native;
pub use native::*;
mod layout;
mod liveness;
pub use layout::*;
mod execute;
mod verify;
pub use execute::*;
pub use verify::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Type {
    I8,
    I16,
    I32,
    U8,
    U16,
    U32,
    U64,
    F32,
    I64,
    F64,
    Bool,
    Type,
    Str,
    Bytes,
    Atom,
    Named(Id),
}
impl Type {
    pub fn name(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::F32 => "f32",
            Self::I64 => "i64",
            Self::F64 => "f64",
            Self::Bool => "bool",
            Self::Type => "type",
            Self::Str => "str",
            Self::Bytes => "bytes",
            Self::Atom => "atom",
            Self::Named(_) => "<named>",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Value {
    I8(i8),
    I16(i16),
    I32(i32),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    F32(f32),
    I64(i64),
    F64(f64),
    Bool(bool),
    Type(Type),
    #[cfg_attr(feature = "bytecode", serde(skip))]
    Ref(Handle),
}
impl Value {
    pub fn ty(self) -> Type {
        match self {
            Self::I8(_) => Type::I8,
            Self::I16(_) => Type::I16,
            Self::I32(_) => Type::I32,
            Self::U8(_) => Type::U8,
            Self::U16(_) => Type::U16,
            Self::U32(_) => Type::U32,
            Self::U64(_) => Type::U64,
            Self::F32(_) => Type::F32,
            Self::I64(_) => Type::I64,
            Self::F64(_) => Type::F64,
            Self::Bool(_) => Type::Bool,
            Self::Type(_) => Type::Type,
            Self::Ref(h) => h.ty(),
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

pub type Reg = usize;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Eq,
    Ne,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct SelectCase {
    pub import: Native,
    pub args: Box<[Reg]>,
    pub dest: Reg,
    pub target: usize,
    pub span: Span,
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Op {
    Select(Box<[SelectCase]>, Option<usize>),
    Const(Reg, Value),
    Move(Reg, Reg),
    Binary(Reg, Bin, Reg, Reg),
    Neg(Reg, Reg),
    Convert(Reg, Reg),
    TypeOf(Reg, Reg),
    Jump(usize),
    JumpIfFalse(Reg, usize),
    Call(Reg, usize, Box<[Reg]>),
    Native(Reg, Native, Box<[Reg]>),
    Pack(Reg, usize, Box<[Reg]>),
    Is(Reg, Reg, usize),
    Read(Reg, Reg, usize, usize),
    InvalidVariant,
    Spawn(usize, Box<[Reg]>),
    Yield(Option<Reg>),
    Return(Reg),
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct Instruction {
    pub op: Op,
    pub span: Span,
}
#[derive(Debug)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct Function {
    pub name: Box<str>,
    /// Parameters occupy the first registers in signature order.
    pub params: usize,
    pub result: Type,
    pub regs: Box<[Type]>,
    pub code: Box<[Instruction]>,
}
/// Owned, immutable code. Verification is the only public constructor.
///
/// ```compile_fail
/// use tyle_vm::{Function, VerifiedModule};
/// let fs: Box<[Function]> = Box::new([]);
/// let unverified = VerifiedModule(fs);
/// ```
///
/// ```compile_fail
/// use tyle_vm::{Op, VerifiedModule};
/// fn replace_code(m: &mut VerifiedModule) {
///     m.function("main").unwrap().code[0].op = Op::Jump(1000);
/// }
/// ```
#[derive(Debug)]
pub struct VerifiedModule(
    Box<[Function]>,
    Registry,
    Box<[Layout]>,
    Box<[(usize, usize)]>,
    Box<[bytecode::Stream]>,
    Option<std::sync::OnceLock<Box<[Function]>>>,
);
impl VerifiedModule {
    pub fn registry(&self) -> &Registry {
        &self.1
    }
    /// Dispatch words including wide escapes, excluding IR, constants and metadata.
    pub fn instruction_bytes(&self) -> usize {
        self.4.iter().map(bytecode::Stream::code_bytes).sum()
    }
    pub fn slot_offsets(&self, id: usize) -> Option<&[usize]> {
        self.2.get(id).map(|l| l.offsets.as_ref())
    }
    pub fn frame_size(&self, id: usize) -> Option<usize> {
        self.2.get(id).map(|l| l.size)
    }
    pub fn function(&self, name: &str) -> Option<&Function> {
        self.functions().iter().find(|f| &*f.name == name)
    }
    /// Conservative slot count for arbitrary call chains of the given depth.
    pub fn slots_for_depth(&self, depth: usize) -> Option<usize> {
        self.2
            .iter()
            .map(|f| f.size)
            .max()
            .unwrap_or(0)
            .checked_mul(depth)
    }
}
