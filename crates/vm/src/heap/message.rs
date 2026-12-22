//! In-process value snapshots for instances of one verified module.
//! Children precede their parent, including the flat tag and padding slots
//! of inline values. No handle, pointer or bytecode crosses this boundary.
use super::*;

#[derive(Clone, Copy, Debug)]
pub struct MessageLimits {
    /// Scalars, byte strings and aggregate nodes, including inline slots.
    pub nodes: usize,
    /// Total string, byte and atom contents, excluding node storage.
    pub bytes: usize,
}

impl Default for MessageLimits {
    fn default() -> Self {
        Self {
            nodes: 65536,
            bytes: 1 << 20,
        }
    }
}

#[derive(Debug)]
enum Part {
    Scalar(Value),
    Bytes(Type, Range<usize>),
    Fields(Type, usize),
}

/// Opaque, owned, and independent of the source heap. Not a wire format.
#[derive(Debug)]
pub struct MessagePayload {
    registry: u32,
    parts: Vec<Part>,
    bytes: Vec<u8>,
}

impl MessagePayload {
    pub fn registry_id(&self) -> u32 {
        self.registry
    }
    pub fn ty(&self) -> Type {
        match self.parts.last().unwrap() {
            Part::Scalar(value) => value.ty(),
            Part::Bytes(t, _) | Part::Fields(t, _) => *t,
        }
    }

    pub fn capture(
        types: &Registry,
        heap: &Heap,
        value: Value,
        limits: MessageLimits,
    ) -> Result<Self, Trap> {
        if types.identity() == 0 {
            return Err(Trap::InvalidHandle);
        }
        let mut payload = Self {
            registry: types.identity(),
            parts: Vec::new(),
            bytes: Vec::new(),
        };
        let mut remaining = limits.nodes;
        payload.visit(types, heap, value, &mut remaining, limits.bytes, 64)?;
        Ok(payload)
    }

    fn visit(
        &mut self,
        types: &Registry,
        heap: &Heap,
        value: Value,
        remaining: &mut usize,
        byte_limit: usize,
        depth: usize,
    ) -> Result<(), Trap> {
        *remaining = remaining.checked_sub(1).ok_or(Trap::HeapLimit)?;
        if depth == 0 {
            return Err(Trap::HeapLimit);
        }
        if !types.is_sendable(value.ty()) {
            return Err(Trap::PermissionDenied);
        }
        heap.validate(types, value)?;
        let part = match value {
            Value::Ref(h) => match h.ty() {
                ty @ (Type::Str | Type::Bytes | Type::Atom) => {
                    let data = heap.as_bytes(value)?;
                    let start = self.bytes.len();
                    if data.len() > byte_limit - start {
                        return Err(Trap::HeapLimit);
                    }
                    self.bytes
                        .try_reserve(data.len())
                        .map_err(|_| Trap::OutOfMemory)?;
                    self.bytes.extend_from_slice(data);
                    Part::Bytes(ty, start..self.bytes.len())
                }
                ty => {
                    let fields = heap.values(value)?;
                    if fields.len() > *remaining {
                        return Err(Trap::HeapLimit);
                    }
                    for &field in fields {
                        self.visit(types, heap, field, remaining, byte_limit, depth - 1)?;
                    }
                    Part::Fields(ty, fields.len())
                }
            },
            scalar => Part::Scalar(scalar),
        };
        self.parts.try_reserve(1).map_err(|_| Trap::OutOfMemory)?;
        self.parts.push(part);
        Ok(())
    }

    /// Rebuild references in the receiving heap. No safe point can occur
    /// while the temporary value stack holds the only roots.
    pub fn restore(
        self,
        types: &Registry,
        heap: &mut Heap,
        limits: MessageLimits,
    ) -> Result<Value, Trap> {
        self.check_limits(types, limits)?;
        self.rebuild(types, heap)
    }

    /// Restore between invocations, with all transient host roots supplied.
    /// A previous call can leave unreachable arguments live until the next
    /// safe point. Retry only the owned snapshot, never a script or callback.
    pub fn restore_between_calls(
        self,
        types: &Registry,
        runtime: &mut Runtime,
        limits: MessageLimits,
        roots: &[Value],
    ) -> Result<Value, Trap> {
        self.check_limits(types, limits)?;
        let had_objects = runtime.heap.live() != 0;
        let mut result = self.rebuild(types, &mut runtime.heap);
        if result == Err(Trap::HeapLimit) && had_objects {
            runtime.collect(roots);
            result = self.rebuild(types, &mut runtime.heap);
        }
        if result.is_err() {
            // Partial copies have no roots once rebuild has returned.
            runtime.collect(roots);
        }
        result
    }

    fn check_limits(&self, types: &Registry, limits: MessageLimits) -> Result<(), Trap> {
        if self.registry != types.identity() {
            return Err(Trap::InvalidHandle);
        }
        if self.parts.len() > limits.nodes || self.bytes.len() > limits.bytes {
            return Err(Trap::HeapLimit);
        }
        Ok(())
    }

    fn rebuild(&self, types: &Registry, heap: &mut Heap) -> Result<Value, Trap> {
        let mut stack = Vec::new();
        stack
            .try_reserve_exact(self.parts.len())
            .map_err(|_| Trap::OutOfMemory)?;
        for part in &self.parts {
            let v = match *part {
                Part::Scalar(value) => value,
                Part::Bytes(ty, ref range) => {
                    let data = &self.bytes[range.clone()];
                    if ty == Type::Atom {
                        heap.intern_from(AtomSource::Incoming(data))?
                    } else {
                        heap.bytes_value(ty, data)?
                    }
                }
                Part::Fields(ty, count) => {
                    let start = stack.len() - count;
                    let fields = &stack[start..];
                    let value =
                        if matches!(types.descriptor(ty).map(|d| &d.kind), Some(Kind::Array(_))) {
                            heap.array(types, ty, fields)?
                        } else {
                            heap.insert_values(ty, fields)?
                        };
                    stack.truncate(start);
                    value
                }
            };
            stack.push(v);
        }
        debug_assert_eq!(stack.len(), 1);
        Ok(stack[0])
    }
}
