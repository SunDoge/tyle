//! Standard operations share one signature checker for compiled and forged IR.
use super::*;

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Format {
    Display,
    Debug,
    Fixed(u8),
    Hex(u8),
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Math {
    Abs,
    Min,
    Max,
    Clamp,
    Sqrt,
    Sin,
    Cos,
    Floor,
    Ceil,
    Round,
    Trunc,
    Pow,
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Library {
    Math(Math),
    LessEqual,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    End(Type, bool),
    TrimStart,
    TrimEnd,
    Format(Format),
    Pieces,
    Trim,
    Upper,
    Lower,
    Split(Type),
    Join,
    Replace,
    Find,
    Contains,
    StartsWith,
    EndsWith,
    Slice,
    Reverse,
    Sort,
    Remove,
    Insert,
    ContainsKey,
    Values(Type),
    Entry(Type),
    Read(Type, bool),
    Write(Type, bool),
    Merge,
    PathJoin,
    /// Option<str> output, true to strip a suffix.
    Strip(Type, bool),
}

fn kind(types: &Registry, t: Type) -> Option<&Kind> {
    types.descriptor(t).map(|d| &d.kind)
}

impl Library {
    pub(crate) fn signature(self, types: &Registry, args: &[Type]) -> Option<Type> {
        use Library::*;
        use Type::{Bool, Bytes, I64, Str};
        let &t = args.first()?;
        let array = |out, element| matches!(kind(types,out),Some(Kind::Array(e)) if *e==element);
        match (self, args) {
            (Merge, _)
                if matches!(kind(types, t), Some(Kind::Array(_) | Kind::Map(..)))
                    && args.iter().all(|&a| a == t) =>
            {
                Some(t)
            }
            (LessEqual, [a, b]) if a == b && a.is_numeric() => Some(Bool),
            (Rem | BitAnd | BitOr | BitXor | Shl | Shr, [a, b]) if a == b && a.is_integer() => {
                Some(t)
            }
            (BitNot, [a]) if a.is_integer() => Some(t),
            (End(out, _), [_]) => {
                let elem = if t == Bytes {
                    Type::U8
                } else if let Kind::Array(elem) = kind(types, t)? {
                    *elem
                } else {
                    return None;
                };
                (types.option_element(out) == Some(elem)).then_some(out)
            }
            (Math(m), _) if m.accepts(args) => Some(t),
            (Format(f), [_]) if f.accepts(t) => Some(Str),
            (PathJoin, [Str, Str, ..]) if args.iter().all(|a| *a == Str) => Some(Str),
            (Strip(out, _), [Str, Str]) if types.option_element(out) == Some(Str) => Some(out),
            (Pieces, _) if args.iter().all(|a| *a == Str) => Some(Str),
            (Trim | TrimStart | TrimEnd | Upper | Lower, [Str]) | (Replace, [Str, Str, Str]) => {
                Some(Str)
            }
            (Split(out), [Str, Str]) if array(out, Str) => Some(out),
            (Join, [_, Str]) if array(t, Str) => Some(Str),
            (Find, [Str, Str] | [Bytes, Bytes]) => Some(I64),
            (StartsWith | EndsWith | Contains, [Str, Str] | [Bytes, Bytes]) => Some(Bool),
            (Slice, [_, I64, I64])
                if matches!(t, Str | Bytes) || matches!(kind(types, t), Some(Kind::Array(_))) =>
            {
                Some(t)
            }
            (Reverse, [_]) if matches!(kind(types, t), Some(Kind::Array(_))) => Some(t),
            (Sort, [_]) if matches!(kind(types,t),Some(Kind::Array(e)) if e.is_numeric()||matches!(e,Str|Bool)) => {
                Some(t)
            }
            (Contains, [_, e])
                if array(t, *e)
                    && (e.is_numeric()
                        || matches!(e, Bool | Str | Bytes | Type::Type | Type::Atom)) =>
            {
                Some(Bool)
            }
            (Remove, [_, I64]) if matches!(kind(types, t), Some(Kind::Array(_))) => Some(t),
            (Insert, [_, I64, e]) if array(t, *e) => Some(t),
            (Remove | ContainsKey | Entry(_), [_, k]) => match kind(types, t)? {
                Kind::Map(key, val) if k == key => match self {
                    Remove => Some(t),
                    ContainsKey => Some(Bool),
                    Entry(out) if types.option_element(out) == Some(*val) => Some(out),
                    _ => None,
                },
                _ => None,
            },
            (Values(out), [_]) if matches!(kind(types,t),Some(Kind::Map(_,e)) if array(out,*e)) => {
                Some(out)
            }
            (Read(elem, _), [Bytes, I64]) if elem.is_integer() => Some(elem),
            (Write(elem, _), [Bytes, I64, v]) if elem == *v && elem.is_integer() => Some(Bytes),
            _ => None,
        }
    }
}
impl Math {
    fn accepts(self, args: &[Type]) -> bool {
        let n = match self {
            Self::Min | Self::Max | Self::Pow => 2,
            Self::Clamp => 3,
            _ => 1,
        };
        args.len() == n
            && args.iter().all(|&t| t == args[0])
            && match self {
                Self::Min | Self::Max | Self::Clamp | Self::Abs => args[0].is_numeric(),
                _ => matches!(args[0], Type::F32 | Type::F64),
            }
    }
}
impl Format {
    fn accepts(self, t: Type) -> bool {
        match self {
            Self::Hex(n) => n <= 64 && t.is_integer(),
            Self::Fixed(n) => n <= 32 && matches!(t, Type::F32 | Type::F64),
            Self::Debug => true,
            Self::Display => {
                t.is_numeric() || matches!(t, Type::Str | Type::Bool | Type::Type | Type::Atom)
            }
        }
    }
}
