//! Standard operations share one signature checker for compiled and forged IR.
use super::*;
use std::fmt::Write;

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
    fn apply(self, args: &[Value]) -> Result<Value, Trap> {
        use Math::*;
        macro_rules! float {
            ($ty:ident,$x:expr) => {{
                let get = |i: usize| {
                    if let Value::$ty(v) = args[i] {
                        v
                    } else {
                        unreachable!()
                    }
                };
                Value::$ty(match self {
                    Abs => $x.abs(),
                    Sqrt => $x.sqrt(),
                    Sin => $x.sin(),
                    Cos => $x.cos(),
                    Floor => $x.floor(),
                    Ceil => $x.ceil(),
                    Round => $x.round(),
                    Trunc => $x.trunc(),
                    Pow => $x.powf(get(1)),
                    Min => $x.min(get(1)),
                    Max => $x.max(get(1)),
                    Clamp if get(1) <= get(2) => $x.clamp(get(1), get(2)),
                    Clamp => return Err(Trap::Bounds),
                })
            }};
        }
        Ok(match args[0] {
            Value::F32(x) => float!(F32, x),
            Value::F64(x) => float!(F64, x),
            v => {
                let get = |i: usize| args[i].as_integer().unwrap();
                let x = get(0);
                let n = match self {
                    Abs => x.abs(),
                    Min => x.min(get(1)),
                    Max => x.max(get(1)),
                    Clamp if get(1) <= get(2) => x.clamp(get(1), get(2)),
                    _ => return Err(Trap::Bounds),
                };
                v.ty().integer(n).ok_or(Trap::Overflow)?
            }
        })
    }
}

impl Format {
    fn accepts(self, t: Type) -> bool {
        match self {
            Self::Hex(n) => n <= 64 && t.is_integer(),
            Self::Fixed(n) => n <= 32 && matches!(t, Type::F32 | Type::F64),
            Self::Display | Self::Debug => {
                t.is_numeric() || matches!(t, Type::Str | Type::Bool | Type::Type | Type::Atom)
            }
        }
    }
}

