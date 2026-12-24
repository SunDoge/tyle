// Group-local waits share the same race and cancellation boundary as host
// requests. No VM-local operation creates an externally completable ID.
use super::*;
use select::Choice;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Join(Reg),
    Send(Value, Value),
    Receive(Value),
}
#[derive(Clone, Copy)]
pub(super) struct Wait {
    pub lane: usize,
    pub top: usize,
    pub dest: usize,
    pub ty: Type,
    pub choice: Choice,
    pub op: Operation,
}
impl Wait {
    pub fn roots(&self) -> impl Iterator<Item = Value> {
        match self.op {
            Operation::Join(_) => [None, None],
            Operation::Send(ch, v) => [Some(ch), Some(v)],
            Operation::Receive(ch) => [Some(ch), None],
        }
        .into_iter()
        .flatten()
    }
}
pub(super) struct Scheduler<'a, 'mem> {
    pub group: &'a mut Group,
    pub frames: &'a mut [Frame],
    pub slots: &'a mut [Slot],
    pub heap: &'a mut Heap<'mem>,
    pub types: &'a Registry,
    pub cursors: &'a mut std::collections::BTreeMap<(usize, usize), usize>,
}
impl Scheduler<'_, '_> {
    pub(super) fn wake(&mut self, w: Wait, value: Value) -> Result<(), Trap> {
        if value.ty() != w.ty {
            return Err(Trap::SignatureMismatch);
        }
        store_value(self.heap, self.types, self.slots, w.dest, value)?;
        self.group.cancel_race(w.lane);
        let frame = &mut self.frames[w.top];
        self.cursors
            .insert((frame.id, frame.pc), w.choice.index + 1);
        frame.pc = w.choice.target;
        self.group
            .ready
            .try_push((w.lane, w.top))
            .map_err(|_| Trap::TaskLimit)
    }

    pub fn complete_child(&mut self, index: usize, value: Value) -> Result<(), Trap> {
        let h = &mut self.group.handles[index];
        h.child = None;
        if let Some(w) = self
            .group
            .local
            .iter()
            .find(|w| w.top == h.top && matches!(w.op,Operation::Join(r) if r==h.reg))
            .copied()
        {
            let value = if let Some(out) = w.choice.wrap {
                self.heap.pack(self.types, out, 0, &[value])?
            } else {
                value
            };
            self.wake(w, value)
        } else {
            h.state = Some(Ok(value));
            Ok(())
        }
    }

    pub fn close(&mut self, ch: Value) -> Result<(), Trap> {
        self.heap.close_channel(ch)?;
        loop {
            let Some(w) = self
                .group
                .local
                .iter()
                .find(|w| matches!(w.op,Operation::Receive(c)|Operation::Send(c,_) if c==ch))
                .copied()
            else {
                return Ok(());
            };
            if matches!(w.op, Operation::Send(..)) {
                return Err(Trap::ChannelClosed);
            }
            let none = self.heap.pack(self.types, w.ty, 1, &[])?;
            self.wake(w, none)?;
        }
    }

    // A lane cannot rendezvous with another arm of its own select. Queue
    // order among other lanes is FIFO, including blocked buffered senders.
    pub fn attempt(&mut self, op: Operation, ty: Type) -> Result<Option<Value>, Trap> {
        let lane = self.group.current;
        match op {
            Operation::Join(_) => Ok(None),
            Operation::Send(ch, v) => {
                if self.heap.closed(ch)? {
                    return Err(Trap::ChannelClosed);
                }
                if let Some(w) = self
                    .group
                    .local
                    .iter()
                    .find(|w| w.lane != lane && matches!(w.op,Operation::Receive(c) if c==ch))
                    .copied()
                {
                    let some = self.heap.pack(self.types, w.ty, 0, &[v])?;
                    self.wake(w, some)?;
                } else if !self.heap.enqueue(ch, v)? {
                    return Ok(None);
                }
                self.heap.pack(self.types, ty, 0, &[]).map(Some)
            }
            Operation::Receive(ch) => {
                let mut value = self.heap.dequeue(ch)?;
                if let Some(w) = self
                    .group
                    .local
                    .iter()
                    .find(|w| w.lane != lane && matches!(w.op,Operation::Send(c,_) if c==ch))
                    .copied()
                {
                    let Operation::Send(_, v) = w.op else {
                        unreachable!()
                    };
                    if value.is_some() {
                        if !self.heap.enqueue(ch, v)? {
                            return Err(Trap::InvalidHandle);
                        }
                    } else {
                        value = Some(v)
                    }
                    let unit = self.heap.pack(self.types, w.ty, 0, &[])?;
                    self.wake(w, unit)?;
                }
                match value {
                    Some(v) => self.heap.pack(self.types, ty, 0, &[v]).map(Some),
                    None if self.heap.closed(ch)? => {
                        self.heap.pack(self.types, ty, 1, &[]).map(Some)
                    }
                    None => Ok(None),
                }
            }
        }
    }
}
