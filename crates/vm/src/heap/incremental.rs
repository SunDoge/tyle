//! Deferred reclamation for immutable object graphs. Only heap-to-heap edges
//! are counted. At a safe point we protect transient roots in the sweep window.
//! A skipped parent keeps its children alive until that parent is reclaimed.
//! Explicit full collections also reclaim cycles and coalesce all free ranges.
use super::*;

pub(super) const MAX_WINDOW: usize = 512;
const MIN_WINDOW: usize = 64;
const EDGES: usize = 1024;
const BINS: usize = 8;

// Free lists are intrusive: their next link lives inside a dead payload.
// A size collision merely leaves a hole until the next compacting collection.
#[derive(Default)]
struct Bin {
    len: usize,
    head: usize, // one-based pool index, zero is empty
}

#[derive(Default)]
pub(super) struct Incremental {
    cursor: usize,
    pressure: usize,
    pub(super) steps: usize,
    holes: usize,
    bytes: [Bin; BINS],
    values: [Bin; BINS],
    force_full: bool,
}

fn bin(bins: &mut [Bin; BINS], len: usize) -> &mut Bin {
    &mut bins[len.ilog2() as usize % BINS]
}

// Short aggregate and collector tails regularly alternate adjacent widths.
// Exact bins avoid stranding one width behind the other until a full trace.
fn value_bin(bins: &mut [Bin; BINS], len: usize) -> &mut Bin {
    if len <= BINS {
        &mut bins[len - 1]
    } else {
        bin(bins, len)
    }
}

pub(super) fn byte_width(len: usize) -> usize {
    if len <= 128 {
        len.next_multiple_of(16)
    } else {
        len
    }
}

fn byte_bin(bins: &mut [Bin; BINS], width: usize) -> &mut Bin {
    if width <= 128 {
        &mut bins[width / 16 - 1]
    } else {
        bin(bins, width)
    }
}

impl Incremental {
    // Cover new allocations plus headroom for retained cells. Poor yield
    // increases the next scan by at most one burst. A previously retained
    // graph must not force a maximal scan on every small allocation burst.
    fn window(&self, growth: usize) -> usize {
        growth
            .saturating_mul(3)
            .saturating_add(self.pressure.min(growth))
            .clamp(MIN_WINDOW, MAX_WINDOW)
    }

    fn feedback(&mut self, growth: usize, reclaimed: usize) {
        self.pressure = self
            .pressure
            .saturating_add(growth)
            .saturating_sub(reclaimed)
            .min(MAX_WINDOW);
    }

