//! Backend-independent typed register instructions and verification.
//! No interpreter, slot allocation, dispatch encoding or native code generator.
mod archive;
mod failure;
mod handle;
mod layout;
mod library;
mod native;
mod numeric;
mod text_cases;
mod verify;
#[doc(hidden)]
pub use archive::Source;
pub use failure::*;
pub use handle::*;
pub use layout::*;
pub use library::*;
pub use native::*;
pub use text_cases::TextCases;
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
    /// Replace field k of an initialized inline struct register.
    SetField(Reg, usize, Reg),
    /// Suspend with an optional request and receive a typed host reply.
    Exchange(Reg, Option<Reg>),
    Fork(Reg, usize, Box<[Reg]>),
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
/// use tyle_ir::{Function, VerifiedModule};
/// let fs: Box<[Function]> = Box::new([]);
/// let unverified = VerifiedModule(fs);
/// ```
///
/// ```compile_fail
/// use tyle_ir::{Op, VerifiedModule};
/// fn replace_code(m: &mut VerifiedModule) {
///     m.function("main").unwrap().code[0].op = Op::Jump(1000);
/// }
/// ```
#[derive(Debug)]
pub struct VerifiedModule {
    functions: Box<[Function]>,
    types: Registry,
    archives: Box<[Source]>,
    expanded: std::sync::OnceLock<Box<[Function]>>,
}
impl VerifiedModule {
    pub fn registry(&self) -> &Registry {
        &self.types
    }
    pub fn function(&self, name: &str) -> Option<&Function> {
        self.functions().iter().find(|f| &*f.name == name)
    }
}