pub(super) fn charge(fuel: &mut u64, n: usize) -> Result<(), Trap> {
    *fuel = fuel.checked_sub(n as u64).ok_or(Trap::OutOfFuel)?;
    Ok(())
}
fn index(value: Value) -> Result<usize, Trap> {
    usize::try_from(value.as_integer().ok_or(Trap::SignatureMismatch)?).map_err(|_| Trap::Bounds)
}
fn width(t: Type) -> usize {
    match t {
        Type::I8 | Type::U8 => 1,
        Type::I16 | Type::U16 => 2,
        Type::I32 | Type::U32 => 4,
        _ => 8,
    }
}
impl Heap<'_> {
    fn formatted(
        &mut self,
        types: &Registry,
        v: Value,
        fmt: Format,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        if v.ty() == Type::Str && matches!(fmt, Format::Display) {
            return Ok(v);
        }
        if matches!(v.ty(), Type::Str | Type::Atom) {
            if matches!(fmt, Format::Debug) {
                return self.debug_text(v, fuel);
            }
            return self.copy_bytes(Type::Str, &[v]);
        }
        if let Value::Type(t) = v {
            charge(fuel, types.name(t).len())?;
            return self.text(types.name(t));
        }
        let mut buf = arrayvec::ArrayString::<384>::new();
        match (fmt, v) {
            (Format::Hex(n), _) => {
                let bits = v.number_bits().ok_or(Trap::SignatureMismatch)?
                    & (u64::MAX >> (64 - 8 * width(v.ty())));
                write!(buf, "{bits:0w$x}", w = n as usize)
            }
            (Format::Fixed(n), Value::F64(x)) => write!(buf, "{x:.p$}", p = n as usize),
            (Format::Fixed(n), Value::F32(x)) => write!(buf, "{x:.p$}", p = n as usize),
            (_, Value::F64(x)) => write!(buf, "{x}"),
            (_, Value::F32(x)) => write!(buf, "{x}"),
            (_, Value::Bool(x)) => write!(buf, "{x}"),
            _ => write!(buf, "{}", v.as_integer().ok_or(Trap::SignatureMismatch)?),
        }
        .map_err(|_| Trap::HeapLimit)?;
        charge(fuel, buf.len())?;
        self.text(&buf)
    }

    pub(crate) fn library(
        &mut self,
        types: &Registry,
        op: Library,
        args: &[Value],
        out: Type,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        use Library::*;
        let v = args[0];
        if matches!(op, Split(_) | Replace) {
            charge(
                fuel,
                self.as_bytes(v)?
                    .len()
                    .saturating_mul(self.as_bytes(args[1])?.len()),
            )?;
        }
        match op {
            LessEqual => Ok(Value::Bool(match (v, args[1]) {
                (Value::F32(a), Value::F32(b)) => a <= b,
                (Value::F64(a), Value::F64(b)) => a <= b,
                (a, b) => {
                    a.as_integer().ok_or(Trap::SignatureMismatch)?
                        <= b.as_integer().ok_or(Trap::SignatureMismatch)?
                }
            })),
            Rem | BitAnd | BitOr | BitXor | Shl | Shr | BitNot => integer_op(op, args),
            End(_, last) => {
                let item = if v.ty() == Type::Bytes {
                    let bytes = self.as_bytes(v)?;
                    if last { bytes.last() } else { bytes.first() }
                        .copied()
                        .map(Value::U8)
                } else {
                    let xs = self.values(v)?;
                    if last { xs.last() } else { xs.first() }.copied()
                };
                self.pack(types, out, usize::from(item.is_none()), item.as_slice())
            }
            Math(m) => m.apply(args),
            Format(f) => self.formatted(types, v, f, fuel),
            Pieces => self.copy_bytes(out, args),
            Split(_) => self.split_text(v, args[1], out),
            Join | Upper | Lower | Trim | TrimStart | TrimEnd | Replace => {
                self.text_operation(op, args, fuel)
            }
            Slice if matches!(v.ty(), Type::Str | Type::Bytes) => {
                let r = index(args[1])?..index(args[2])?;
                if v.ty() == Type::Str && self.as_str(v)?.get(r.clone()).is_none() {
                    return Err(Trap::Bounds);
                }
                self.copy_range(v, r)
            }
            Contains | Find | StartsWith | EndsWith
                if matches!(v.ty(), Type::Str | Type::Bytes) =>
            {
                let a = self.as_bytes(v)?;
                let b = self.as_bytes(args[1])?;
                match op {
                    StartsWith => Ok(Value::Bool(a.starts_with(b))),
                    EndsWith => Ok(Value::Bool(a.ends_with(b))),
                    _ => {
                        let pos = if b.is_empty() {
                            Some(0)
                        } else if v.ty() == Type::Str {
                            self.as_str(v)?.find(self.as_str(args[1])?)
                        } else {
                            charge(fuel, a.len().saturating_mul(b.len()))?;
                            a.windows(b.len()).position(|w| w == b)
                        };
                        Ok(if matches!(op, Find) {
                            Value::I64(pos.map_or(-1, |i| i as i64))
                        } else {
                            Value::Bool(pos.is_some())
                        })
                    }
                }
            }
            Read(t, le) | Write(t, le) => {
                let start = index(args[1])?;
                let n = width(t);
                let end = start.checked_add(n).ok_or(Trap::Bounds)?;
                let input = self.as_bytes(v)?.get(start..end).ok_or(Trap::Bounds)?;
                let mut buffer = [0; 8];
                if matches!(op, Read(..)) {
                    if le {
                        buffer[..n].copy_from_slice(input);
                    } else {
                        buffer[8 - n..].copy_from_slice(input);
                    }
                    let bits = if le {
                        u64::from_le_bytes(buffer)
                    } else {
                        u64::from_be_bytes(buffer)
                    };
                    t.number_from_bits(bits).ok_or(Trap::SignatureMismatch)
                } else {
                    let bits = args[2].number_bits().ok_or(Trap::SignatureMismatch)?;
                    let result = self.copy_bytes(Type::Bytes, &[v])?;
                    let Stored::Bytes(range) = self.stored(result)? else {
                        return Err(Trap::InvalidHandle);
                    };
                    let offset = range.start + start;
                    self.bytes[offset..offset + n].copy_from_slice(if le {
                        buffer = bits.to_le_bytes();
                        &buffer[..n]
                    } else {
                        buffer = bits.to_be_bytes();
                        &buffer[8 - n..]
                    });
                    Ok(result)
                }
            }
            _ => self.collection_op(types, op, args, out, fuel),
        }
    }
}

