//! Owned C views. Keep children stable while the outer vectors grow. Callback
//! views are independent of the VM heap, including when echoed back verbatim.
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

const DEPTH: usize = 48;
const NODES: usize = 65536;
const BYTES: usize = 64 << 20;
const BAD: Trap = Trap::SignatureMismatch;

#[derive(Clone, Default)]
pub(super) struct Tags(Vec<(u32, Type)>);

impl Tags {
    pub fn register(&mut self, types: &Registry, name: &str) -> Result<u32, Trap> {
        if let Some(i) = TAGS.iter().position(|t| t.name() == name) {
            return Ok(i as u32 + 1);
        }
        let t = types.lookup(name).ok_or(BAD)?;
        if !types.is_sendable(t) {
            return Err(Trap::PermissionDenied);
        }
        if let Ok(id) = self.tag(types, t) {
            return Ok(id);
        }
        // Never recycle a named tag into another module, even after free.
        static NEXT: AtomicU32 = AtomicU32::new(256);
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Trap::HeapLimit)?;
        self.0.push((id, t));
        Ok(id)
    }
    pub fn ty(&self, types: &Registry, id: u32) -> Result<Type, Trap> {
        if id < 256 {
            return ty(types, id);
        }
        self.0.iter().find(|p| p.0 == id).map(|p| p.1).ok_or(BAD)
    }
    pub fn tag(&self, types: &Registry, t: Type) -> Result<u32, Trap> {
        if !matches!(t, Type::Named(_)) || types.lookup("void") == Some(t) {
            return tag(types, t);
        }
        self.0.iter().find(|p| p.1 == t).map(|p| p.0).ok_or(BAD)
    }
}

#[derive(Default)]
pub(super) struct Arena {
    strings: Vec<Box<[u8]>>,
    fields: Vec<Box<[CValue]>>,
    nodes: usize,
    bytes: usize,
}

fn space<T>(len: usize) -> Result<Vec<T>, Trap> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| Trap::OutOfMemory)?;
    Ok(v)
}

impl Arena {
    fn node(&mut self, depth: usize) -> Result<(), Trap> {
        if depth >= DEPTH {
            return Err(Trap::HeapLimit);
        }
        if depth == 0 {
            self.reserve_nodes(1)?;
        }
        Ok(())
    }
    // Reserve all children before allocating the parent buffer. Deep or
    // cyclic input cannot reserve NODES elements at each recursion level.
    fn reserve_nodes(&mut self, n: usize) -> Result<(), Trap> {
        if n > NODES - self.nodes {
            return Err(Trap::HeapLimit);
        }
        self.nodes += n;
        Ok(())
    }
    fn charge(&mut self, len: usize) -> Result<(), Trap> {
        if len > BYTES - self.bytes {
            return Err(Trap::HeapLimit);
        }
        self.bytes += len;
        Ok(())
    }
    // SAFETY: all buffers reachable from value obey the header contract.
    pub unsafe fn decode(
        &mut self,
        tags: &Tags,
        types: &Registry,
        heap: &mut Heap,
        value: CValue,
        expected: Type,
        depth: usize,
    ) -> Result<Value, Trap> {
        self.node(depth)?;
        if tags.ty(types, value.tag)? != expected {
            return Err(BAD);
        }
        if expected == Type::Type {
            let id = u32::try_from(value.bits).map_err(|_| BAD)?;
            return Ok(Value::Type(tags.ty(types, id)?));
        }
        if matches!(expected, Type::Str | Type::Bytes | Type::Atom) {
            self.charge(value.len)?;
        }
        if value.tag < 256 {
            return unsafe { value.decode_scalar(types, heap) };
        }
        self.reserve_nodes(value.len)?;
        let variant = usize::try_from(value.bits).map_err(|_| Trap::InvalidVariant)?;
        let desc = types.descriptor(expected).ok_or(BAD)?;
        let mut children = space(value.len)?;
        let ptr = value.data.cast::<CValue>();
        if value.len != 0 && !ptr.is_aligned() {
            return Err(Trap::InvalidHandle);
        }
        let items = unsafe { input(ptr, value.len) }.map_err(|_| Trap::InvalidHandle)?;
        let mut push = |v, t| {
            children.push(unsafe { self.decode(tags, types, heap, v, t, depth + 1) }?);
            Ok::<_, Trap>(())
        };
        match desc.kind {
            Kind::Array(elem) if variant == 0 => {
                for &v in items {
                    push(v, elem)?;
                }
                heap.array(types, expected, &children)
            }
            Kind::Map(k, v) if variant == 0 && items.len().is_multiple_of(2) => {
                for pair in items.as_chunks::<2>().0 {
                    push(pair[0], k)?;
                    push(pair[1], v)?;
                }
                heap.map(types, expected, &children)
            }
            Kind::Struct(_) | Kind::Enum(_) => {
                let case = types
                    .variant(expected, variant)
                    .ok_or(Trap::InvalidVariant)?;
                if items.len() != case.fields.len() {
                    return Err(BAD);
                }
                for (&v, (_, t)) in items.iter().zip(&case.fields) {
                    push(v, *t)?;
                }
                heap.pack(types, expected, variant, &children)
            }
            _ => Err(BAD),
        }
    }

