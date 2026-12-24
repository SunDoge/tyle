// A fixed ring in the GC value pool. Occupied slots hold boxed Values, so
// tracing and the incremental write barrier also cover nested payloads.
use super::*;

const HEADER: usize = 3;
impl Heap<'_> {
    pub(crate) fn channel(&mut self, ty: Type, capacity: usize) -> Result<Value, Trap> {
        let n = capacity.checked_add(HEADER).ok_or(Trap::HeapLimit)?;
        let remaining = self.prepare()?;
        let range = if let Some(r) = self.reuse_values(n) {
            self.values[r.clone()].fill(Value::Bool(false));
            r
        } else {
            let r = reserve_tail(
                &mut self.values,
                n,
                self.limits.storage,
                remaining,
                &mut self.profile,
            )?;
            self.values.resize(r.end, Value::Bool(false));
            r
        };
        self.values[range.start..range.start + 2].fill(Value::I64(0));
        Ok(self.publish(ty, Stored::Values(range)))
    }
    fn ring(&self, ch: Value) -> Result<(usize, usize, usize, usize, bool), Trap> {
        let Stored::Values(range) = self.stored(ch)? else {
            return Err(Trap::InvalidHandle);
        };
        let [
            Value::I64(head),
            Value::I64(len),
            Value::Bool(closed),
            buf @ ..,
        ] = &self.values[range.clone()]
        else {
            return Err(Trap::InvalidHandle);
        };
        Ok((
            range.start,
            *head as usize,
            *len as usize,
            buf.len(),
            *closed,
        ))
    }
    pub(crate) fn closed(&self, ch: Value) -> Result<bool, Trap> {
        Ok(self.ring(ch)?.4)
    }
    pub(crate) fn close_channel(&mut self, ch: Value) -> Result<(), Trap> {
        let (i, _, _, _, closed) = self.ring(ch)?;
        if closed {
            return Err(Trap::ChannelClosed);
        }
        self.values[i + 2] = Value::Bool(true);
        Ok(())
    }
    pub(crate) fn enqueue(&mut self, ch: Value, value: Value) -> Result<bool, Trap> {
        let (i, head, len, cap, closed) = self.ring(ch)?;
        if closed {
            return Err(Trap::ChannelClosed);
        }
        if len == cap {
            return Ok(false);
        }
        let slot = i + HEADER + (head + len) % cap;
        self.replace_fields(slot..slot + 1, &[value]);
        self.values[i + 1] = Value::I64((len + 1) as i64);
        Ok(true)
    }
    pub(crate) fn dequeue(&mut self, ch: Value) -> Result<Option<Value>, Trap> {
        let (i, head, len, cap, _) = self.ring(ch)?;
        if len == 0 {
            return Ok(None);
        }
        let slot = i + HEADER + head;
        let v = self.values[slot];
        self.replace_fields(slot..slot + 1, &[Value::Bool(false)]);
        self.values[i] = Value::I64(((head + 1) % cap) as i64);
        self.values[i + 1] = Value::I64((len - 1) as i64);
        Ok(Some(v))
    }
}