impl Heap<'_> {
    // Keep ranges, not borrowed slices, across a pool growth.
    fn append_range(&mut self, v: Value, r: Range<usize>) -> Result<(), Trap> {
        if self.as_bytes(v)?.get(r.clone()).is_none() {
            return Err(Trap::Bounds);
        }
        self.append_validated_range(v, r)
    }

    fn append_validated_range(&mut self, v: Value, r: Range<usize>) -> Result<(), Trap> {
        let room = self.remaining()?;
        reserve_tail(
            &mut self.bytes,
            r.len(),
            self.limits.storage,
            room,
            &mut self.profile,
        )?;
        self.write_bytes(v, Some(r), self.bytes.len());
        Ok(())
    }

    fn copy_range(&mut self, v: Value, r: Range<usize>) -> Result<Value, Trap> {
        let bytes = self.as_bytes(v)?;
        if r == (0..bytes.len()) {
            return Ok(v);
        }
        bytes.get(r.clone()).ok_or(Trap::Bounds)?;
        self.prepare_cell()?;
        if let Some((dest, padding)) = self.reuse_bytes(r.len()) {
            self.write_bytes(v, Some(r), dest.start);
            return Ok(self.publish_cell(v.ty(), Stored::Bytes(dest), padding));
        }
        let start = self.bytes.len();
        self.append_validated_range(v, r)?;
        Ok(self.publish(v.ty(), Stored::Bytes(start..self.bytes.len())))
    }

    pub(super) fn build_text(
        &mut self,
        render: impl FnOnce(&mut Self) -> Result<(), Trap>,
    ) -> Result<Value, Trap> {
        self.prepare_cell()?;
        let start = self.bytes.len();
        if let Err(e) = render(self) {
            self.bytes.truncate(start);
            return Err(e);
        }
        Ok(self.publish_tail(Type::Str, Stored::Bytes(start..self.bytes.len())))
    }

    fn debug_text(&mut self, v: Value, fuel: &mut u64) -> Result<Value, Trap> {
        self.build_text(|h| h.escape(v, fuel))
    }

    pub(super) fn escape(&mut self, v: Value, fuel: &mut u64) -> Result<(), Trap> {
        self.append(b"\"")?;
        let len = self.as_bytes(v)?.len();
        charge(fuel, len)?;
        let mut start = 0;
        for i in 0..len {
            let c = self.as_bytes(v)?[i];
            if c == b'"' || c == b'\\' || c < 32 {
                self.append_range(v, start..i)?;
                if c < 32 {
                    let hex = b"0123456789abcdef";
                    self.append(&[
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        hex[(c >> 4) as usize],
                        hex[(c & 15) as usize],
                    ])?;
                } else {
                    self.append(&[b'\\', c])?;
                }
                start = i + 1;
            }
        }
        self.append_range(v, start..len)?;
        self.append(b"\"")
    }

    fn split_text(&mut self, v: Value, sep: Value, out: Type) -> Result<Value, Trap> {
        let n = self.as_bytes(sep)?.len();
        if n == 0 {
            return Err(Trap::Bounds);
        }
        let start = self.values.len();
        let mut at = 0;
        let mut parts = arrayvec::ArrayVec::<Value, 8>::new();
        let len = self.as_bytes(v)?.len();
        loop {
            let next = self.next_separator(v, at, sep)?;
            let end = next.unwrap_or(len);
            parts.push(self.copy_range(v, at..end)?);
            if next.is_none() && self.values.len() == start {
                return self.insert_values(out, &parts);
            }
            if parts.is_full() || next.is_none() {
                let room = self.remaining()?;
                reserve_tail(
                    &mut self.values,
                    parts.len(),
                    self.limits.storage,
                    room,
                    &mut self.profile,
                )?;
                self.values.extend_from_slice(&parts);
                parts.clear();
            }
            if next.is_none() {
                break;
            }
            at = end + n;
        }
        self.prepare_cell()?;
        Ok(self.publish_tail(out, Stored::Values(start..self.values.len())))
    }

    fn next_separator(&self, v: Value, start: usize, sep: Value) -> Result<Option<usize>, Trap> {
        let pattern = self.as_bytes(sep)?;
        let rest = &self.as_bytes(v)?[start..];
        let pos = if let [byte] = pattern {
            rest.iter().position(|b| b == byte)
        } else {
            rest.windows(pattern.len()).position(|s| s == pattern)
        };
        Ok(pos.map(|i| i + start))
    }

    fn text_operation(
        &mut self,
        op: Library,
        args: &[Value],
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        use Library::*;
        let v = args[0];
        self.build_text(|h| {
            match op {
                Trim | TrimStart | TrimEnd => {
                    let s = h.as_str(v)?;
                    let start = if matches!(op, TrimEnd) {
                        0
                    } else {
                        s.len() - s.trim_start().len()
                    };
                    let end = if matches!(op, TrimStart) {
                        s.len()
                    } else {
                        s.trim_end().len()
                    };
                    h.append_range(v, start..end.max(start))?;
                }
                Join => {
                    for i in 0..h.values(v)?.len() {
                        let item = h.values(v)?[i];
                        if i > 0 {
                            let n = h.as_bytes(args[1])?.len();
                            charge(fuel, n)?;
                            h.append_range(args[1], 0..n)?;
                        }
                        let n = h.as_bytes(item)?.len();
                        charge(fuel, n)?;
                        h.append_range(item, 0..n)?;
                    }
                }
                Upper | Lower => {
                    let mut i = 0;
                    while i < h.as_bytes(v)?.len() {
                        let c = crate::native::scalar_at(h.as_bytes(v)?, i, false)?;
                        i += c.len_utf8();
                        let mut emit = |ch: char| h.append(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        if matches!(op, Upper) {
                            c.to_uppercase().try_for_each(&mut emit)?;
                        } else {
                            c.to_lowercase().try_for_each(&mut emit)?;
                        }
                    }
                }
                Replace => {
                    let n = h.as_bytes(args[1])?.len();
                    if n == 0 {
                        return Err(Trap::Bounds);
                    }
                    let size = h.as_bytes(args[2])?.len();
                    let mut at = 0;
                    while let Some(end) = h.next_separator(v, at, args[1])? {
                        charge(fuel, size)?;
                        h.append_range(v, at..end)?;
                        h.append_range(args[2], 0..size)?;
                        at = end + n;
                    }
                    h.append_range(v, at..h.as_bytes(v)?.len())?;
                }
                _ => return Err(Trap::SignatureMismatch),
            }
            Ok(())
        })
    }

    fn collection_op(
        &mut self,
        types: &Registry,
        op: Library,
        args: &[Value],
        out: Type,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        use Library::*;
        let v = args[0];
        let Stored::Values(src) = self.stored(v)? else {
            return Err(Trap::InvalidHandle);
        };
        let mut src = src.clone();
        let mut skip = None;
        let mut insert = None;
        let mut stride = 1;
        match op {
            Contains => {
                for &item in &self.values[src] {
                    if matches!(item.ty(), Type::Str | Type::Bytes) {
                        charge(fuel, self.as_bytes(item)?.len())?;
                    }
                    if self.equal(item, args[1])? {
                        return Ok(Value::Bool(true));
                    }
                }
                return Ok(Value::Bool(false));
            }
            Values(_) => {
                stride = 2;
                if !src.is_empty() {
                    src.start += 1;
                }
            }
            ContainsKey | Remove | Entry(_)
                if matches!(kind(types, v.ty()), Some(Kind::Map(..))) =>
            {
                let key = args[1];
                if matches!(key.ty(), Type::Str | Type::Bytes) {
                    charge(
                        fuel,
                        (src.len() / 2).saturating_mul(self.as_bytes(key)?.len()),
                    )?;
                }
                let pos = self.map_find(v, key)?;
                match op {
                    ContainsKey => return Ok(Value::Bool(pos.is_some())),
                    Entry(_) => {
                        return match pos {
                            Some(i) => self.pack(types, out, 0, &[self.values[src.start + i + 1]]),
                            None => self.pack(types, out, 1, &[]),
                        };
                    }
                    _ => {
                        if let Some(i) = pos {
                            skip = Some(src.start + i..src.start + i + 2);
                        } else {
                            return Ok(v);
                        }
                    }
                }
            }
            Insert => {
                let at = index(args[1])?;
                if at > src.len() {
                    return Err(Trap::Bounds);
                }
                insert = Some(at);
            }
            Remove => {
                let at = index(args[1])?;
                if at >= src.len() {
                    return Err(Trap::Bounds);
                }
                skip = Some(src.start + at..src.start + at + 1);
            }
            Slice => {
                let r = index(args[1])?..index(args[2])?;
                if r.start > r.end || r.end > src.len() {
                    return Err(Trap::Bounds);
                }
                if r == (0..src.len()) {
                    return Ok(v);
                }
                src = src.start + r.start..src.start + r.end;
            }
            Sort => {
                let mut max = 1;
                for &x in &self.values[src.clone()] {
                    if x.ty() == Type::Str {
                        max = max.max(self.as_bytes(x)?.len());
                    }
                }
                charge(
                    fuel,
                    src.len()
                        .saturating_mul(src.len().max(1).ilog2() as usize + 1)
                        .saturating_mul(max),
                )?;
            }
            Reverse => {}
            _ => return Err(Trap::SignatureMismatch),
        }
        let count = src.len().div_ceil(stride) - skip.as_ref().map_or(0, Range::len)
            + usize::from(insert.is_some());
        let room = self.prepare()?;
        let dest = reserve_tail(
            &mut self.values,
            count,
            self.limits.storage,
            room,
            &mut self.profile,
        )?;
        if let Some(at) = insert {
            self.values.extend_from_within(src.start..src.start + at);
            self.values.push(args[2]);
            self.values.extend_from_within(src.start + at..src.end);
        } else if let Some(r) = skip {
            self.values.extend_from_within(src.start..r.start);
            self.values.extend_from_within(r.end..src.end);
        } else {
            if stride == 1 {
                self.values.extend_from_within(src);
            } else {
                for i in src.step_by(stride) {
                    self.values.push(self.values[i]);
                }
            }
        }
        let slice = &mut self.values[dest.clone()];
        if matches!(op, Reverse) {
            slice.reverse();
        }
        if matches!(op, Sort) {
            let text = |h: Handle| {
                self.cells[h.index as usize]
                    .data
                    .as_ref()
                    .unwrap()
                    .bytes(&self.bytes)
                    .unwrap()
            };
            slice.sort_unstable_by(|a, b| match (*a, *b) {
                (Value::Bool(x), Value::Bool(y)) => x.cmp(&y),
                (Value::F32(x), Value::F32(y)) => x.total_cmp(&y),
                (Value::F64(x), Value::F64(y)) => x.total_cmp(&y),
                (Value::Ref(x), Value::Ref(y)) => text(x).cmp(text(y)),
                _ => a.as_integer().cmp(&b.as_integer()),
            });
        }
        Ok(self.publish_tail(out, Stored::Values(dest)))
    }
}

