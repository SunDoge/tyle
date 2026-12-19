//! Ordered, bounded synchronous host command batches.
use crate::{CallPath, Trap, Value};

#[derive(Clone, Copy)]
struct Entry {
    tag: u32,
    site: u64,
    args: usize,
}

/// One deferred host command. Its arguments remain rooted until the batch is consumed.
pub struct BatchCall<'a> {
    pub tag: u32,
    pub site: u64,
    pub args: &'a [Value],
}

pub struct HostBatch {
    entries: Vec<Entry>,
    pub(crate) values: Vec<Value>,
    max_calls: usize,
    max_values: usize,
}

impl HostBatch {
    pub(crate) fn new(max_calls: usize, max_values: usize) -> Self {
        Self {
            entries: Vec::new(),
            values: Vec::new(),
            max_calls,
            max_values,
        }
    }

    pub(crate) fn push(
        &mut self,
        tag: u32,
        path: CallPath<'_>,
        args: &[Value],
    ) -> Result<(), Trap> {
        if self.entries.len() >= self.max_calls
            || args.len() > self.max_values.saturating_sub(self.values.len())
        {
            return Err(Trap::HeapLimit);
        }
        self.entries.try_reserve(1).map_err(|_| Trap::OutOfMemory)?;
        self.values
            .try_reserve(args.len())
            .map_err(|_| Trap::OutOfMemory)?;
        self.entries.push(Entry {
            tag,
            site: path.fingerprint(),
            args: args.len(),
        });
        self.values.extend_from_slice(args);
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = BatchCall<'_>> {
        let mut values = self.values.as_slice();
        self.entries.iter().map(move |entry| {
            let (args, remaining) = values.split_at(entry.args);
            values = remaining;
            BatchCall {
                tag: entry.tag,
                site: entry.site,
                args,
            }
        })
    }
}
