//! Array cells share immutable snapshots until the first edit. Exclusive
//! buffers grow geometrically in the VM value pool. Only their owning cell
//! can edit them, and the first edit in a transaction preserves the old buffer.
use super::*;

impl Heap<'_> {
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
        cell: Value,
        value: Value,
        op: &Native,
        fuel: &mut u64,
    ) -> Result<bool, Trap> {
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
        let remove = matches!(op, Native::CellRemoveValue);
        let unique = matches!(op, Native::CellInsertUnique);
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