    pub fn encode(
        &mut self,
        tags: &Tags,
        types: &Registry,
        heap: &Heap,
        value: Value,
        depth: usize,
    ) -> Result<CValue, Trap> {
        let t = value.ty();
        if types.inline(t) && types.lookup("void") != Some(t) {
            return self.record(tags, types, heap, t, heap.values(value)?, depth);
        }
        self.node(depth)?;
        let mut out = CValue {
            tag: tags.tag(types, t)?,
            ..CValue::default()
        };
        match value {
            Value::Type(t) => out.bits = tags.tag(types, t)?.into(),
            Value::Ref(_) if matches!(t, Type::Str | Type::Bytes | Type::Atom) => {
                let data = heap.as_bytes(value)?;
                self.charge(data.len())?;
                let mut buf = space(data.len())?;
                buf.extend_from_slice(data);
                let buf = buf.into_boxed_slice();
                out.data = buf.as_ptr();
                out.len = buf.len();
                self.strings.push(buf);
            }
            Value::Ref(_) if out.tag != 0 => {
                let values = heap.values(value)?;
                self.reserve_nodes(values.len())?;
                let mut children = space(values.len())?;
                for &v in values {
                    children.push(self.encode(tags, types, heap, v, depth + 1)?);
                }
                self.attach(&mut out, children);
            }
            _ => return CValue::encode_scalar(types, value),
        }
        Ok(out)
    }

    fn record(
        &mut self,
        tags: &Tags,
        types: &Registry,
        heap: &Heap,
        t: Type,
        slots: &[Value],
        depth: usize,
    ) -> Result<CValue, Trap> {
        self.node(depth)?;
        let Some((&Value::I64(index), mut slots)) = slots.split_first() else {
            return Err(BAD);
        };
        let case = types
            .variant(t, usize::try_from(index).map_err(|_| BAD)?)
            .ok_or(Trap::InvalidVariant)?;
        let mut out = CValue {
            tag: tags.tag(types, t)?,
            bits: index as u64,
            ..CValue::default()
        };
        self.reserve_nodes(case.fields.len())?;
        let mut children = space(case.fields.len())?;
        for (_, field) in &case.fields {
            let (head, tail) = slots.split_at_checked(types.width(*field)).ok_or(BAD)?;
            slots = tail;
            children.push(if types.inline(*field) {
                self.record(tags, types, heap, *field, head, depth + 1)?
            } else {
                self.encode(tags, types, heap, *head.first().ok_or(BAD)?, depth + 1)?
            });
        }
        self.attach(&mut out, children);
        Ok(out)
    }
    fn attach(&mut self, out: &mut CValue, items: Vec<CValue>) {
        if items.is_empty() {
            return;
        }
        let buf = items.into_boxed_slice();
        out.data = buf.as_ptr().cast();
        out.len = buf.len();
        self.fields.push(buf);
    }
}