fn integer_op(op: Library, args: &[Value]) -> Result<Value, Trap> {
    use Library::*;
    let ty = args[0].ty();
    let a = args[0].as_integer().ok_or(Trap::SignatureMismatch)?;
    let b = args.get(1).and_then(|v| v.as_integer()).unwrap_or(0);
    let (min, max) = ty.integer_bounds().ok_or(Trap::SignatureMismatch)?;
    let mask = max - min;
    let val = match op {
        Rem if b == 0 => return Err(Trap::DivisionByZero),
        Rem if a == min && b == -1 => return Err(Trap::Overflow),
        Rem => a % b,
        BitAnd => a & b,
        BitOr => a | b,
        BitXor => a ^ b,
        BitNot => !a,
        Shl | Shr => {
            if !(0..i128::from(mask.count_ones())).contains(&b) {
                return Err(Trap::Bounds);
            }
            if matches!(op, Shl) { a << b } else { a >> b }
        }
        _ => return Err(Trap::SignatureMismatch),
    };
    // Truncate to the declared width and restore the signed high bit.
    let bits = val & mask;
    ty.integer(if bits > max { bits - mask - 1 } else { bits })
        .ok_or(Trap::Overflow)
}

#[cfg(test)]
mod reuse_tests {
    use super::*;

