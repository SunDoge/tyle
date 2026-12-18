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
        if let Stored::Buffer(r, _) = self.stored(old)?
            && self.exclusive(owner)
        {
            let r = r.clone();
            if r.len() != data.len() {
                return Err(Trap::SignatureMismatch);
            }
            self.replace_fields(r, data);
        } else {
            let r = self.copy_values(data)?;
            let buffer = self.publish(ty, Stored::Buffer(r, data.len()));
            self.write_cell(cell, buffer)?;
        }
        Ok(())
    }

    pub(crate) fn inline_fields(&self, cell: Value, ty: Type) -> Result<&[Value], Trap> {
        let v = self.cell_value(cell)?;
        if v.ty() != ty {
            return Err(Trap::SignatureMismatch);
        }
        match self.stored(v)? {
            Stored::Values(r) | Stored::Buffer(r, _) => Ok(&self.values[r.clone()]),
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
            && h.generation != 0
            && let Stored::Buffer(r, len) = self.stored(v)?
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
        let (src, private) = match self.stored(array)? {
            Stored::Values(r) => (r.clone(), None),
            Stored::Buffer(r, len) => (r.start..r.start + len, Some(r.clone())),
            _ => return Err(Trap::InvalidHandle),
        };
        let len = src.len();
        let remove = matches!(op, Native::CellRemoveValue);
        let mut index = len;
        if !matches!(op, Native::CellPush) {
            // Search and optional shift. These operations only accept i64.
            *fuel = fuel.checked_sub(len as u64).ok_or(Trap::OutOfFuel)?;
            match self.values[src.clone()].iter().position(|x| *x == value) {
                Some(i) if remove => index = i,
                None if !remove => (),
                _ => return Ok(false),
            }
        }
        let next = if remove {
            len - 1
        } else {
            len.checked_add(1).ok_or(Trap::HeapLimit)?
        };
        if let Some(r) = private
            && self.exclusive(owner)
            && next <= r.len()
        {
            if remove {
                self.values
                    .copy_within(r.start + index + 1..src.end, r.start + index);
                self.values[src.end - 1] = Value::Bool(false);
            } else {
                self.values[src.end] = value;
                if self.incremental.is_some() {
                    incremental::adjust(
                        &mut self.cells,
                        self.owner,
                        std::slice::from_ref(&value),
                        true,
                    );
                }
            }
            self.cells[handle.index as usize].data = Some(Stored::Buffer(r, next));
        } else {
            let capacity = len
                .max(next)
                .checked_next_power_of_two()
                .ok_or(Trap::HeapLimit)?;
            *fuel = fuel.checked_sub(capacity as u64).ok_or(Trap::OutOfFuel)?;
            let r = self.copy_prefix(src, capacity)?;
            if remove {
                self.values
                    .copy_within(r.start + index + 1..r.start + len, r.start + index);
                self.values[r.start + next] = Value::Bool(false);
            } else {
                self.values[r.start + len] = value;
            }
            let buffer = self.publish(array.ty(), Stored::Buffer(r, next));
            self.write_cell(cell, buffer)?;
        }
        Ok(true)
    }
}