    pub(super) fn default_with_steps(steps: usize) -> Self {
        Self {
            steps,
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn take_bytes(&mut self, pool: &[u8], len: usize) -> Option<(Range<usize>, u8)> {
        if len == 0 {
            return None;
        }
        let width = byte_width(len);
        let list = byte_bin(&mut self.bytes, width);
        if list.head == 0 || list.len != width {
            return None;
        }
        let start = list.head - 1;
        list.head =
            usize::from_ne_bytes(pool[start..start + size_of::<usize>()].try_into().unwrap());
        self.holes -= width;
        Some((start..start + len, (width - len) as u8))
    }
    #[inline]
    pub(super) fn take_values(&mut self, pool: &[Value], len: usize) -> Option<Range<usize>> {
        if len == 0 {
            return None;
        }
        let list = value_bin(&mut self.values, len);
        if list.head == 0 || list.len != len {
            return None;
        }
        let start = list.head - 1;
        let Value::I64(next) = pool[start] else {
            unreachable!()
        };
        list.head = next as usize;
        self.holes -= len * size_of::<Value>();
        Some(start..start + len)
    }

    fn release_bytes(&mut self, pool: &mut [u8], r: Range<usize>) {
        self.holes += r.len();
        if r.is_empty() || byte_width(r.len()) != r.len() {
            return;
        }
        let list = byte_bin(&mut self.bytes, r.len());
        if list.head == 0 || list.len == r.len() {
            pool[r.start..r.start + size_of::<usize>()].copy_from_slice(&list.head.to_ne_bytes());
            list.len = r.len();
            list.head = r.start + 1;
        }
    }
    fn release_values(&mut self, pool: &mut [Value], r: Range<usize>) {
        if r.is_empty() {
            return;
        }
        self.holes += r.len() * size_of::<Value>();
        let list = value_bin(&mut self.values, r.len());
        if list.head == 0 || list.len == r.len() {
            pool[r.start] = Value::I64(list.head as i64);
            list.len = r.len();
            list.head = r.start + 1;
        }
    }
}

fn edges(data: &Stored<'_>) -> Range<usize> {
    match data {
        // Only homogeneous i64 arrays can acquire these lookup modes. Their
        // items and the optional bucket table contain no heap references.
        Stored::Buffer(_, _, buffer::Lookup::Ordered | buffer::Lookup::Hashed) => 0..0,
        Stored::Values(r) | Stored::Collect(r, _) | Stored::Buffer(r, _, _) => r.clone(),
        _ => 0..0,
    }
}

// Saturation pins a cell until the next full collection. Never wrap an edge count.
#[inline]
pub(super) fn adjust(
    cells: &mut [Cell<'_>],
    owner: HandleOwner,
    fields: &[Value],
    add: bool,
) -> bool {
    let mut saturated = false;
    for &field in fields {
        if let Value::Ref(h) = field
            && h.owner() == owner.id()
            && h.generation() != 0
            && let Some(c) = cells.get_mut(h.index() as usize)
            && c.generation == h.generation()
            && c.data.is_some()
        {
            if add {
                c.incoming = c.incoming.saturating_add(1);
            } else if c.incoming != u16::MAX {
                c.incoming -= 1;
            } else {
                saturated = true;
            }
        }
    }
    saturated
}

impl<'a> Heap<'a> {
    /// Restore the default incremental policy, scanning existing edges once.
    /// Explicit Runtime::collect always performs a full collection.
    pub fn enable_incremental_gc(&mut self) {
        if self.incremental.is_none() {
            self.incremental = Some(Incremental::default());
            self.rebuild_edges();
        }
    }

    /// Use full traces at scheduled safe points. This does not collect or
    /// invalidate handles. Existing holes are reclaimed by the next full trace.
    pub fn disable_incremental_gc(&mut self) {
        self.incremental = None;
    }

    /// Number of incremental passes since incremental mode was last enabled.
    pub fn incremental_steps(&self) -> usize {
        self.incremental.as_ref().map_or(0, |gc| gc.steps)
    }

    pub(super) fn rebuild_edges(&mut self) {
        for c in &mut self.cells {
            c.incoming = 0;
            // A compacting trace copies only the logical bytes.
            c.padding = 0;
        }
        for i in 0..self.cells.len() {
            if !self.cells[i].scalar_array
                && let Some(r) = self.cells[i].data.as_ref().map(edges)
            {
                adjust(&mut self.cells, self.owner, &self.values[r], true);
            }
        }
    }

    // Builders need a contiguous scratch tail while constructing an object.
    // Move only a finished, newly appended tail. Nested JSON decoding reserves
    // parent ranges before children and therefore uses publish() directly.
    pub(super) fn publish_tail(&mut self, ty: Type, mut data: Stored<'a>) -> Value {
        if let Some(gc) = &mut self.incremental {
            match &mut data {
                Stored::Bytes(r) => {
                    debug_assert_eq!(r.end, self.bytes.len());
                    if let Some((hole, padding)) = gc.take_bytes(&self.bytes, r.len()) {
                        self.bytes.copy_within(r.clone(), hole.start);
                        self.bytes.truncate(r.start);
                        return self.publish_cell(ty, Stored::Bytes(hole), padding);
                    }
                }
                Stored::Values(r) | Stored::Collect(r, _) | Stored::Buffer(r, _, _) => {
                    debug_assert_eq!(r.end, self.values.len());
                    if let Some(hole) = gc.take_values(&self.values, r.len()) {
                        self.values.copy_within(r.clone(), hole.start);
                        self.values.truncate(r.start);
                        *r = hole;
                    }
                }
                _ => unreachable!(),
            }
        }
        self.publish(ty, data)
    }

    #[inline]
    pub(super) fn retain_edges(&mut self, data: &Stored<'_>) {
        adjust(&mut self.cells, self.owner, &self.values[edges(data)], true);
    }

    pub(super) fn has_headroom(&self) -> bool {
        let below_pressure = |used: usize, limit: usize| used < limit - limit / 4;
        match self.limits.storage {
            Storage::Pages(_) => below_pressure(self.reserved(), self.limits.bytes),
            // Fixed heaps reserve both partitions at creation. Check each
            // high-water mark including holes that compaction can reclaim.
            Storage::Fixed => {
                below_pressure(self.bytes.len(), self.bytes.capacity())
                    && below_pressure(self.values.len(), self.values.capacity())
            }
        }
    }

    /// A sweep requested a full trace or left enough holes to require compaction.
    /// A host with a separate maintenance budget can call Runtime::collect with
    /// all live roots between invocations. Allocation pressure can still force
    /// a full collection inside a call even if this currently returns false.
    pub fn compaction_pending(&self) -> bool {
        self.incremental.as_ref().is_some_and(|gc| {
            gc.force_full
                || gc.holes
                    >= (self.limits.bytes / 4).min((self.active_payload() / 2).max(256 << 10))
        })
    }

    /// Cap the incremental sweep in cells, clamped to 64..=512.
    /// Does not bound root tracing, full collections or wall time.
    pub fn set_gc_step_limit(&mut self, cells: usize) {
        self.step_limit = cells.clamp(MIN_WINDOW, MAX_WINDOW);
    }

    /// Optional soft time budget on native targets. Checked every 32 cells.
    /// This makes collection scheduling nondeterministic. Full traces and root
    /// enumeration are indivisible. None (the default) never reads a clock.
    #[cfg(not(target_family = "wasm"))]
    pub fn set_gc_step_time(&mut self, limit: Option<std::time::Duration>) {
        self.step_time = limit;
    }

    pub(crate) fn incremental_enabled(&self) -> bool {
        self.incremental.is_some()
    }

    pub(crate) fn can_step(&self) -> bool {
        self.incremental.as_ref().is_some_and(|gc| {
            !self.compaction_pending()
                && self
                    .live()
                    .saturating_add(gc.window(self.live() - self.last_live).min(self.step_limit))
                    < self.limits.objects
                && self.has_headroom()
        })
    }

    pub(super) fn step_cost(&self) -> usize {
        let gc = self.incremental.as_ref().unwrap();
        let budget = gc.window(self.live() - self.last_live).min(self.step_limit);
        let end = (gc.cursor + budget).min(self.cells.len());
        let lo = self
            .roots
            .partition_point(|&(i, _)| (i as usize) < gc.cursor);
        let hi = self.roots.partition_point(|&(i, _)| (i as usize) < end);
        (end - gc.cursor) * 2
            + self.values.len().min(EDGES)
            + (hi - lo)
            + self.roots.len().max(1).ilog2() as usize
    }

    pub(super) fn step(&mut self, roots: impl Iterator<Item = Value>, cap: usize) {
        let growth = self.live() - self.last_live;
        let timer = self.step_time.map(|limit| (Instant::now(), limit));
        let before = self.free.len();
        let gc = self.incremental.as_mut().unwrap();
        gc.steps = gc.steps.saturating_add(1);
        let start = gc.cursor;
        let end = start
            .saturating_add(gc.window(growth).min(self.step_limit).min(cap))
            .min(self.cells.len());
        gc.cursor = if end == self.cells.len() { 0 } else { end };
        let window = &mut self.cells[start..end];
        let mut protect = |v: Value| {
            if let Value::Ref(h) = v
                && h.owner() == self.owner.id()
                && let Some(c) = window.get_mut((h.index() as usize).wrapping_sub(start))
                && c.generation == h.generation()
            {
                c.marked = true;
            }
        };
        if let Some(undo) = &self.undo {
            for &(cell, v) in undo.values() {
                protect(cell);
                protect(v);
            }
        }
        // A strong guard outside this window cannot be swept. Still check
        // generations in protect() because dead registrations can linger.
        let lo = self.roots.partition_point(|&(i, _)| (i as usize) < start);
        for (index, w) in &self.roots[lo..] {
            if *index as usize >= end {
                break;
            }
            if let Some(v) = w.upgrade() {
                protect(*v);
            }
        }
        for v in roots.chain(self.atoms.iter().copied()) {
            protect(v);
        }
        let mut remaining = EDGES;
        // New parents often follow their children. Walk backwards to free both.
        // Timed sweeps advance in ascending order so an early stop can
        // resume at the next unvisited cell. Clear temporary protection
        // before returning so a later full trace will revisit these roots.
        let mut scanned = end - start;
        for offset in 0..end - start {
            let i = if let Some((clock, limit)) = timer {
                if offset != 0 && offset % 32 == 0 && clock.elapsed() >= limit {
                    scanned = offset;
                    gc.cursor = start + offset;
                    for cell in &mut self.cells[gc.cursor..end] {
                        cell.marked = false;
                    }
                    break;
                }
                start + offset
            } else {
                end - 1 - offset
            };
            let c = &mut self.cells[i];
            if std::mem::take(&mut c.marked) || c.incoming != 0 {
                continue;
            }
            let Some(data) = c.data.as_ref() else {
                continue;
            };
            let fields = if c.scalar_array { 0..0 } else { edges(data) };
            if fields.len() > remaining {
                gc.force_full |= fields.len() > EDGES;
                continue;
            }
            remaining -= fields.len();
            let data = c.data.take().unwrap();
            pointer::forget(&mut self.host_index, &data, i as u32);
            match data {
                Stored::Values(r) | Stored::Collect(r, _) | Stored::Buffer(r, _, _) => {
                    gc.force_full |=
                        adjust(&mut self.cells, self.owner, &self.values[fields], false);
                    gc.release_values(&mut self.values, r);
                }
                Stored::Bytes(r) => {
                    gc.release_bytes(&mut self.bytes, r.start..r.end + usize::from(c.padding))
                }
                Stored::Owned(text) => self.owned_capacity -= text.capacity(),
                _ => {}
            }
            self.free.push(i as u32);
        }
        if let Some(p) = &mut self.profile {
            p.incremental_cells += scanned as u64;
            p.interrupted_steps += u64::from(scanned < end - start);
            p.max_incremental_cells = p.max_incremental_cells.max(scanned);
            p.incremental_edges += (EDGES - remaining) as u64;
        }
        gc.feedback(growth, self.free.len() - before);
        self.last_live = self.live();
        self.last_payload = self.active_payload();
    }

    pub(super) fn active_payload(&self) -> usize {
        self.payload() - self.incremental.as_ref().map_or(0, |gc| gc.holes)
    }
}

impl Heap<'_> {
    // Cell<T> uses one traced value. Update both incoming edge counts even
    // when the new referent is older than its owner.
    pub(crate) fn write_cell(&mut self, cell: Value, value: Value) -> Result<(), Trap> {
        let Stored::Values(range) = self.stored(cell)? else {
            return Err(Trap::InvalidHandle);
        };
        if range.len() != 1 {
            return Err(Trap::InvalidHandle);
        }
        let i = range.start;
        if let (Some(undo), Value::Ref(h)) = (&mut self.undo, cell) {
            undo.entry(h.bits()).or_insert((cell, self.values[i]));
        }
        self.replace_fields(i..i + 1, std::slice::from_ref(&value));
        Ok(())
    }

    pub(super) fn replace_fields(&mut self, range: Range<usize>, data: &[Value]) {
        if let Some(gc) = &mut self.incremental {
            gc.force_full |= adjust(
                &mut self.cells,
                self.owner,
                &self.values[range.clone()],
                false,
            );
            adjust(&mut self.cells, self.owner, data, true);
        }
        self.values[range].copy_from_slice(data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_identity_index_does_not_root_or_revive_swept_objects() {
        use std::sync::Arc;
        let mut registry = Registry::new("host", 1);
        let ty = registry.declare("Window").unwrap();
        registry.define(ty, Kind::Opaque).unwrap();
        let ptr = HostPtr::<i64>::bind(&registry, "Window").unwrap();
        let mut heap = Heap::default();
        let objects = [Arc::new(1), Arc::new(2), Arc::new(3)];
        let [a, b, c] = objects
            .each_ref()
            .map(|o| ptr.share(&mut heap, o.clone()).unwrap());
        heap.step([b].into_iter(), MAX_WINDOW);
        assert_eq!(heap.live(), 1);
        assert_eq!(ptr.share(&mut heap, objects[1].clone()), Ok(b));
        for (old, object) in [(a, &objects[0]), (c, &objects[2])] {
            assert_eq!(Arc::strong_count(object), 1);
            let fresh = ptr.share(&mut heap, object.clone()).unwrap();
            assert_ne!(old, fresh);
            assert_eq!(ptr.get(&heap, old), Err(Trap::InvalidHandle));
            assert_eq!(ptr.share(&mut heap, object.clone()), Ok(fresh));
        }
    }

    #[test]
    fn bounded_window_tracks_allocation_rate_and_reclamation() {
        let mut gc = Incremental::default();
        assert_eq!(gc.window(1), MIN_WINDOW);
        let initial = gc.window(96);
        assert!(initial > gc.window(40));
        gc.feedback(96, 16);
        assert!(gc.window(96) > initial);
        gc.feedback(96, 240);
        assert_eq!(gc.window(96), initial);
        gc.feedback(usize::MAX, 0);
        assert_eq!(gc.window(usize::MAX), MAX_WINDOW);
    }
}