    #[test]
    fn known_length_operations_reuse_holes_with_no_tail_capacity() {
        let mut rt = Runtime::new(Limits {
            storage: Storage::Fixed,
            ..Limits::default()
        });
        let mut types = Registry::new("test", 1);
        let ints = types.declare("Ints").unwrap();
        types.define(ints, Kind::Array(Type::I64)).unwrap();
        types.validate().unwrap();
        let heap = &mut rt.heap;
        heap.enable_incremental_gc();
        let v = heap.text("abc").unwrap();
        let borrowed = heap.borrow_text("世界").unwrap();
        let one = heap.array(&types, ints, &[Value::I64(1)]).unwrap();
        for _ in 0..96 {
            heap.text("dead").unwrap();
            heap.array(&types, ints, &[Value::I64(0); 2]).unwrap();
        }
        // Leave holes, then fill both partitions to isolate the reuse paths.
        assert!(rt.collect_if_needed(&[v, borrowed, one]));
        assert_eq!(rt.heap.incremental_steps(), 1);
        let heap = &mut rt.heap;
        let bytes = heap.bytes.capacity() - heap.bytes.len();
        let fields = heap.values.capacity() - heap.values.len();
        heap.bytes(&vec![0; bytes]).unwrap();
        heap.array(&types, ints, &vec![Value::I64(0); fields])
            .unwrap();
        assert_eq!(heap.bytes.capacity(), heap.bytes.len());
        assert_eq!(heap.values.capacity(), heap.values.len());
        let joined = heap.copy_bytes(Type::Str, &[v, borrowed, v]).unwrap();
        let slice = heap.copy_range(joined, 3..9).unwrap();
        let pushed = heap.update(ints, one, &[Value::I64(2)], None).unwrap();
        let scalar = heap
            .scalar_array(ints, [Value::I64(3), Value::I64(4)].into_iter())
            .unwrap();
        assert_eq!(heap.as_str(v), Ok("abc"));
        assert_eq!(heap.values(one).unwrap(), &[Value::I64(1)]);
        rt.collect(&[joined, slice, pushed, scalar]);
        assert_eq!(rt.heap.as_str(joined), Ok("abc世界abc"));
        assert_eq!(rt.heap.as_str(slice), Ok("世界"));
        assert_eq!(
            rt.heap.values(pushed).unwrap(),
            &[Value::I64(1), Value::I64(2)]
        );
        assert_eq!(
            rt.heap.values(scalar).unwrap(),
            &[Value::I64(3), Value::I64(4)]
        );
    }
}
