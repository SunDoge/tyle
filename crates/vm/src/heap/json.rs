//! Schema-directed JSON. Keep offsets, never slices, across payload growth.
//! No DOM or host strings are allocated while running a script.
use super::*;
use Trap::Decode;

impl Heap<'_> {
    pub(crate) fn decode(
        &mut self,
        types: &Registry,
        t: Type,
        input: Value,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let src = 0..self.as_bytes(input)?.len();
        let mut p = Parser {
            src,
            fuel,
            input,
            types,
            h: self,
        };
        let value = p.value(t, 0)?;
        p.ws();
        if !p.src.is_empty() {
            return Err(Decode);
        }
        Ok(value)
    }
    pub(super) fn append(&mut self, b: &[u8]) -> Result<(), Trap> {
        let room = self.limits.bytes.saturating_sub(self.reserved());
        reserve_tail(
            &mut self.bytes,
            b.len(),
            self.limits.storage,
            room,
            &mut self.profile,
        )?;
        self.bytes.extend_from_slice(b);
        Ok(())
    }
    pub(crate) fn reflect_methods(&mut self, types: &Registry, ty: Type) -> Result<Value, Trap> {
        self.prepare()?;
        let start = self.bytes.len();
        let result = (|| {
            self.append(b"[")?;
            for (i, m) in types.methods(ty).enumerate() {
                if i > 0 {
                    self.append(b",")?;
                }
                self.append(br#"{"name":"#)?;
                self.quoted(&m.name)?;
                self.append(br#","signature":"#)?;
                self.quoted(&m.signature)?;
                self.append(br#","imported":"#)?;
                self.append(if m.imported { b"true" } else { b"false" })?;
                self.append(br#","no_suspend":"#)?;
                self.append(if m.no_suspend { b"true" } else { b"false" })?;
                self.append(b"}")?;
            }
            self.append(b"]")
        })();
        if let Err(e) = result {
            self.bytes.truncate(start);
            return Err(e);
        }
        Ok(self.publish_tail(Type::Str, Stored::Bytes(start..self.bytes.len())))
    }
    pub(crate) fn reflect(
        &mut self,
        desc: &Descriptor,
        types: &Registry,
        variants: bool,
    ) -> Result<Value, Trap> {
        self.prepare()?;
        let start = self.bytes.len();
        let result = self.write_schema(desc, types, variants);
        if let Err(e) = result {
            self.bytes.truncate(start);
            return Err(e);
        }
        Ok(self.publish_tail(Type::Str, Stored::Bytes(start..self.bytes.len())))
    }
    fn quoted(&mut self, text: &str) -> Result<(), Trap> {
        self.append(b"\"")?;
        for c in text.chars() {
            match c {
                '"' => self.append(br#"\""#)?,
                '\\' => self.append(br#"\\"#)?,
                '\n' => self.append(br"\n")?,
                '\r' => self.append(br"\r")?,
                '\t' => self.append(br"\t")?,
                '\x08' => self.append(br"\b")?,
                '\x0c' => self.append(br"\f")?,
                '\0'..='\x1f' => {
                    let hex = b"0123456789abcdef";
                    let n = c as usize;
                    self.append(&[b'\\', b'u', b'0', b'0', hex[n >> 4], hex[n & 15]])?;
                }
                _ => self.append(c.encode_utf8(&mut [0; 4]).as_bytes())?,
            }
        }
        self.append(b"\"")
    }
    fn write_schema(
        &mut self,
        desc: &Descriptor,
        types: &Registry,
        variants: bool,
    ) -> Result<(), Trap> {
        self.append(b"[")?;
        for (index, v) in desc.variants().iter().enumerate() {
            if !variants && !matches!(desc.kind, Kind::Struct(_)) {
                break;
            }
            if index > 0 {
                self.append(b",")?;
            }
            if variants {
                self.append(br#"{"fields":["#)?;
            }
            for (i, (name, t)) in v.fields.iter().enumerate() {
                if i > 0 {
                    self.append(b",")?;
                }
                self.append(br#"{"name":"#)?;
                self.quoted(name)?;
                self.append(br#","type":"#)?;
                self.quoted(types.name(*t))?;
                self.append(b"}")?;
            }
            if variants {
                self.append(br#"],"name":"#)?;
                self.quoted(&v.name)?;
                self.append(b"}")?;
            }
        }
        self.append(b"]")
    }
}

struct Parser<'h, 'a> {
    fuel: &'h mut u64,
    src: Range<usize>,
    input: Value,
    types: &'h Registry,
    h: &'h mut Heap<'a>,
}
impl<'a> Parser<'_, 'a> {
    fn source(&self) -> &[u8] {
        // No collection or handle invalidation during decoding.
        self.h.as_bytes(self.input).expect("validated JSON source")
    }
    fn peek(&self) -> Option<u8> {
        self.source()[self.src.clone()].first().copied()
    }
    fn byte(&mut self) -> Result<u8, Trap> {
        let index = self.src.next().ok_or(Decode)?;
        Ok(self.source()[index])
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.src.start += 1;
        }
    }
    fn expect(&mut self, b: u8) -> Result<(), Trap> {
        self.ws();
        if self.byte()? != b {
            return Err(Decode);
        }
        Ok(())
    }
    fn hex(&mut self) -> Result<u32, Trap> {
        let mut n = 0;
        for _ in 0..4 {
            n = n * 16 + (self.byte()? as char).to_digit(16).ok_or(Decode)?;
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<Range<usize>, Trap> {
        self.expect(b'"')?;
        let start = self.h.bytes.len();
        loop {
            let b = self.byte()?;
            match b {
                b'"' => break,
                0..=31 => return Err(Decode),
                b'\\' => match self.byte()? {
                    b'u' => {
                        let mut n = self.hex()?;
                        if (0xd800..=0xdbff).contains(&n) {
                            if self.byte()? != b'\\' || self.byte()? != b'u' {
                                return Err(Decode);
                            }
                            let low = self.hex()?;
                            if !(0xdc00..=0xdfff).contains(&low) {
                                return Err(Decode);
                            }
                            n = 0x10000 + ((n - 0xd800) << 10) + (low - 0xdc00);
                        }
                        let c = char::from_u32(n).ok_or(Decode)?;
                        self.h.append(c.encode_utf8(&mut [0; 4]).as_bytes())?;
                    }
                    x => {
                        let c = match x {
                            b'"' | b'/' | b'\\' => x,
                            b'b' => 8,
                            b'f' => 12,
                            b'n' => 10,
                            b'r' => 13,
                            b't' => 9,
                            _ => return Err(Decode),
                        };
                        self.h.append(&[c])?;
                    }
                },
                _ => self.h.append(&[b])?,
            }
        }
        Ok(start..self.h.bytes.len())
    }
    fn digits(&mut self) -> Result<(), Trap> {
        let start = self.src.start;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.src.start += 1;
        }
        if start == self.src.start {
            return Err(Decode);
        }
        Ok(())
    }
    fn number(&mut self, t: Type) -> Result<Value, Trap> {
        let start = self.src.start;
        if self.peek() == Some(b'-') {
            self.src.start += 1;
        }
        if self.peek() == Some(b'0') {
            self.src.start += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == Some(b'.') {
            self.src.start += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.src.start += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.src.start += 1;
            }
            self.digits()?;
        }
        let text =
            std::str::from_utf8(&self.source()[start..self.src.start]).map_err(|_| Decode)?;
        if t.is_integer() {
            if text == "-0" {
                return Err(Decode);
            }
            return t.integer(text.parse().map_err(|_| Decode)?).ok_or(Decode);
        }
        let n = text.parse::<f64>().map_err(|_| Decode)?;
        match t {
            Type::F32 if (n as f32).is_finite() => Ok(Value::F32(n as f32)),
            Type::F64 if n.is_finite() => Ok(Value::F64(n)),
            _ => Err(Decode),
        }
    }
    // Count top-level elements before reserving a contiguous result. Actual
    // validation (including delimiters and escapes) happens in value().
    fn count(&self, close: u8) -> Result<usize, Trap> {
        let mut depth = 0usize;
        let mut string = false;
        let mut bytes = self.source()[self.src.clone()].iter();
        let mut n = 1;
        while let Some(b) = bytes.next() {
            match *b {
                b'\\' if string => {
                    bytes.next().ok_or(Decode)?;
                }
                b'"' => string = !string,
                _ if string => (),
                c if c == close && depth == 0 => return Ok(n),
                b',' if depth == 0 => n += 1,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.checked_sub(1).ok_or(Decode)?,
                _ => (),
            }
        }
        Err(Decode)
    }
    fn block(&mut self, n: usize) -> Result<Range<usize>, Trap> {
        let room = self.h.prepare()?;
        let r = reserve_tail(
            &mut self.h.values,
            n,
            self.h.limits.storage,
            room,
            &mut self.h.profile,
        )?;
        self.h.values.resize(r.end, Value::Bool(false));
        Ok(r)
    }
    fn map(&mut self, element: Type, depth: usize) -> Result<Stored<'a>, Trap> {
        self.expect(b'{')?;
        self.ws();
        let n = if self.peek() == Some(b'}') {
            0
        } else {
            self.count(b'}')?
        };
        let r = self.block(n.checked_mul(2).ok_or(Trap::HeapLimit)?)?;
        for i in r.clone().step_by(2) {
            if i != r.start {
                self.expect(b',')?;
            }
            self.h.values[i] = self.value(Type::Str, depth + 1)?;
            self.expect(b':')?;
            self.h.values[i + 1] = self.value(element, depth + 1)?;
        }
        self.expect(b'}')?;
        // Every key owns a distinct live cell. Sort those cell indices
        // after the free prefix without narrowing offsets into the value pool.
        let Heap {
            cells,
            free,
            values,
            bytes,
            ..
        } = self.h;
        let key = |i: u32| {
            let Some(Stored::Bytes(range)) = &cells[i as usize].data else {
                unreachable!()
            };
            &bytes[range.clone()]
        };
        let start = free.len();
        debug_assert!(n <= free.capacity() - start);
        for i in r.clone().step_by(2) {
            let Value::Ref(h) = values[i] else {
                unreachable!()
            };
            free.push(h.index());
        }
        let work = &mut free[start..];
        work.sort_unstable_by(|&a, &b| key(a).cmp(key(b)));
        let duplicate = work.windows(2).any(|pair| key(pair[0]) == key(pair[1]));
        free.truncate(start);
        if duplicate {
            return Err(Decode);
        }
        Ok(Stored::Values(r))
    }

    fn aggregate(&mut self, t: Type, tag: usize) -> Result<Range<usize>, Trap> {
        let width = self.types.width(t);
        if !(1..=MAX_WIDTH).contains(&width) {
            return Err(Decode);
        }
        let r = self.block(width)?;
        self.h.values[r.start] = Value::I64(tag as i64);
        Ok(r)
    }

    fn field(&mut self, r: &Range<usize>, off: usize, t: Type, depth: usize) -> Result<(), Trap> {
        let value = self.value(t, depth + 1)?;
        let at = r.start + off;
        if self.types.inline(t) {
            let Stored::Values(src) = self.h.stored(value)? else {
                return Err(Decode);
            };
            let src = src.clone();
            if at + src.len() > r.end {
                return Err(Decode);
            }
            self.h.values.copy_within(src, at);
        } else {
            if at >= r.end {
                return Err(Decode);
            }
            self.h.values[at] = value;
        }
        Ok(())
    }

    fn named(&mut self, t: Type, tag: usize, depth: usize) -> Result<Stored<'a>, Trap> {
        let fields = &self.types.variant(t, tag).ok_or(Decode)?.fields;
        self.expect(b'{')?;
        let r = self.aggregate(t, tag)?;
        if fields.len() >= r.len() {
            return Err(Decode);
        }
        let mut seen = [false; MAX_WIDTH];
        self.ws();
        if self.peek() != Some(b'}') {
            loop {
                let key = self.string()?;
                let index = fields.iter().enumerate().position(|(i, (name, _))| {
                    self.types.wire_name(t, i, name).as_bytes() == &self.h.bytes[key.clone()]
                });
                self.h.bytes.truncate(key.start);
                let index = index.ok_or(Decode)?;
                if std::mem::replace(&mut seen[index], true) {
                    return Err(Decode);
                }
                self.expect(b':')?;
                let (offset, field) = self.types.field(t, tag, index).ok_or(Decode)?;
                self.field(&r, offset, field, depth)?;
                self.ws();
                if self.peek() != Some(b',') {
                    break;
                }
                self.byte()?;
            }
        }
        self.expect(b'}')?;
        for (index, (_, ty)) in fields.iter().enumerate() {
            if !seen[index] {
                let (offset, _) = self.types.field(t, tag, index).ok_or(Decode)?;
                if offset >= r.len() {
                    return Err(Decode);
                }
                let value = match self
                    .types
                    .json_rule(t, index)
                    .and_then(|r| r.default.as_ref())
                {
                    Some(JsonDefault::Scalar(v)) => *v,
                    Some(JsonDefault::Text(s)) => {
                        *self.fuel = self
                            .fuel
                            .checked_sub(s.len() as u64)
                            .ok_or(Trap::OutOfFuel)?;
                        self.h.text(s)?
                    }
                    None => {
                        self.types.option_element(*ty).ok_or(Decode)?;
                        Value::I64(1)
                    }
                };
                self.h.values[r.start + offset] = value;
            }
        }
        Ok(Stored::Values(r))
    }

    fn tuple(
        &mut self,
        t: Type,
        tag: usize,
        v: &Variant,
        depth: usize,
    ) -> Result<Stored<'a>, Trap> {
        let r = self.aggregate(t, tag)?;
        let tuple = v.fields.len() != 1;
        if tuple {
            self.expect(b'[')?;
        }
        let mut offset = 1;
        for (i, (_, field)) in v.fields.iter().enumerate() {
            if i != 0 {
                self.expect(b',')?;
            }
            self.field(&r, offset, *field, depth)?;
            offset += self.types.width(*field);
        }
        if tuple {
            self.expect(b']')?;
        }
        Ok(Stored::Values(r))
    }
    fn enumeration(
        &mut self,
        t: Type,
        variants: &[Variant],
        depth: usize,
    ) -> Result<Stored<'a>, Trap> {
        if let Some(element) = self.types.option_element(t) {
            let none = self.peek() == Some(b'n');
            let r = self.aggregate(t, usize::from(none))?;
            if none {
                for &b in b"null" {
                    if self.byte()? != b {
                        return Err(Decode);
                    }
                }
            } else {
                self.field(&r, 1, element, depth)?;
            }
            return Ok(Stored::Values(r));
        }
        // Externally tagged unions: "Unit", {"Tuple":[...]}, {"Named":{...}}.
        let unit = self.peek() == Some(b'"');
        if !unit {
            self.expect(b'{')?;
        }
        let key = self.string()?;
        let tag = variants
            .iter()
            .position(|v| v.name.as_bytes() == &self.h.bytes[key.clone()]);
        self.h.bytes.truncate(key.start);
        let tag = tag.ok_or(Decode)?;
        let v = &variants[tag];
        if unit {
            if v.shape != Shape::Unit {
                return Err(Decode);
            }
            return Ok(Stored::Values(self.aggregate(t, tag)?));
        }
        self.expect(b':')?;
        let data = match v.shape {
            Shape::Unit => return Err(Decode),
            Shape::Named => self.named(t, tag, depth)?,
            Shape::Tuple => self.tuple(t, tag, v, depth)?,
        };
        self.expect(b'}')?;
        Ok(data)
    }
    fn value(&mut self, t: Type, depth: usize) -> Result<Value, Trap> {
        if depth > 48 {
            return Err(Trap::HeapLimit);
        }
        self.ws();
        let data = match t {
            Type::Str => {
                self.h.prepare()?;
                Stored::Bytes(self.string()?)
            }
            Type::Bool => {
                let b = self.peek() == Some(b't');
                let literal: &[u8] = if b { b"true" } else { b"false" };
                for &c in literal {
                    if self.byte()? != c {
                        return Err(Decode);
                    }
                }
                return Ok(Value::Bool(b));
            }
            t if t.is_numeric() => return self.number(t),
            _ => match &self.types.descriptor(t).ok_or(Decode)?.kind {
                Kind::Array(element) => {
                    self.expect(b'[')?;
                    self.ws();
                    let n = if self.peek() == Some(b']') {
                        0
                    } else {
                        self.count(b']')?
                    };
                    let r = self.block(n)?;
                    for i in r.clone() {
                        if i != r.start {
                            self.expect(b',')?;
                        }
                        self.h.values[i] = self.value(*element, depth + 1)?;
                    }
                    self.expect(b']')?;
                    Stored::Values(r)
                }
                Kind::Struct(v) if v.shape == Shape::Tuple => self.tuple(t, 0, v, depth)?,
                Kind::Struct(_) => self.named(t, 0, depth)?,
                Kind::Map(Type::Str, element) => self.map(*element, depth)?,
                Kind::Enum(variants) => self.enumeration(t, variants, depth)?,
                _ => return Err(Decode),
            },
        };
        self.h.prepare()?;
        Ok(self.h.publish(t, data))
    }
}

// The encoder only grows the byte pool. Inline fields are read by offset
// from the existing value pool, avoiding boxing and temporary JSON trees.
struct Encoder<'h, 'a> {
    h: &'h mut Heap<'a>,
    types: &'h Registry,
    fuel: &'h mut u64,
}
impl Heap<'_> {
    pub(crate) fn encode_json(
        &mut self,
        types: &Registry,
        v: Value,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        self.build_text(|h| Encoder { h, types, fuel }.value(v, 0))
    }
}
impl Encoder<'_, '_> {
    fn name(&mut self, s: &str) -> Result<(), Trap> {
        library::charge(self.fuel, s.len())?;
        self.h.quoted(s)
    }
    fn value(&mut self, v: Value, depth: usize) -> Result<(), Trap> {
        use std::fmt::Write;
        if depth > 48 {
            return Err(Trap::HeapLimit);
        }
        library::charge(self.fuel, 1)?;
        if v.ty() == Type::Str {
            return self.h.escape(v, self.fuel);
        }
        if let Value::Bool(b) = v {
            return self.h.append(if b { b"true" } else { b"false" });
        }
        if v.ty().is_numeric() {
            let mut text = arrayvec::ArrayString::<384>::new();
            match v {
                Value::F32(x) if x.is_finite() => write!(text, "{x}"),
                Value::F64(x) if x.is_finite() => write!(text, "{x}"),
                _ => write!(text, "{}", v.as_integer().ok_or(Decode)?),
            }
            .map_err(|_| Decode)?;
            library::charge(self.fuel, text.len())?;
            return self.h.append(text.as_bytes());
        }
        let View::Values(_) = self.h.get(v)? else {
            return Err(Decode);
        };
        let Stored::Values(range) = self.h.stored(v)? else {
            return Err(Decode);
        };
        let range = range.clone();
        let ty = v.ty();
        match &self.types.descriptor(ty).ok_or(Decode)?.kind {
            Kind::Struct(_) | Kind::Enum(_) => self.aggregate(ty, range.start, depth),
            Kind::Array(_) | Kind::Map(Type::Str, _) => {
                let map = matches!(self.types.descriptor(ty).unwrap().kind, Kind::Map(..));
                self.h.append(if map { b"{" } else { b"[" })?;
                for (i, j) in range.step_by(if map { 2 } else { 1 }).enumerate() {
                    if i > 0 {
                        self.h.append(b",")?;
                    }
                    if map {
                        self.h.escape(self.h.values[j], self.fuel)?;
                        self.h.append(b":")?;
                    }
                    self.value(self.h.values[j + usize::from(map)], depth + 1)?;
                }
                self.h.append(if map { b"}" } else { b"]" })
            }
            _ => Err(Decode),
        }
    }
    fn aggregate(&mut self, t: Type, base: usize, depth: usize) -> Result<(), Trap> {
        if depth > 48 {
            return Err(Trap::HeapLimit);
        }
        library::charge(self.fuel, 1)?;
        let Value::I64(tag) = self.h.values[base] else {
            return Err(Decode);
        };
        let v = self.types.variant(t, tag as usize).ok_or(Decode)?;
        let option = self.types.option_element(t).is_some();
        if option && tag == 1 {
            return self.h.append(b"null");
        }
        let named = v.shape == Shape::Named;
        let tuple = v.shape == Shape::Tuple && v.fields.len() != 1;
        let tagged =
            !option && matches!(self.types.descriptor(t).ok_or(Decode)?.kind, Kind::Enum(_));
        if tagged {
            if v.shape == Shape::Unit {
                return self.name(&v.name);
            }
            self.h.append(b"{")?;
            self.name(&v.name)?;
            self.h.append(b":")?;
        }
        if named {
            self.h.append(b"{")?;
        } else if tuple {
            self.h.append(b"[")?;
        }
        let mut offset = base + 1;
        for (i, (name, field)) in v.fields.iter().enumerate() {
            if i > 0 {
                self.h.append(b",")?;
            }
            if named {
                self.name(self.types.wire_name(t, i, name))?;
                self.h.append(b":")?;
            }
            if self.types.inline(*field) {
                self.aggregate(*field, offset, depth + 1)?;
            } else {
                self.value(self.h.values[offset], depth + 1)?;
            }
            offset += self.types.width(*field);
        }
        if named {
            self.h.append(b"}")?;
        } else if tuple {
            self.h.append(b"]")?;
        }
        if tagged {
            self.h.append(b"}")?;
        }
        Ok(())
    }
}
