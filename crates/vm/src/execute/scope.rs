// Each lane has a bit in all its live ancestors, including ancestors whose
// immediate children already returned. Clear bits before recycling a lane.
use super::*;

pub(super) struct Scope {
    pub lane: usize,
    pub top: usize,
    pub waiting: bool,
    pub children: u32,
}

impl Group {
    pub(super) fn enter_scope(&mut self, top: usize) -> Result<(), Trap> {
        if self.scopes.len() >= MAX_TASKS * MAX_DEFERRED {
            return Err(Trap::TaskLimit);
        }
        self.scopes.try_reserve(1).map_err(|_| Trap::OutOfMemory)?;
        self.scopes.push(Scope {
            lane: self.current,
            top,
            waiting: false,
            children: 0,
        });
        Ok(())
    }
    pub(super) fn leave_scope(&mut self, top: usize) -> Result<bool, Trap> {
        let i = self
            .scopes
            .iter()
            .rposition(|s| s.lane == self.current && s.top == top)
            .ok_or(Trap::InvalidHandle)?;
        if self.scopes[i].children != 0 {
            self.scopes[i].waiting = true;
            Ok(false)
        } else {
            self.scopes.remove(i);
            Ok(true)
        }
    }
    pub(super) fn spawned(&mut self, lane: usize) {
        let parent = 1u32 << self.current;
        for s in &mut self.scopes {
            if s.lane == self.current || s.children & parent != 0 {
                s.children |= 1 << lane;
            }
        }
        for mask in &mut self.descendants {
            if *mask & parent != 0 {
                *mask |= 1 << lane;
            }
        }
        self.descendants[self.current] |= 1 << lane;
    }
    pub(super) fn finished(&mut self, lanes: u32) -> Result<(), Trap> {
        if self.count == 0 {
            return Ok(());
        }
        for (i, mask) in self.descendants.iter_mut().enumerate() {
            if lanes & (1 << i) != 0 {
                *mask = 0;
            } else {
                *mask &= !lanes;
            }
        }
        for s in &mut self.scopes {
            s.children &= !lanes;
            if s.waiting && s.children == 0 {
                s.waiting = false;
                self.ready
                    .try_push((s.lane, s.top))
                    .map_err(|_| Trap::TaskLimit)?;
            }
        }
        Ok(())
    }
}

impl Usage {
    // Called at an instruction boundary. Other lanes are already suspended,
    // so no task can run between removing its waits and draining its defers.
    pub(super) fn cancel_lane(
        &mut self,
        mut lane: usize,
        rt: &mut Runtime,
        types: &Registry,
        frames: &mut [Frame],
        slots: &mut [Slot],
        cursors: &mut std::collections::BTreeMap<(usize, usize), usize>,
    ) -> Result<(), Trap> {
        let g = &mut self.group;
        loop {
            if lane == 0 && g.result.is_none() {
                return Err(Trap::Cancelled);
            }
            let mask = g.descendants[lane] | (1 << lane);
            let keep = |i: usize| mask & (1 << i) == 0;
            g.ready.retain(|(l, _)| keep(*l));
            g.local.retain(|w| keep(w.lane));
            g.parked.retain(|p| keep(p.lane));
            g.handles.retain(|h| keep(h.lane));
            g.scopes.retain(|s| keep(s.lane));
            self.cleanups.cancel_lanes(mask, g.frames, rt, types)?;
            g.finished(mask)?;
            let Some(h) = g.handles.iter_mut().find(|h| h.child == Some(lane)) else {
                return Ok(());
            };
            h.child = None;
            h.cancelled = true;
            let Some(w) = g
                .local
                .iter()
                .find(|w| w.top == h.top && matches!(w.op,local::Operation::Join(r) if r==h.reg))
                .copied()
            else {
                return Ok(());
            };
            if let Some(out) = w.choice.wrap {
                h.cancelled = false;
                let err = select::cancelled(&mut rt.heap, types, out)?;
                return local::Scheduler {
                    group: g,
                    frames,
                    slots,
                    heap: &mut rt.heap,
                    types,
                    cursors,
                }
                .wake(w, err);
            }
            // A plain join propagates cancellation to its waiter.
            lane = w.lane;
        }
    }
}
