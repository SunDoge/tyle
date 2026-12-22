use super::*;

/// Standard output uses ordinary synchronous host imports. Keep the names
/// distinct from user-declared functions and imports with the same spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy)]
pub struct OutputFunction {
    pub name: &'static str,
    pub import: &'static str,
    pub stream: OutputStream,
    pub newline: bool,
}

pub const OUTPUT_FUNCTIONS: [OutputFunction; 4] = [
    OutputFunction {
        name: "print",
        import: "io::print",
        stream: OutputStream::Stdout,
        newline: false,
    },
    OutputFunction {
        name: "println",
        import: "io::println",
        stream: OutputStream::Stdout,
        newline: true,
    },
    OutputFunction {
        name: "eprint",
        import: "io::eprint",
        stream: OutputStream::Stderr,
        newline: false,
    },
    OutputFunction {
        name: "eprintln",
        import: "io::eprintln",
        stream: OutputStream::Stderr,
        newline: true,
    },
];

#[derive(Debug, Clone)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Native {
    Library(Library),
    Literal(Type, Box<[u8]>),
    TextCases(Box<crate::TextCases>),
    Narrow(Type),
    Concat,
    Length,
    Intern,
    Utf8,
    FromUtf8(Type),
    ScalarAt { reverse: bool },
    ScalarWidth,
    Close(Type, usize),
    ClosureIs(usize),
    Capture(usize, usize),
    CellNew(Type),
    CellGet,
    CellSet,
    CellPush,
    CellInsertUnique,
    CellRemoveValue,
    Array(Type),
    Map(Type),
    Push,
    CollectPush,
    CollectFinish,
    Put,
    Get,
    Keys(Type),
    KeyAt,
    ValueAt,
    Fields,
    Variants,
    Methods,
    Name,
    Decode(Type, Type),
    Encode(Type),
    Provider(Type, Type),
    Action,
    Suspend(String, Box<[Type]>, Type),
    Start(String, Box<[Type]>, Type),
    Wait(Type),
    Cancel,
    Host(String, Box<[Type]>, Type),
    Defer(String, Box<[Type]>, Type),
    Drain(usize),
}
fn container(types: &Registry, t: Type) -> Option<&Kind> {
    Some(&types.descriptor(t)?.kind)
}
impl Native {
    pub fn signature(&self, types: &Registry, args: &[Type]) -> Option<Type> {
        use Native::*;
        use Type::{Atom, Bool, Bytes, I64, Str};
        match (self, args) {
            (Library(op), args) => op.signature(types, args),
            (TextCases(c), [k]) if *k == c.key => Some(c.out),
            (Literal(t, b), [])
                if b.len() <= 1 << 20
                    && (*t == Bytes || *t == Str && std::str::from_utf8(b).is_ok()) =>
            {
                Some(*t)
            }
            (Narrow(t), [Type::Type]) if types.valid(*t) => Some(Type::Type),
            (Concat, [a, b]) if a == b && matches!(a, Str | Bytes) => Some(*a),
            (Length, [t])
                if matches!(t, Str | Bytes | Atom)
                    || matches!(container(types, *t), Some(Kind::Array(_) | Kind::Map(..))) =>
            {
                Some(I64)
            }
            (Intern, [Str]) => Some(Atom),
            (Utf8, [Str]) => Some(Bytes),
            (FromUtf8(t), [Bytes]) if is_result(types, *t, Str) => Some(*t),
            (ScalarAt { .. }, [Str, I64]) => Some(Type::U32),
            (ScalarWidth, [Type::U32]) => Some(I64),
            (Close(t, site), args) => match container(types, *t)? {
                Kind::Closure { captures, .. } if captures.get(*site)?.as_slice() == args => {
                    Some(*t)
                }
                _ => None,
            },
            (ClosureIs(site), [t]) => match container(types, *t)? {
                Kind::Closure { captures, .. } if *site < captures.len() => Some(Bool),
                _ => None,
            },
            (Capture(site, index), [t]) => match container(types, *t)? {
                Kind::Closure { captures, .. } => captures.get(*site)?.get(*index).copied(),
                _ => None,
            },
            (CellNew(t), [v]) if matches!(container(types,*t),Some(Kind::Cell(e)) if e==v) => {
                Some(*t)
            }
            (CellGet, [t]) => match container(types, *t)? {
                Kind::Cell(v) => Some(*v),
                _ => None,
            },
            (CellSet, [t, v]) if matches!(container(types,*t),Some(Kind::Cell(e)) if e==v) => {
                Some(Bool)
            }
            (CellPush | CellInsertUnique | CellRemoveValue, [t, v]) => {
                let Kind::Cell(array) = container(types, *t)? else {
                    return None;
                };
                let Kind::Array(element) = container(types, *array)? else {
                    return None;
                };
                (element == v && (matches!(self, CellPush) || *v == I64)).then_some(Bool)
            }
            (Array(t), _) if matches!(container(types,*t),Some(Kind::Array(e)) if args.iter().all(|a|a==e)) => {
                Some(*t)
            }
            (Map(t), []) if matches!(container(types,*t),Some(Kind::Map(k,_)) if k.is_integer() || matches!(k,Bool|Str|Atom|Bytes)) => {
                Some(*t)
            }
            (Push | CollectPush, [t, e]) if matches!(container(types,*t),Some(Kind::Array(a)) if e==a) => {
                Some(*t)
            }
            (CollectFinish, [t]) if matches!(container(types, *t), Some(Kind::Array(_))) => {
                Some(*t)
            }
            (Put, [t, k, v]) if matches!(container(types,*t),Some(Kind::Map(a,b)) if k==a&&v==b) => {
                Some(*t)
            }
            (KeyAt | ValueAt, [t, I64]) => match container(types, *t) {
                Some(Kind::Map(k, v)) => Some(if matches!(self, KeyAt) { *k } else { *v }),
                _ => None,
            },
            (Get, [t, k]) => match container(types, *t) {
                Some(Kind::Array(e)) if *k == I64 => Some(*e),
                Some(Kind::Struct(_)) if *k == I64 => types.fixed_array(*t).map(|(e, _)| e),
                Some(Kind::Map(key, v)) if key == k => Some(*v),
                _ if *t == Bytes && *k == I64 => Some(Type::U8),
                _ => None,
            },
            (Keys(out), [t]) if matches!((container(types,*t),container(types,*out)),(Some(Kind::Map(k,_)),Some(Kind::Array(e)))if e==k) => {
                Some(*out)
            }
            (Fields | Variants | Methods | Name, [Type::Type]) => Some(Str),
            (Encode(out), [arg]) if types.valid(*arg) && is_result(types, *out, Str) => Some(*out),
            (Decode(t, out), [Type::Type, Str]) | (Provider(t, out), [Type::Type])
                if types.valid(*t) && is_result(types, *out, *t) =>
            {
                Some(*out)
            }
            (
                Defer(name, params, out)
                | Start(name, params, out)
                | Host(name, params, out)
                | Suspend(name, params, out),
                _,
            ) if !name.is_empty() && name.len() <= 256 && params.as_ref() == args => match self {
                Defer(..) => (args.len() <= MAX_DEFER_ARGS && types.lookup("void") == Some(*out))
                    .then_some(Bool),
                Start(..) => types.valid(*out).then_some(Bool),
                _ => types.valid(*out).then_some(*out),
            },
            (Wait(out), [Bool]) if types.valid(*out) => Some(*out),
            (Cancel, [Bool]) => Some(Bool),
            (Drain(1..=MAX_DEFERRED), []) => Some(Bool),
            (Action, [Str, Str]) => Some(Bool),
            _ => None,
        }
    }
}
fn is_result(types: &Registry, out: Type, ok: Type) -> bool {
    matches!(types.descriptor(out).map(|d|d.variants()),Some([a,b]) if a.name=="Ok"&&b.name=="Err"&&a.fields.len()==1&&a.fields[0].1==ok&&b.fields.len()==1&&b.fields[0].1==Type::Str)
}
pub const MAX_DEFERRED: usize = 16;
pub const MAX_DEFER_ARGS: usize = 4;
/// Hard bound for the inline FIFO. No heap allocation on spawn or switch.
pub const MAX_TASKS: usize = 32;
