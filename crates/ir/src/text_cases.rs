//! Immutable, bounded literal lookup compiled from a text predicate or Map.
//! No heap handles or module-specific type values are stored in a table.
use super::*;

#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "bytecode",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "EncodedCases")
)]
pub struct TextCases {
    pub(crate) key: Type,
    pub(crate) out: Type,
    entries: Box<[(Box<[u8]>, Value)]>,
    default: Option<Value>,
}
impl TextCases {
    pub fn key_type(&self) -> Type {
        self.key
    }
    pub fn new(
        key: Type,
        out: Type,
        entries: Vec<(Box<[u8]>, Value)>,
        default: Option<Value>,
    ) -> Option<Self> {
        if !matches!(key, Type::Str | Type::Bytes)
            || !(out.is_numeric() || out == Type::Bool)
            || entries.len() > 32
            || default.is_some_and(|v| v.ty() != out)
            || entries.iter().any(|(k, v)| {
                v.ty() != out
                    || k.len() > 65536
                    || key == Type::Str && std::str::from_utf8(k).is_err()
            })
        {
            return None;
        }
        Some(Self {
            key,
            out,
            entries: entries.into(),
            default,
        })
    }
    /// Ordered literal arms for native lowering. The first matching key wins.
    pub fn arms(&self) -> impl Iterator<Item = (&[u8], Value)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_ref(), *value))
    }
    /// A missing default means a failed lookup traps with Bounds.
    pub fn fallback(&self) -> Option<Value> {
        self.default
    }
    pub(crate) fn size(&self) -> usize {
        self.entries
            .iter()
            .map(|(k, _)| k.len() + size_of::<Value>())
            .sum()
    }
    #[inline]
    pub fn cost(&self, len: usize) -> Option<u64> {
        (len as u64)
            .checked_mul(self.entries.len() as u64 + 1)?
            .checked_add(1)
    }
    #[inline]
    pub fn lookup(&self, key: &[u8]) -> Result<Value, Trap> {
        self.entries
            .iter()
            .find_map(|(k, v)| (key == &**k).then_some(*v))
            .or(self.default)
            .ok_or(Trap::Bounds)
    }
}

#[cfg(feature = "bytecode")]
#[derive(serde::Deserialize)]
struct EncodedCases {
    key: Type,
    out: Type,
    entries: Vec<(Box<[u8]>, Value)>,
    default: Option<Value>,
}

#[cfg(feature = "bytecode")]
impl TryFrom<EncodedCases> for TextCases {
    type Error = &'static str;
    fn try_from(c: EncodedCases) -> Result<Self, Self::Error> {
        Self::new(c.key, c.out, c.entries, c.default).ok_or("invalid text cases")
    }
}
