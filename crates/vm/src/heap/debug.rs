//! Render into the metered text pool. References and host handles are
//! intentionally leaves: do not chase cycles or expose host state.
use super::*;
use library::charge;

struct DebugWriter<'a, 'mem> {
    types: &'a Registry,
    heap: &'a mut Heap<'mem>,
    fuel: &'a mut u64,
}
impl Heap<'_> {
    pub(super) fn debug_composite(
        &mut self,
        types: &Registry,
        value: Value,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        self.build_text(|heap| DebugWriter { heap, types, fuel }.value(value, 0))
    }
}
impl DebugWriter<'_, '_> {
    fn push(&mut self, s: &str) -> Result<(), Trap> {
        charge(self.fuel, s.len())?;
        self.heap.append(s.as_bytes())
    }
    fn value(&mut self, v: Value, depth: usize) -> Result<(), Trap> {
        if depth >= 24 {
            return self.push("...");
        }
        let t = v.ty();
        match v {
            Value::Type(ty) => self.push(self.types.name(ty)),
            Value::Ref(_) if matches!(t, Type::Str | Type::Atom) => self.heap.escape(v, self.fuel),
            Value::Ref(_) if t == Type::Bytes => {
                self.push("0x")?;
                let digits = b"0123456789abcdef";
                let len = self.heap.as_bytes(v)?.len();
                charge(self.fuel, len.saturating_mul(2))?;
                for i in 0..len {
                    let b = self.heap.as_bytes(v)?[i] as usize;
                    self.heap.append(&[digits[b >> 4], digits[b & 15]])?;
                }
                Ok(())
            }
            Value::Ref(_) if self.types.inline(t) => self.record(v, t, 0, depth),
            Value::Ref(_) => {
                let kind = &self
                    .types
                    .descriptor(t)
                    .ok_or(Trap::SignatureMismatch)?
                    .kind;
                if !matches!(kind, Kind::Array(_) | Kind::Map(..)) {
                    self.push("<")?;
                    self.push(self.types.name(t))?;
                    return self.push(">");
                }
                let map = matches!(kind, Kind::Map(..));
                self.push(if map { "{" } else { "[" })?;
                for i in 0..self.heap.values(v)?.len() {
                    if i > 0 {
                        self.push(if map && i % 2 == 1 { ": " } else { ", " })?;
                    }
                    self.value(self.heap.values(v)?[i], depth + 1)?;
                }
                self.push(if map { "}" } else { "]" })
            }
            _ => self.push(&library::scalar_text(Format::Debug, v)?),
        }
    }
    // Nested inline fields share the outer record's flat payload.
    fn record(&mut self, v: Value, t: Type, base: usize, depth: usize) -> Result<(), Trap> {
        if depth >= 24 {
            return self.push("...");
        }
        let Some(Value::I64(tag)) = self.heap.values(v)?.get(base) else {
            return Err(Trap::InvalidVariant);
        };
        let variant = self
            .types
            .variant(t, *tag as usize)
            .ok_or(Trap::InvalidVariant)?;
        let name = self.types.name(t);
        let array = self.types.fixed_array(t).is_some();
        if !array && !name.starts_with("Tuple<") {
            self.push(name)?;
            if matches!(
                self.types.descriptor(t).map(|d| &d.kind),
                Some(Kind::Enum(_) | Kind::Interface(_))
            ) {
                self.push("::")?;
                self.push(&variant.name)?;
            }
        }
        let (open, close) = match variant.shape {
            Shape::Unit => return Ok(()),
            Shape::Named if variant.fields.is_empty() => return self.push(" {}"),
            Shape::Named => (" { ", " }"),
            Shape::Tuple if array => ("[", "]"),
            Shape::Tuple => ("(", ")"),
        };
        self.push(open)?;
        let mut at = base + 1;
        for (i, (field, ty)) in variant.fields.iter().enumerate() {
            if i > 0 {
                self.push(", ")?;
            }
            if variant.shape == Shape::Named {
                self.push(field)?;
                self.push(": ")?;
            }
            if self.types.inline(*ty) {
                self.record(v, *ty, at, depth + 1)?;
            } else {
                let value = *self.heap.values(v)?.get(at).ok_or(Trap::InvalidHandle)?;
                self.value(value, depth + 1)?;
            }
            at += self.types.width(*ty);
        }
        self.push(close)
    }
}
