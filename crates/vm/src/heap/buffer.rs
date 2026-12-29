//! Array cells share immutable snapshots until the first edit. Exclusive
//! buffers grow geometrically in the VM value pool. Only their owning cell
//! can edit them, and the first edit in a transaction preserves the old buffer.
use super::*;

impl Heap<'_> {
    fn ref_element(&self, types: &Registry, reference: Value) -> Result<Type, Trap> {
        self.validate(types, reference)?;
        match types.descriptor(reference.ty()).map(|d| &d.kind) {
            Some(Kind::Ref(t) | Kind::MutRef(t)) => Ok(*t),
            _ => Err(Trap::SignatureMismatch),
        }
    }

    /// Read a Tyle Ref passed to a host callback. The caller supplies the
    /// module registry and a budget for copying mutable vector buffers.
    pub fn read_ref(
        &mut self,
        types: &Registry,
        reference: Value,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let element = self.ref_element(types, reference)?;
        let value = self.read_reference(types, reference, fuel)?;
        if value.ty() != element {
            return Err(Trap::SignatureMismatch);
        }
        self.validate(types, value)?;
        Ok(value)
    }

    /// Replace a Tyle Ref payload, preserving GC barriers and edit rollback.
    pub fn write_ref(
        &mut self,
        types: &Registry,
        reference: Value,
        value: Value,
        fuel: &mut u64,
    ) -> Result<(), Trap> {
        if !matches!(
            types.descriptor(reference.ty()).map(|d| &d.kind),
            Some(Kind::MutRef(_))
        ) || self.ref_element(types, reference)? != value.ty()
        {
            return Err(Trap::SignatureMismatch);
        }
        self.validate(types, value)?;
        self.write_reference(types, reference, value, fuel)
    }

    fn cell_value(&self, cell: Value) -> Result<Value, Trap> {
        match self.values(cell)? {
            [v] => Ok(*v),
            _ => Err(Trap::InvalidHandle),
        }
    }

    // First writes must preserve the entire old payload until commit.
    fn exclusive(&self, owner: Handle) -> bool {
        self.undo
            .as_ref()
            .is_none_or(|u| u.contains_key(&owner.bits()))
    }

    // Inline values never escape the interpreter as references to a private
    // buffer. Only the active fields decoded by Runtime::with_inline are kept.
    pub(crate) fn set_inline(&mut self, cell: Value, ty: Type, data: &[Value]) -> Result<(), Trap> {
        let Value::Ref(owner) = cell else {
            return Err(Trap::InvalidHandle);
        };
        let old = self.cell_value(cell)?;
        if old.ty() != ty {
            return Err(Trap::SignatureMismatch);
        }
        if let Stored::Buffer(r, _, _) = self.stored(old)?
            && self.exclusive(owner)
        {
            let r = r.clone();
            if r.len() != data.len() {
                return Err(Trap::SignatureMismatch);
            }
            self.replace_fields(r, data);
        } else {
            let r = self.copy_values(data)?;
            let buffer = self.publish(ty, Stored::Buffer(r, data.len(), Lookup::Linear));
            self.write_cell(cell, buffer)?;
        }
        Ok(())
    }

    // Only verified numeric, boolean and inline reads use this path. Array
    // snapshots still go through read_cell to detach private edit buffers.
    #[inline]
    pub(crate) fn plain_fields(&self, bits: u64, ty: Type) -> Result<&[Value], Trap> {
        let fields = self.frame_values(bits)?;
        let &[v] = fields else {
            return Err(Trap::InvalidHandle);
        };

        if v.ty() != ty {
            return Err(Trap::SignatureMismatch);
        }
        if !matches!(v, Value::Ref(_)) {
            return Ok(fields);
        }
        match self.stored(v)? {
            Stored::Values(r) | Stored::Buffer(r, _, _) => Ok(&self.values[r.clone()]),
            _ => Err(Trap::InvalidHandle),
        }
    }

    // Only scalar fields of verified structs enter this path. Plain cells
    // own a private buffer after the first write. Projected references must
    // still rebuild and publish through the root transaction.
    pub(crate) fn scalar_field(
        &mut self,
        types: &Registry,
        cell: Value,
        off: usize,
        write: Option<Value>,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let Value::Ref(owner) = cell else {
            return Err(Trap::InvalidHandle);
        };
        let (old, direct) = match self.values(cell)? {
            &[v] => (v, true),
            _ => (self.path_value(types, owner.bits(), None, fuel)?, false),
        };
        let (range, private) = match self.stored(old)? {
            Stored::Values(r) => (r.clone(), false),
            Stored::Buffer(r, _, _) => (r.clone(), true),
            _ => return Err(Trap::InvalidHandle),
        };
        if off >= range.len() {
            return Err(Trap::InvalidHandle);
        }
        let Some(value) = write else {
            return Ok(self.values[range.start + off]);
        };
        if direct && private && self.exclusive(owner) {
            // Neither the overwritten value nor its replacement is a GC edge.
            self.values[range.start + off] = value;
        } else {
            let len = range.len();
            debit(fuel, len)?;
            let data = self.copy_prefix(range, len)?;
            self.values[data.start + off] = value;
            let payload = if direct {
                Stored::Buffer(data, len, Lookup::Linear)
            } else {
                Stored::Values(data)
            };
            let next = self.publish(old.ty(), payload);
            self.write_reference(types, cell, next, fuel)?;
        }
        Ok(Value::Bool(true))
    }

    fn copy_prefix(&mut self, src: Range<usize>, capacity: usize) -> Result<Range<usize>, Trap> {
        self.prepare_cell()?;
        let dst = if let Some(dst) = self.reuse_values(capacity) {
            dst
        } else {
            let room = self.remaining()?;
            let dst = reserve_tail(
                &mut self.values,
                capacity,
                self.limits.storage,
                room,
                &mut self.profile,
            )?;
            self.values.resize(dst.end, Value::Bool(false));
            dst
        };
        let end = dst.start + src.len();
        self.values.copy_within(src, dst.start);
        self.values[end..dst.end].fill(Value::Bool(false));
        Ok(dst)
    }

    pub(crate) fn read_cell(&mut self, cell: Value, fuel: &mut u64) -> Result<Value, Trap> {
        let v = self.cell_value(cell)?;
        // Capture-free closures have no heap entry.
        if let Value::Ref(h) = v
            && h.generation() != 0
            && let Stored::Buffer(r, len, _) = self.stored(v)?
        {
            let len = *len;
            *fuel = fuel.checked_sub(len as u64).ok_or(Trap::OutOfFuel)?;
            if len == 0 {
                return self.empty_values(v.ty());
            }
            let dst = self.copy_prefix(r.start..r.start + len, len)?;
            return Ok(self.publish(v.ty(), Stored::Values(dst)));
        }
        Ok(v)
    }

    pub(crate) fn edit_array(
        &mut self,
        types: &Registry,
        cell: Value,
        value: Value,
        op: &Native,
        fuel: &mut u64,
    ) -> Result<bool, Trap> {
        if self.values(cell)?.len() > 1 {
            let array = self.read_reference(types, cell, fuel)?;
            let tmp = self.insert_values(cell.ty(), &[array])?;
            let changed = self.edit_array(types, tmp, value, op, fuel)?;
            if changed {
                let next = self.read_cell(tmp, fuel)?;
                self.write_reference(types, cell, next, fuel)?;
            }
            return Ok(changed);
        }
        let array = self.cell_value(cell)?;
        let Value::Ref(owner) = cell else {
            return Err(Trap::InvalidHandle);
        };
        let Value::Ref(handle) = array else {
            return Err(Trap::InvalidHandle);
        };
        let (src, private, mode) = match self.stored(array)? {
            Stored::Values(r) => (r.clone(), None, Lookup::Linear),
            Stored::Buffer(r, len, mode) => (r.start..r.start + len, Some(r.clone()), *mode),
            _ => return Err(Trap::InvalidHandle),
        };
        let len = src.len();
        let remove = matches!(op, Native::RefRemoveValue);
        let unique = matches!(op, Native::RefInsertUnique);
        let old = &self.values[src.clone()];
        let mut index = len;
        if remove {
            // Keep first-match and stable ordering even if push added duplicates.
            debit(fuel, len)?;
            let Some(i) = old.iter().position(|x| *x == value) else {
                return Ok(false);
            };
            index = i;
        } else if unique {
            let found = match mode {
                Lookup::Ordered => {
                    if integer(value) > integer(old[len - 1]) {
                        false
                    } else {
                        debit(fuel, 1 + len.ilog2() as usize)?;
                        old.binary_search_by_key(&integer(value), |x| integer(*x))
                            .is_ok()
                    }
                }
                Lookup::Hashed => {
                    let r = private.as_ref().unwrap();
                    let buckets = &self.values[r.start + r.len() / 2..r.end];
                    let mut link = bits(buckets[bucket(value, buckets.len())]) as u32;
                    while link != 0 {
                        debit(fuel, 1)?;
                        let i = link as usize - 1;
                        if old[i] == value {
                            break;
                        }
                        link = (bits(buckets[i]) >> 32) as u32;
                    }
                    link != 0
                }
                Lookup::Linear => {
                    debit(fuel, len)?;
                    old.contains(&value)
                }
            };
            if found {
                return Ok(false);
            }
        }
        let next = if remove {
            len - 1
        } else {
            len.checked_add(1).ok_or(Trap::HeapLimit)?
        };
        let ordered = matches!(value, Value::I64(_))
            && next != 0
            && (len <= 1 || mode == Lookup::Ordered)
            && (remove || len == 0 || integer(old[len - 1]) <= integer(value));
        let mut lookup = if ordered {
            Lookup::Ordered
        } else {
            Lookup::Linear
        };
        let reuse = private.filter(|r| self.exclusive(owner) && next <= mode.capacity(r.len()));
        let copied = reuse.is_none();
        let r = if let Some(r) = reuse {
            if mode == Lookup::Hashed && !ordered {
                lookup = Lookup::Hashed;
                if remove {
                    debit(fuel, r.len())?;
                }
            }
            r
        } else {
            let capacity = len
                .max(next)
                .checked_next_power_of_two()
                .ok_or(Trap::HeapLimit)?;
            debit(fuel, capacity)?;
            // Keep the index in the same accounted pool. If it cannot fit,
            // the plain buffer is still sufficient for a correct edit.
            if !ordered
                && (unique || mode == Lookup::Hashed)
                && capacity >= 64
                && u32::try_from(capacity).is_ok()
                && let Some(total) = capacity.checked_mul(2)
            {
                debit(fuel, total)?;
                match self.copy_prefix(src.clone(), total) {
                    Ok(r) => {
                        lookup = Lookup::Hashed;
                        r
                    }
                    Err(Trap::HeapLimit) => self.copy_prefix(src.clone(), capacity)?,
                    Err(e) => return Err(e),
                }
            } else {
                self.copy_prefix(src.clone(), capacity)?
            }
        };
        let data = &mut self.values[r.clone()];
        if remove {
            data.copy_within(index + 1..len, index);
            data[next] = Value::Bool(false);
        } else {
            data[len] = value;
            if !copied && self.incremental.is_some() {
                incremental::adjust(
                    &mut self.cells,
                    self.owner,
                    std::slice::from_ref(&value),
                    true,
                );
            }
        }
        if lookup == Lookup::Hashed {
            let (items, buckets) = data.split_at_mut(r.len() / 2);
            if copied || remove {
                buckets.fill(Value::I64(0));
                for (i, &item) in items[..next].iter().enumerate() {
                    link(buckets, i, item);
                }
            } else {
                link(buckets, len, value);
            }
        }
        let storage = Stored::Buffer(r, next, lookup);
        if copied {
            let buffer = self.publish(array.ty(), storage);
            self.write_cell(cell, buffer)?;
        } else {
            self.cells[handle.index() as usize].data = Some(storage);
        }
        Ok(true)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lookup {
    Linear,
    Ordered,
    Hashed,
}
impl Lookup {
    fn capacity(self, n: usize) -> usize {
        if self == Self::Hashed { n / 2 } else { n }
    }
}

fn debit(fuel: &mut u64, n: usize) -> Result<(), Trap> {
    *fuel = fuel.checked_sub(n as u64).ok_or(Trap::OutOfFuel)?;
    Ok(())
}
fn integer(v: Value) -> i64 {
    let Value::I64(n) = v else { unreachable!() };
    n
}
fn bits(v: Value) -> u64 {
    integer(v) as u64
}
fn bucket(v: Value, n: usize) -> usize {
    let x = bits(v).wrapping_mul(0x9e3779b97f4a7c15);
    (x >> (64 - n.ilog2())) as usize
}
// One slot per element of capacity. Low 32 bits hold the bucket head,
// high 32 bits hold the next link for the item at this index. One-based
// indices survive compaction and keep zero available for an empty chain.
fn link(buckets: &mut [Value], i: usize, item: Value) {
    let b = bucket(item, buckets.len());
    let head = bits(buckets[b]) as u32;
    buckets[i] = Value::I64(((u64::from(head) << 32) | u64::from(bits(buckets[i]) as u32)) as i64);
    buckets[b] = Value::I64(((bits(buckets[b]) & 0xffff_ffff_0000_0000) | (i as u64 + 1)) as i64);
}
// A projected reference traces its root and stores logical indices, never
// offsets into a movable heap. A path with no indices only drops write access.
const MAX_PATH: usize = 64;
impl Heap<'_> {
    /// Create a read-only view of the same location without copying its payload.
    pub fn readonly_ref(
        &mut self,
        types: &Registry,
        reference: Value,
        out: Type,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let element = self.ref_element(types, reference)?;
        if !matches!(types.descriptor(out).map(|d|&d.kind),Some(Kind::Ref(inner)) if *inner==element)
        {
            return Err(Trap::SignatureMismatch);
        }
        if reference.ty() == out {
            return Ok(reference);
        }
        self.project(types, out, &[reference], None, fuel)
    }

    pub(crate) fn project(
        &mut self,
        types: &Registry,
        out: Type,
        args: &[Value],
        field: Option<usize>,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let mut data = [Value::I64(-1); MAX_PATH + 2];
        let src = self.values(args[0])?;
        if src.is_empty() || src.len() > data.len() {
            return Err(Trap::InvalidHandle);
        }
        let mut len = if src.len() == 1 {
            data[0] = args[0];
            2
        } else {
            data[..src.len()].copy_from_slice(src);
            src.len()
        };
        if let Some(index) = field
            .map(|i| Value::I64(i as i64))
            .or_else(|| args.get(1).copied())
        {
            *data.get_mut(len).ok_or(Trap::StackLimit)? = index;
            len += 1;
            self.resolve_path(types, &data[..len], None, fuel)?;
        }
        self.insert_values(out, &data[..len])
    }

    // Writes rebuild immutable parents bottom up and publish once through
    // the original cell's transaction log and GC barrier.
    fn resolve_path(
        &mut self,
        types: &Registry,
        path: &[Value],
        write: Option<Value>,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let root = path[0];
        let mut value = self.read_cell(root, fuel)?;
        let mut parents = [(Value::Bool(false), 0usize, false); MAX_PATH];
        for (slot, &index) in parents.iter_mut().zip(&path[2..]) {
            debit(fuel, 1)?;
            let Value::I64(i) = index else {
                return Err(Trap::InvalidHandle);
            };
            let i = usize::try_from(i).map_err(|_| Trap::Bounds)?;
            if types.inline(value.ty()) {
                let (off, ty) = types.field(value.ty(), 0, i).ok_or(Trap::Bounds)?;
                *slot = (value, off, types.inline(ty));
                if types.inline(ty) {
                    let n = types.width(ty);
                    debit(fuel, n)?;
                    let Stored::Values(r) = self.stored(value)? else {
                        return Err(Trap::InvalidHandle);
                    };
                    if off + n > r.len() {
                        return Err(Trap::Bounds);
                    }
                    let copy = self.copy_prefix(r.start + off..r.start + off + n, n)?;
                    value = self.publish(ty, Stored::Values(copy));
                } else {
                    value = *self.values(value)?.get(off).ok_or(Trap::Bounds)?;
                }
            } else {
                *slot = (value, i, false);
                value = *self.values(value)?.get(i).ok_or(Trap::Bounds)?;
            }
        }
        if let Some(mut updated) = write {
            if updated.ty() != value.ty() {
                return Err(Trap::SignatureMismatch);
            }
            for &(parent, off, inline) in parents[..path.len() - 2].iter().rev() {
                let Stored::Values(r) = self.stored(parent)? else {
                    return Err(Trap::InvalidHandle);
                };
                debit(fuel, r.len())?;
                let copy = self.copy_prefix(r.clone(), r.len())?;
                let dest = copy.start + off;
                if inline {
                    let Stored::Values(src) = self.stored(updated)? else {
                        return Err(Trap::InvalidHandle);
                    };
                    if src.len() != types.width(updated.ty()) || dest + src.len() > copy.end {
                        return Err(Trap::InvalidHandle);
                    }
                    let range = src.clone();
                    self.values.copy_within(range, dest);
                } else {
                    self.values[dest] = updated;
                }
                updated = self.publish(parent.ty(), Stored::Values(copy));
            }
            self.write_cell(root, updated)?;
        }
        Ok(value)
    }
    pub(crate) fn path_value(
        &mut self,
        types: &Registry,
        bits: u64,
        write: Option<Value>,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let mut path = [Value::Bool(false); MAX_PATH + 2];
        let src = self.frame_values(bits)?;
        let len = src.len();
        if !(2..=path.len()).contains(&len) {
            return Err(Trap::InvalidHandle);
        }
        path[..len].copy_from_slice(src);
        self.resolve_path(types, &path[..len], write, fuel)
    }
    pub(crate) fn read_reference(
        &mut self,
        types: &Registry,
        cell: Value,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        if let Value::Ref(h) = cell
            && self.values(cell)?.len() > 1
        {
            return self.path_value(types, h.bits(), None, fuel);
        }
        self.read_cell(cell, fuel)
    }
    pub(crate) fn write_reference(
        &mut self,
        types: &Registry,
        cell: Value,
        value: Value,
        fuel: &mut u64,
    ) -> Result<(), Trap> {
        if let Value::Ref(h) = cell
            && self.values(cell)?.len() > 1
        {
            return self
                .path_value(types, h.bits(), Some(value), fuel)
                .map(|_| ());
        }
        self.write_cell(cell, value)
    }
}
