//! Length-prefixed output in VM memory. The host's String views are built
//! only when the embedder requests them, never by an interpreted operation.
use super::*;
use std::sync::OnceLock;

pub(super) struct Log<'a, T> {
    pub(super) data: Pool<'a, u8>,
    count: usize,
    view: OnceLock<Vec<T>>,
}
impl<'a, T> Log<'a, T> {
    pub fn new(alloc: HostAllocator<'a>) -> Self {
        Self {
            data: Vec::new_in(alloc),
            count: 0,
            view: OnceLock::new(),
        }
    }
    fn append(&mut self, a: &str, b: &str) {
        self.view.take();
        self.data.extend_from_slice(&(a.len() as u16).to_le_bytes());
        self.data.extend_from_slice(&(b.len() as u16).to_le_bytes());
        self.data.extend_from_slice(a.as_bytes());
        self.data.extend_from_slice(b.as_bytes());
        self.count += 1;
    }
    fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        let mut bytes = self.data.as_slice();
        std::iter::from_fn(move || {
            if bytes.is_empty() {
                return None;
            }
            let a = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
            let b = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
            let (row, rest) = bytes[4..].split_at(a + b);
            bytes = rest;
            Some((
                str::from_utf8(&row[..a]).unwrap(),
                str::from_utf8(&row[a..]).unwrap(),
            ))
        })
    }
}
impl Heap<'_> {
    pub(crate) fn action(&mut self, name: Value, input: Value) -> Result<(), Trap> {
        let len = self
            .as_bytes(name)?
            .len()
            .checked_add(self.as_bytes(input)?.len())
            .ok_or(Trap::HeapLimit)?;
        if self.actions.count >= 1024 || len > 4096 {
            return Err(Trap::HeapLimit);
        }
        let room = self.limits.bytes.saturating_sub(self.reserved());
        reserve_tail(
            &mut self.actions.data,
            len + 4,
            self.limits.storage,
            room,
            &mut self.profile,
        )?;
        let text = |v| {
            let Value::Ref(h) = v else {
                return Err(Trap::InvalidHandle);
            };
            let data = self.cells[h.index() as usize]
                .data
                .as_ref()
                .ok_or(Trap::InvalidHandle)?;
            str::from_utf8(data.bytes(&self.bytes)?).map_err(|_| Trap::InvalidHandle)
        };
        self.actions.append(text(name)?, text(input)?);
        Ok(())
    }
    pub(crate) fn record(&mut self, row: &str) -> Result<(), Trap> {
        if self.records.count >= 4096
            || row.len() > 16384
            || self.records.data.len() - 4 * self.records.count + row.len() > 1 << 20
        {
            return Err(Trap::HeapLimit);
        }
        if self.ready == 0 && matches!(self.limits.storage, Storage::Fixed) {
            self.grow()?;
        }
        let room = self.limits.bytes.saturating_sub(self.reserved());
        reserve_tail(
            &mut self.records.data,
            row.len() + 4,
            self.limits.storage,
            room,
            &mut self.profile,
        )?;
        self.records.append(row, "");
        Ok(())
    }
    pub(crate) fn record_iter(&self) -> impl Iterator<Item = &str> {
        self.records.entries().map(|(s, _)| s)
    }
    pub(crate) fn action_iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.actions.entries()
    }
    pub(crate) fn records(&self) -> &[String] {
        self.records
            .view
            .get_or_init(|| self.records.entries().map(|(s, _)| s.to_owned()).collect())
    }
    pub(crate) fn actions(&self) -> &[Action] {
        self.actions.view.get_or_init(|| {
            self.actions
                .entries()
                .map(|(name, input)| Action {
                    name: name.into(),
                    input: input.into(),
                })
                .collect()
        })
    }
    pub(crate) fn checkpoint(&self) -> usize {
        self.actions.count
    }
    pub(crate) fn rollback(&mut self, n: usize) {
        if n < self.actions.count {
            let len = self
                .actions
                .entries()
                .take(n)
                .map(|(a, b)| a.len() + b.len() + 4)
                .sum();
            self.actions.data.truncate(len);
            self.actions.count = n;
            self.actions.view.take();
        }
    }
}
