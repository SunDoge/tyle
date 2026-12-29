//! Stable handles and compacting payload storage. Collection runs at safe points where no
//! interpreter borrows survive. Host values must be rooted across collections.
use super::*;
mod buffer;
mod channel;
mod debug;
mod incremental;
use incremental::Incremental;
mod json;
mod library;

mod log;
mod map;
mod message;
pub use message::{MessageLimits, MessagePayload};

enum AtomSource<'a> {
    Local(Value),
    Incoming(&'a [u8]),
}
mod pointer;
mod roots;
use log::Log;
pub use pointer::HostPtr;
pub use roots::*;
/// Host-owned, inline storage. No fallback to the global allocator.
pub use stack_allocator::StackAllocator as FixedBuffer;
use std::alloc::{Allocator, Global};
pub type HostAllocator<'a> = &'a (dyn Allocator + Sync);
type Pool<'a, T> = Vec<T, HostAllocator<'a>>;
#[derive(Debug, Clone, Copy)]
pub enum Storage {
    Fixed,
    /// Grow from this page quantum, subject to the heap limits.
    Pages(usize),
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub bytes: usize,
    pub objects: usize,
    pub atoms: usize,
    pub atom_bytes: usize,
    pub storage: Storage,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 4 << 20,
            objects: 16384,
            atoms: 1024,
            atom_bytes: 65536,
            storage: Storage::Pages(64),
        }
    }
}

use std::{ops::Range, time::Instant};
#[derive(Debug)]
pub(crate) enum Payload<B, V> {
    Bytes(B),
    Values(V),
    External(u64),
    Pointer,
    EmptyClosure(usize),
}

pub(crate) type View<'a> = Payload<&'a [u8], &'a [Value]>;
enum Stored<'a> {
    Bytes(Range<usize>),
    Values(Range<usize>),
    Collect(Range<usize>, usize),
    // Private array or aggregate storage. Never a script value.
    Buffer(Range<usize>, usize, buffer::Lookup),
    External(Type, u64),
    Shared(Type, std::sync::Arc<dyn std::any::Any + Send + Sync>),
    Pointer(Type, Option<&'a (dyn std::any::Any + Send + Sync)>),
    Borrowed(&'a str),
    Owned(String),
}
impl Stored<'_> {
    fn bytes<'b>(&'b self, pool: &'b [u8]) -> Result<&'b [u8], Trap> {
        match self {
            Self::Bytes(r) => Ok(&pool[r.clone()]),
            Self::Owned(s) => Ok(s.as_bytes()),
            Self::Borrowed(s) => Ok(s.as_bytes()),
            _ => Err(Trap::InvalidHandle),
        }
    }
}

// Amortize reallocation without letting one arena monopolize the shared budget.
// Large required allocations and explicitly configured page quanta can exceed
// this cap. It only limits speculative growth.
const MAX_GROWTH_SLACK_BYTES: usize = 256 << 10;

fn geometric_step(capacity: usize, baseline: usize, element_bytes: usize, divisor: usize) -> usize {
    baseline.max((capacity / divisor).min(MAX_GROWTH_SLACK_BYTES / element_bytes))
}

// Fixed pools still reserve their full partitions up front.
fn reserve<T>(
    pool: &mut Pool<'_, T>,
    target: usize,
    profile: &mut Option<Profile>,
) -> Result<(), Trap> {
    let additional = target.saturating_sub(pool.len());
    match profile {
        Some(profile) if target > pool.capacity() => {
            let before = pool.capacity();
            let start = Instant::now();
            pool.try_reserve_exact(additional)
                .map_err(|_| Trap::OutOfMemory)?;
            profile.heap_growth_time += start.elapsed();
            profile.heap_growths += 1;
            profile.heap_growth_bytes += ((pool.capacity() - before) * size_of::<T>()) as u64;
            Ok(())
        }
        _ => pool
            .try_reserve_exact(additional)
            .map_err(|_| Trap::OutOfMemory),
    }
}
fn reserve_tail<T>(
    pool: &mut Pool<'_, T>,
    len: usize,
    storage: Storage,
    available: usize,
    profile: &mut Option<Profile>,
) -> Result<Range<usize>, Trap> {
    let start = pool.len();
    let end = start.checked_add(len).ok_or(Trap::HeapLimit)?;
    if end > pool.capacity() {
        let Storage::Pages(page) = storage else {
            return Err(Trap::HeapLimit);
        };
        let chunk = page.checked_mul(64).ok_or(Trap::HeapLimit)? / size_of::<T>();
        let missing = end - pool.capacity();
        let room = (available / size_of::<T>()).min(usize::MAX - pool.capacity());
        let linear = missing
            .checked_next_multiple_of(chunk)
            .ok_or(Trap::HeapLimit)?
            .min(room);
        if linear < missing {
            return Err(Trap::HeapLimit);
        }
        // Payload pools grow independently. Reserve a third of their size
        // as slack, keeping the larger half-step for paired cell metadata.
        let extra = geometric_step(pool.capacity(), linear, size_of::<T>(), 3).min(room);
        let capacity = pool.capacity();
        match reserve(pool, capacity + extra, profile) {
            Err(Trap::OutOfMemory) if extra > linear => reserve(pool, capacity + linear, profile)?,
            result => result?,
        }
    }

    Ok(start..end)
}
fn compact<'a, T: Copy>(
    pool: &mut Pool<'_, T>,
    cells: &mut [Cell<'a>],
    work: &mut Pool<'_, u32>,
    range: for<'b> fn(&'b mut Stored<'a>) -> Option<&'b mut Range<usize>>,
) {
    let start = work.len();
    for (i, c) in cells.iter_mut().enumerate() {
        if c.data.as_mut().and_then(range).is_some() {
            work.push(i as u32)
        }
    }
    work[start..].sort_unstable_by_key(|&i| {
        range(cells[i as usize].data.as_mut().unwrap())
            .unwrap()
            .start
    });
    let mut next = 0;
    for &i in &work[start..] {
        let block = range(cells[i as usize].data.as_mut().unwrap()).unwrap();
        let len = block.len();
        pool.copy_within(block.clone(), next);
        *block = next..next + len;
        next += len;
    }
    work.truncate(start);
    pool.truncate(next);
}
#[derive(Default)]
struct Cell<'a> {
    generation: u32,
    marked: bool,
    scalar_array: bool,
    incoming: u16,
    padding: u8,
    data: Option<Stored<'a>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiteralSite {
    pub(crate) module: u32,
    pub(crate) function: usize,
    pub(crate) instruction: usize,
}

const LITERAL_CACHE_SIZE: usize = 64;

type Undo = std::collections::BTreeMap<u64, (Value, Value)>;
pub struct Heap<'a> {
    undo: Option<Box<Undo>>,
    roots: Vec<(u32, std::sync::Weak<Value>)>,
    collections: usize,
    pub(crate) profile: Option<Profile>,
    host_index: Pool<'a, pointer::Entry>,
    owner: HandleOwner,
    limits: Limits,
    actions: Log<'a, Action>,
    records: Log<'a, String>,
    ready: usize,
    cells: Pool<'a, Cell<'a>>,
    // Free indices form the prefix. Marking, compaction and JSON key
    // sorting borrow the remaining capacity, at most one entry per live
    // cell. Cell count is bounded by u32::MAX in both growth paths.
    free: Pool<'a, u32>,
    bytes: Pool<'a, u8>,
    values: Pool<'a, Value>,
    empty_values: [Option<Value>; 8],
    literals: [Option<(LiteralSite, Value)>; LITERAL_CACHE_SIZE],
    atoms: Pool<'a, Value>,
    atom_bytes: usize,
    owned_capacity: usize,
    incremental: Option<Incremental>,
    step_limit: usize,
    step_time: Option<std::time::Duration>,
    map_index: map::Index<'a>,
    last_live: usize,
    last_payload: usize,
}
impl Default for Heap<'_> {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}
impl<'a> Heap<'a> {
    pub fn new(limits: Limits) -> Self {
        Self::new_in(limits, &Global)
    }
    /// The allocator is borrowed until all six arenas have been dropped.
    pub fn new_in(limits: Limits, alloc: HostAllocator<'a>) -> Self {
        let owner = HandleOwner::fresh();
        Self {
            owner,
            host_index: Vec::new_in(alloc),
            undo: None,
            roots: vec![],
            collections: 0,
            profile: None,
            limits,
            actions: Log::new(alloc),
            records: Log::new(alloc),
            ready: 0,
            cells: Vec::new_in(alloc),
            free: Vec::new_in(alloc),
            bytes: Vec::new_in(alloc),
            values: Vec::new_in(alloc),
            empty_values: [None; 8],
            literals: [None; LITERAL_CACHE_SIZE],
            atoms: Vec::new_in(alloc),
            atom_bytes: 0,
            owned_capacity: 0,
            incremental: Some(Incremental::default()),
            step_limit: incremental::MAX_WINDOW,
            step_time: None,
            map_index: map::Index::new(alloc),
            last_live: 0,
            last_payload: 0,
        }
    }
    /// Opt in to a host-side first-write log for a synchronous call.
    /// The log owns GC roots until commit or rollback. Host callbacks and
    /// allocations are outside the transaction.
    pub fn begin_cell_edits(&mut self) -> Result<(), Trap> {
        if self.undo.is_some() {
            return Err(Trap::HostError);
        }
        self.undo = Some(Box::default());
        Ok(())
    }
    pub fn finish_cell_edits(&mut self, commit: bool) -> Result<(), Trap> {
        let undo = self.undo.take().ok_or(Trap::HostError)?;
        if !commit {
            for &(cell, value) in undo.values() {
                self.write_cell(cell, value)?;
            }
        }
        Ok(())
    }
    pub fn allocator(&self) -> HostAllocator<'a> {
        *self.cells.allocator()
    }
    /// Preflight all fixed partitions before exposing the runtime.
    pub fn from_buffer<const N: usize>(
        mut limits: Limits,
        buffer: &'a &'a FixedBuffer<N>,
    ) -> Result<Self, Trap> {
        limits.storage = Storage::Fixed;
        // All typed partitions have pointer alignment or less on supported
        // targets. Leave room for padding at the final byte partition.
        limits.bytes = limits.bytes.min(
            N.saturating_sub(buffer.current_offset())
                .saturating_sub(align_of::<Value>() - 1),
        );
        let mut heap = Self::new_in(limits, buffer);
        heap.grow()?;
        Ok(heap)
    }
    pub fn reserved(&self) -> usize {
        self.owned_capacity
            + self.map_index.reserved()
            + self.host_index.capacity() * size_of::<pointer::Entry>()
            + self.actions.data.capacity()
            + self.records.data.capacity()
            + self.bytes.capacity()
            + self.values.capacity() * size_of::<Value>()
            + self.cells.capacity() * size_of::<Cell>()
            + self.free.capacity() * size_of::<u32>()
            + self.atoms.capacity() * size_of::<Value>()
    }
    pub(crate) fn intern_cost(&self) -> u64 {
        self.atom_bytes as u64 + self.atoms.len() as u64
    }
    pub fn live(&self) -> usize {
        self.cells.len() - self.free.len()
    }
    fn room(&self, n: usize) -> Result<(), Trap> {
        if self
            .reserved()
            .checked_add(n)
            .is_none_or(|n| n > self.limits.bytes)
        {
            Err(Trap::HeapLimit)
        } else {
            Ok(())
        }
    }
    fn reserve_cells(&mut self, total: usize) -> Result<(), Trap> {
        reserve(&mut self.cells, total, &mut self.profile)?;
        reserve(&mut self.free, total, &mut self.profile)
    }

    fn paged_cell_targets(&self, page: usize) -> Result<(usize, usize), Trap> {
        const CELL_BYTES: usize = size_of::<Cell<'static>>();
        const INDEX_BYTES: usize = size_of::<u32>();
        const BYTES_PER_CELL: usize = CELL_BYTES + INDEX_BYTES;
        let current = self.cells.len();
        if page == 0 || page.checked_mul(64).is_none() {
            return Err(Trap::HeapLimit);
        }
        let object_limit = self.limits.objects.min(u32::MAX as usize);
        let capacities = [self.cells.capacity(), self.free.capacity()];
        let widths = [CELL_BYTES, INDEX_BYTES];
        let used: usize = capacities.into_iter().zip(widths).map(|(n, w)| n * w).sum();
        let budget = self
            .limits
            .bytes
            .checked_sub(self.reserved() - used)
            .ok_or(Trap::HeapLimit)?;
        let uniform_limit = object_limit.min(budget / BYTES_PER_CELL);
        let mut linear = current.saturating_add(page).min(uniform_limit);
        let mut target = current
            .saturating_add(geometric_step(current, page, BYTES_PER_CELL, 2))
            .min(uniform_limit);

        // A denied reservation may have grown some pools. Before trying again,
        // account for those capacities. Fall back to just the required slot
        // if the conservative uniform target no longer fits.
        let fits = |target: usize| {
            capacities
                .into_iter()
                .zip(widths)
                .map(|(n, w)| n.max(target).saturating_mul(w))
                .fold(0usize, usize::saturating_add)
                <= budget
        };
        if target <= current || !fits(target) {
            let required = current.checked_add(1).ok_or(Trap::HeapLimit)?;
            if required > object_limit || !fits(required) {
                return Err(Trap::HeapLimit);
            }
            target = required;
            linear = required;
        }
        Ok((target, linear))
    }

    #[cold]
    fn grow(&mut self) -> Result<(), Trap> {
        if let Storage::Pages(page) = self.limits.storage {
            let (target, linear) = self.paged_cell_targets(page)?;
            let total = match self.reserve_cells(target) {
                Err(Trap::OutOfMemory) if target > linear => {
                    self.reserve_cells(linear)?;
                    linear
                }
                result => {
                    result?;
                    target
                }
            };
            self.room(0)?;
            self.ready = total;
            return Ok(());
        }
        let total = self.limits.objects.min(u32::MAX as usize);
        if total <= self.cells.len() {
            return Err(Trap::HeapLimit);
        }
        let atoms = total.min(self.limits.atoms);
        let metadata = total
            .checked_mul(size_of::<Cell>() + size_of::<u32>())
            .and_then(|b| b.checked_add(atoms.checked_mul(size_of::<Value>())?))
            .ok_or(Trap::HeapLimit)?;
        self.limits
            .bytes
            .checked_sub(metadata)
            .and_then(|b| b.checked_sub(self.owned_capacity))
            .and_then(|b| b.checked_sub(self.actions.data.capacity()))
            .and_then(|b| b.checked_sub(self.records.data.capacity()))
            .and_then(|b| b.checked_sub(self.bytes.capacity()))
            .and_then(|b| b.checked_sub(self.values.capacity() * size_of::<Value>()))
            .ok_or(Trap::HeapLimit)?;
        self.reserve_cells(total)?;
        reserve(&mut self.atoms, atoms, &mut self.profile)?;
        let log = (self.limits.bytes - metadata) / 16;
        let payload = self.limits.bytes - metadata - 2 * log;
        let values = payload / 2 / size_of::<Value>();
        reserve(&mut self.values, values, &mut self.profile)?;
        reserve(
            &mut self.bytes,
            payload - values * size_of::<Value>(),
            &mut self.profile,
        )?;
        reserve(&mut self.actions.data, log, &mut self.profile)?;
        reserve(&mut self.records.data, log, &mut self.profile)?;
        self.room(0)?;
        // Do not touch unused pages or scan never-used cells during GC.
        // Both metadata pools have room for this many descriptors.
        self.ready = total;
        Ok(())
    }
    // Share the growth and generation checks across all builders.
    #[inline(never)]
    fn prepare_cell(&mut self) -> Result<(), Trap> {
        if self.owner.id() == 0 {
            return Err(Trap::HeapLimit);
        }
        if self.free.is_empty() {
            if self.cells.len() == self.ready {
                self.grow()?;
            }
            self.free.push(self.cells.len() as u32);
            self.cells.push(Cell::default());
        }
        self.cells[*self.free.last().unwrap() as usize]
            .generation
            .checked_add(1)
            .ok_or(Trap::HeapLimit)?;
        Ok(())
    }
    fn prepare(&mut self) -> Result<usize, Trap> {
        self.prepare_cell()?;
        self.remaining()
    }

    fn remaining(&self) -> Result<usize, Trap> {
        self.limits
            .bytes
            .checked_sub(self.reserved())
            .ok_or(Trap::HeapLimit)
    }
    pub(crate) fn insert_values(&mut self, ty: Type, values: &[Value]) -> Result<Value, Trap> {
        if values.is_empty() {
            return self.empty_values(ty);
        }
        let range = self.copy_values(values)?;
        Ok(self.publish(ty, Stored::Values(range)))
    }

    #[inline]
    fn reuse_values(&mut self, n: usize) -> Option<Range<usize>> {
        self.incremental.as_mut()?.take_values(&self.values, n)
    }

    #[inline]
    fn reuse_bytes(&mut self, n: usize) -> Option<(Range<usize>, u8)> {
        self.incremental.as_mut()?.take_bytes(&self.bytes, n)
    }

    #[inline]
    fn copy_values(&mut self, values: &[Value]) -> Result<Range<usize>, Trap> {
        self.prepare_cell()?;
        let range = if let Some(r) = self.reuse_values(values.len()) {
            self.values[r.clone()].copy_from_slice(values);
            r
        } else {
            let remaining = self.remaining()?;
            let r = reserve_tail(
                &mut self.values,
                values.len(),
                self.limits.storage,
                remaining,
                &mut self.profile,
            )?;
            self.values.extend_from_slice(values);
            r
        };
        Ok(range)
    }

    fn empty_values(&mut self, ty: Type) -> Result<Value, Trap> {
        if let Some(value) = self
            .empty_values
            .iter()
            .flatten()
            .find(|value| value.ty() == ty)
        {
            return Ok(*value);
        }
        self.prepare_cell()?;
        let value = self.publish(ty, Stored::Values(0..0));
        if let Some(slot) = self.empty_values.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(value);
        }
        Ok(value)
    }
    fn publish_scalars(&mut self, t: Type, r: Range<usize>) -> Value {
        debug_assert!(
            self.values[r.clone()]
                .iter()
                .all(|v| !matches!(v, Value::Ref(_)))
        );
        let value = self.publish_cell(t, Stored::Values(r), 0);
        let Value::Ref(h) = value else { unreachable!() };
        self.cells[h.index() as usize].scalar_array = true;
        value
    }
    // Homogeneous scalar arguments have already been verified. Write them
    // directly to their destination without building a second argument list.
    pub(crate) fn scalar_array(
        &mut self,
        t: Type,
        items: impl ExactSizeIterator<Item = Value>,
    ) -> Result<Value, Trap> {
        if items.len() == 0 {
            return self.empty_values(t);
        }
        self.prepare_cell()?;
        if let Some(r) = self.reuse_values(items.len()) {
            for (slot, item) in self.values[r.clone()].iter_mut().zip(items) {
                *slot = item;
            }
            return Ok(self.publish_scalars(t, r));
        }
        let start = self.values.len();
        let end = start.checked_add(items.len()).ok_or(Trap::HeapLimit)?;
        if end > self.values.capacity() {
            let room = self.remaining()?;
            reserve_tail(
                &mut self.values,
                items.len(),
                self.limits.storage,
                room,
                &mut self.profile,
            )?;
        }
        let r = start..end;
        self.values.extend(items);
        Ok(self.publish_scalars(t, r))
    }
    // Keep source ranges as indices across a possible arena relocation.
    pub(crate) fn copy_bytes(&mut self, ty: Type, inputs: &[Value]) -> Result<Value, Trap> {
        let mut n = 0usize;
        for &v in inputs {
            n = n
                .checked_add(self.as_bytes(v)?.len())
                .ok_or(Trap::HeapLimit)?;
        }
        // Immutable concatenation can return the sole nonempty input.
        if let [a, b] = inputs
            && a.ty() == ty
            && b.ty() == ty
        {
            let len = self.as_bytes(*a)?.len();
            if len == 0 {
                return Ok(*b);
            }
            if len == n {
                return Ok(*a);
            }
        }
        self.prepare_cell()?;
        let hole = self.reuse_bytes(n);
        let dest = if let Some((r, _)) = &hole {
            r.clone()
        } else {
            let room = self.remaining()?;
            reserve_tail(
                &mut self.bytes,
                n,
                self.limits.storage,
                room,
                &mut self.profile,
            )?
        };
        let mut at = dest.start;
        for &v in inputs {
            // Source handles and the total length were checked before
            // removing a hole. No collection runs during the copy.
            at += self.write_bytes(v, None, at);
        }
        debug_assert_eq!(at, dest.end);
        Ok(match hole {
            Some((_, padding)) => self.publish_cell(ty, Stored::Bytes(dest), padding),
            None => self.publish(ty, Stored::Bytes(dest)),
        })
    }

    // Copy a validated slice into a reserved tail or a disjoint free block.
    // Pool sources are addressed by index even after a reallocation.
    fn write_bytes(&mut self, v: Value, range: Option<Range<usize>>, at: usize) -> usize {
        let Value::Ref(h) = v else { unreachable!() };
        match self.cells[h.index() as usize].data.as_ref().unwrap() {
            Stored::Bytes(src) => {
                let r =
                    range.map_or_else(|| src.clone(), |r| src.start + r.start..src.start + r.end);
                let len = r.len();
                if at == self.bytes.len() {
                    self.bytes.extend_from_within(r);
                } else {
                    self.bytes.copy_within(r, at);
                }
                len
            }
            other => {
                let b = other.bytes(&[]).unwrap();
                let b = range.map_or(b, |r| &b[r]);
                if at == self.bytes.len() {
                    self.bytes.extend_from_slice(b);
                } else {
                    self.bytes[at..at + b.len()].copy_from_slice(b);
                }
                b.len()
            }
        }
    }
    pub(crate) fn update(
        &mut self,
        ty: Type,
        src: Value,
        tail: &[Value],
        replace: Option<usize>,
    ) -> Result<Value, Trap> {
        let Stored::Values(r) = self.stored(src)? else {
            return Err(Trap::InvalidHandle);
        };
        let r = r.clone();
        let n = r
            .len()
            .checked_add(if replace.is_some() { 0 } else { tail.len() })
            .ok_or(Trap::HeapLimit)?;
        self.prepare_cell()?;
        let dest = if let Some(dest) = self.reuse_values(n) {
            let split = dest.start + r.len();
            self.values.copy_within(r, dest.start);
            if replace.is_none() {
                self.values[split..dest.end].copy_from_slice(tail);
            }
            dest
        } else {
            let room = self.remaining()?;
            let dest = reserve_tail(
                &mut self.values,
                n,
                self.limits.storage,
                room,
                &mut self.profile,
            )?;
            self.values.extend_from_within(r);
            if replace.is_none() {
                self.values.extend_from_slice(tail);
            }
            dest
        };
        if let Some(i) = replace {
            self.values[dest.start + i + 1] = tail[1];
        }
        Ok(self.publish(ty, Stored::Values(dest)))
    }
    // Iterator collection uses a private immutable chain. Each append stores
    // two values, and only the finished array exposes a contiguous slice.
    pub(crate) fn collect_len(&self, chain: Value) -> Result<usize, Trap> {
        match self.stored(chain)? {
            Stored::Collect(_, len) => Ok(*len),
            Stored::Values(r) if r.is_empty() => Ok(0),
            _ => Err(Trap::InvalidHandle),
        }
    }

    pub(crate) fn collect_push(
        &mut self,
        ty: Type,
        chain: Value,
        item: Value,
    ) -> Result<Value, Trap> {
        let len = self
            .collect_len(chain)?
            .checked_add(1)
            .ok_or(Trap::HeapLimit)?;
        // Each immutable chunk holds a predecessor and up to eight items.
        // Only copy the short tail: an alias of the old chain can still be
        // finished independently, and full chunks stay shared.
        const ITEMS: usize = 8;
        let mut chunk = [Value::Bool(false); ITEMS + 1];
        let used = match self.stored(chain)? {
            Stored::Collect(r, _) if r.len() <= ITEMS => {
                chunk[..r.len()].copy_from_slice(&self.values[r.clone()]);
                r.len()
            }
            _ => {
                chunk[0] = chain;
                1
            }
        };
        chunk[used] = item;
        let range = self.copy_values(&chunk[..=used])?;
        Ok(self.publish(ty, Stored::Collect(range, len)))
    }

    pub(crate) fn collect_finish(&mut self, ty: Type, mut chain: Value) -> Result<Value, Trap> {
        let len = self.collect_len(chain)?;
        if len == 0 {
            return Ok(chain);
        }
        let remaining = self.prepare()?;
        let dest = reserve_tail(
            &mut self.values,
            len,
            self.limits.storage,
            remaining,
            &mut self.profile,
        )?;
        self.values.resize(dest.end, Value::Bool(false));
        let mut end = dest.end;
        while end > dest.start {
            let Stored::Collect(range, _) = self.stored(chain)? else {
                return Err(Trap::InvalidHandle);
            };
            let items = range.start + 1..range.end;
            chain = self.values[range.start];
            end -= items.len();
            self.values.copy_within(items, end);
        }
        Ok(self.publish_tail(ty, Stored::Values(dest)))
    }

    pub(crate) fn keys(&mut self, ty: Type, src: Value) -> Result<Value, Trap> {
        let Stored::Values(r) = self.stored(src)? else {
            return Err(Trap::InvalidHandle);
        };
        let r = r.clone();
        let remaining = self.prepare()?;
        let dest = reserve_tail(
            &mut self.values,
            r.len() / 2,
            self.limits.storage,
            remaining,
            &mut self.profile,
        )?;
        for i in r.step_by(2) {
            self.values.push(self.values[i]);
        }
        Ok(self.publish_tail(ty, Stored::Values(dest)))
    }
    fn publish(&mut self, ty: Type, data: Stored<'a>) -> Value {
        // Only pad new tails when the pool has spare capacity. A tight
        // workspace can still publish the original, unpadded range.
        let mut padding = 0;
        if self.incremental.is_some()
            && let Stored::Bytes(r) = &data
        {
            let extra = incremental::byte_width(r.len()) - r.len();
            if extra != 0 && r.end == self.bytes.len() && extra <= self.bytes.capacity() - r.end {
                self.bytes.resize(r.end + extra, 0);
                padding = extra as u8;
            }
        }
        if self.incremental.is_some()
            && matches!(
                data,
                Stored::Values(_) | Stored::Collect(..) | Stored::Buffer(..)
            )
        {
            self.retain_edges(&data);
        }
        self.publish_cell(ty, data, padding)
    }

    // Publish a prepared cell only after payload accounting and all
    // heap-to-heap retains are complete. This step cannot fail.
    #[inline]
    fn publish_cell(&mut self, ty: Type, data: Stored<'a>, padding: u8) -> Value {
        let index = self.free.pop().unwrap() as usize;
        let cell = &mut self.cells[index];
        let generation = cell.generation + 1;

        cell.generation = generation;
        cell.padding = padding;
        cell.scalar_array = false;
        assert!(cell.data.is_none(), "free cell is occupied");
        cell.data = Some(data);
        Value::Ref(
            self.owner
                .handle(index as u32, generation, ty)
                .expect("heap object type"),
        )
    }
    #[inline]
    fn stored(&self, v: Value) -> Result<&Stored<'a>, Trap> {
        let Value::Ref(h) = v else {
            return Err(Trap::InvalidHandle);
        };
        self.cells
            .get(h.index() as usize)
            .filter(|c| h.owner() == self.owner.id() && c.generation == h.generation())
            .and_then(|c| c.data.as_ref())
            .ok_or(Trap::InvalidHandle)
    }
    pub(crate) fn get(&self, v: Value) -> Result<View<'_>, Trap> {
        // Published cells always have a positive generation. A generation of
        // zero and a nonzero index encodes a capture-free site, never a cell.
        if let Value::Ref(h) = v
            && h.generation() == 0
            && h.owner() == self.owner.id()
            && h.index() != 0
        {
            return Ok(View::EmptyClosure(h.index() as usize - 1));
        }
        Ok(match self.stored(v)? {
            b @ (Stored::Bytes(_) | Stored::Borrowed(_) | Stored::Owned(_)) => {
                View::Bytes(b.bytes(&self.bytes)?)
            }
            Stored::Values(r) => View::Values(&self.values[r.clone()]),
            Stored::External(_, k) => View::External(*k),
            Stored::Shared(..) | Stored::Pointer(_, Some(_)) => View::Pointer,
            // The host recorder can inspect the initialized prefix. validate()
            // rejects this internal handle at every public argument boundary.
            Stored::Buffer(r, len, _) => View::Values(&self.values[r.start..r.start + len]),
            Stored::Pointer(_, None) | Stored::Collect(..) => {
                return Err(Trap::InvalidHandle);
            }
        })
    }
    /// Borrow immutable UTF-8 for the heap lifetime. The host retains the storage.
    pub fn borrow_text(&mut self, text: &'a str) -> Result<Value, Trap> {
        if text.len() > self.limits.bytes {
            return Err(Trap::HeapLimit);
        }
        self.prepare_cell()?;
        Ok(self.publish(Type::Str, Stored::Borrowed(text)))
    }
    /// Adopt a String without moving its bytes. Charge its full capacity until GC.
    pub fn take_text(&mut self, text: String) -> Result<Value, Trap> {
        if matches!(self.limits.storage, Storage::Fixed) {
            return Err(Trap::HeapLimit);
        }
        self.prepare_cell()?;
        self.room(text.capacity())?;
        self.owned_capacity += text.capacity();
        Ok(self.publish(Type::Str, Stored::Owned(text)))
    }
    #[inline]
    pub fn text(&mut self, s: &str) -> Result<Value, Trap> {
        self.bytes_value(Type::Str, s.as_bytes())
    }
    #[inline]
    pub fn bytes(&mut self, b: &[u8]) -> Result<Value, Trap> {
        self.bytes_value(Type::Bytes, b)
    }
    /// Reuse an immutable literal at a verified bytecode site until the next collection.
    pub(crate) fn bytecode_literal(
        &mut self,
        site: LiteralSite,
        ty: Type,
        bytes: &[u8],
    ) -> Result<Value, Trap> {
        let index = site
            .instruction
            .wrapping_add(site.function.wrapping_mul(37))
            % LITERAL_CACHE_SIZE;
        if let Some((cached, value)) = self.literals[index]
            && cached == site
        {
            return Ok(value);
        }
        let value = self.bytes_value(ty, bytes)?;
        self.literals[index] = Some((site, value));
        Ok(value)
    }

    #[inline]
    pub(crate) fn bytes_value(&mut self, t: Type, b: &[u8]) -> Result<Value, Trap> {
        if b.len() > self.limits.bytes {
            return Err(Trap::HeapLimit);
        }
        self.prepare_cell()?;
        if let Some((r, padding)) = self.reuse_bytes(b.len()) {
            self.bytes[r.clone()].copy_from_slice(b);
            return Ok(self.publish_cell(t, Stored::Bytes(r), padding));
        }
        self.append_bytes(t, b)
    }

    fn append_bytes(&mut self, t: Type, b: &[u8]) -> Result<Value, Trap> {
        let remaining = self.remaining()?;
        let r = reserve_tail(
            &mut self.bytes,
            b.len(),
            self.limits.storage,
            remaining,
            &mut self.profile,
        )?;
        self.bytes.extend_from_slice(b);
        Ok(self.publish(t, Stored::Bytes(r)))
    }
    /// Intern UTF-8 from a host buffer under the normal atom limits.
    pub fn atom(&mut self, text: &str) -> Result<Value, Trap> {
        self.intern_from(AtomSource::Incoming(text.as_bytes()))
    }
    pub(crate) fn intern(&mut self, src: Value) -> Result<Value, Trap> {
        self.intern_from(AtomSource::Local(src))
    }
    fn intern_from(&mut self, src: AtomSource<'_>) -> Result<Value, Trap> {
        let b = match src {
            AtomSource::Local(v) => self.as_bytes(v)?,
            AtomSource::Incoming(data) => data,
        };
        for &a in &self.atoms {
            if self.as_bytes(a)? == b {
                return Ok(a);
            }
        }
        let bytes = self
            .atom_bytes
            .checked_add(b.len())
            .ok_or(Trap::AtomLimit)?;
        if self.atoms.len() >= self.limits.atoms || bytes > self.limits.atom_bytes {
            return Err(Trap::AtomLimit);
        }
        if self.atoms.len() == self.atoms.capacity() {
            if matches!(self.limits.storage, Storage::Fixed) {
                return Err(Trap::HeapLimit);
            }
            self.room(size_of::<Value>())?;
            let target = self.atoms.len() + 1;
            reserve(&mut self.atoms, target, &mut self.profile)?;
        }
        let v = match src {
            AtomSource::Local(v) => self.copy_bytes(Type::Atom, &[v])?,
            AtomSource::Incoming(data) => self.bytes_value(Type::Atom, data)?,
        };
        self.atoms.push(v);
        self.atom_bytes = bytes;
        Ok(v)
    }
    /// Retag an immutable handle only. Both views keep the same GC cell alive.
    pub(crate) fn byte_view(&self, value: Value, ty: Type) -> Result<Value, Trap> {
        let Value::Ref(mut handle) = value else {
            return Err(Trap::InvalidHandle);
        };
        match (handle.ty(), ty) {
            (Type::Str, Type::Bytes) => {
                self.stored(value)?;
            }
            (Type::Bytes, Type::Str) => {
                std::str::from_utf8(self.as_bytes(value)?).map_err(|_| Trap::Decode)?;
            }
            _ => return Err(Trap::SignatureMismatch),
        }
        handle = Handle::from_bits(handle.bits(), self.owner, ty).ok_or(Trap::InvalidHandle)?;
        Ok(Value::Ref(handle))
    }
    pub(crate) fn byte_at(&self, v: Value, index: usize) -> Result<Value, Trap> {
        self.as_bytes(v)?
            .get(index)
            .copied()
            .map(Value::U8)
            .ok_or(Trap::Bounds)
    }
    pub fn as_bytes(&self, v: Value) -> Result<&[u8], Trap> {
        match self.get(v)? {
            View::Bytes(b) => Ok(b),
            _ => Err(Trap::InvalidHandle),
        }
    }
    pub fn as_str(&self, v: Value) -> Result<&str, Trap> {
        match self.stored(v)? {
            Stored::Owned(s) => Ok(s.as_str()),
            Stored::Borrowed(s) => Ok(s),
            other => str::from_utf8(other.bytes(&self.bytes)?).map_err(|_| Trap::InvalidHandle),
        }
    }
    // The current heap owns every live frame. Callbacks that change its
    // identity abort before dispatch can resume.
    #[inline]
    fn frame_values(&self, bits: u64) -> Result<&[Value], Trap> {
        let cell = self
            .cells
            .get(bits as u32 as usize)
            .ok_or(Trap::InvalidHandle)?;
        if cell.generation != (bits >> 32) as u32 {
            return Err(Trap::InvalidHandle);
        }
        let Some(Stored::Values(r)) = &cell.data else {
            return Err(Trap::InvalidHandle);
        };
        Ok(&self.values[r.clone()])
    }
    #[inline]
    pub(crate) fn array_get(&self, bits: u64, index: usize) -> Result<Value, Trap> {
        self.frame_values(bits)?
            .get(index)
            .copied()
            .ok_or(Trap::Bounds)
    }
    pub fn values(&self, v: Value) -> Result<&[Value], Trap> {
        match self.get(v)? {
            View::Values(v) => Ok(v),
            _ => Err(Trap::InvalidHandle),
        }
    }
    pub fn host_object(&mut self, types: &Registry, ty: Type, key: u64) -> Result<Value, Trap> {
        if !matches!(types.descriptor(ty).map(|d| &d.kind), Some(Kind::Opaque)) {
            return Err(Trap::SignatureMismatch);
        }
        self.register_host(Stored::External(ty, key))
    }
    pub fn host_key(&self, v: Value) -> Result<u64, Trap> {
        match self.get(v)? {
            View::External(n) => Ok(n),
            _ => Err(Trap::InvalidHandle),
        }
    }
    pub fn equal(&self, a: Value, b: Value) -> Result<bool, Trap> {
        if a.ty() != b.ty() {
            return Ok(false);
        }
        if matches!(a.ty(), Type::Str | Type::Bytes) {
            return Ok(self.as_bytes(a)? == self.as_bytes(b)?);
        }
        Ok(a == b)
    }
    #[inline]
    pub fn validate(&self, types: &Registry, v: Value) -> Result<(), Trap> {
        if !types.valid(v.ty()) || matches!(v,Value::Type(t) if !types.valid(t)) {
            return Err(Trap::SignatureMismatch);
        }
        if matches!(v, Value::Ref(h) if h.generation() != 0) {
            return match self.stored(v)? {
                Stored::Pointer(_, None) | Stored::Buffer(..) => Err(Trap::InvalidHandle),
                // A collector travels in an array register. Only CollectFinish
                // can materialize it as a contiguous array.
                Stored::Collect(..)
                    if !matches!(
                        types.descriptor(v.ty()).map(|d| &d.kind),
                        Some(Kind::Array(_))
                    ) =>
                {
                    Err(Trap::InvalidHandle)
                }
                _ => Ok(()),
            };
        }
        if matches!(v, Value::Ref(_))
            && let View::EmptyClosure(site) = self.get(v)?
            && !matches!(types.descriptor(v.ty()).map(|d|&d.kind),Some(Kind::Closure{captures,..}) if captures.get(site).is_some_and(Vec::is_empty))
        {
            return Err(Trap::InvalidHandle);
        }
        Ok(())
    }
    fn payload(&self) -> usize {
        self.owned_capacity + self.bytes.len() + self.values.len() * size_of::<Value>()
    }
    /// Between calls an entire argument graph must fit before VM safe points
    /// resume. Check occupied space, not reserved pages kept for reuse.
    pub fn input_pressure(&self) -> bool {
        if self.live() == 0 {
            return false;
        }
        if self.live() > self.limits.objects / 2 || self.compaction_pending() {
            return true;
        }
        match self.limits.storage {
            Storage::Fixed => {
                self.bytes.len() > self.bytes.capacity() / 2
                    || self.values.len() > self.values.capacity() / 2
            }
            Storage::Pages(_) => {
                let spare = self.limits.bytes.saturating_sub(self.reserved());
                let bytes = self.bytes.capacity().saturating_sub(self.bytes.len());
                let values = self.values.capacity().saturating_sub(self.values.len());
                self.bytes.len() > spare.saturating_add(bytes)
                    || self.values.len() > (spare / size_of::<Value>()).saturating_add(values)
                    || self.owned_capacity > spare
            }
        }
    }

    pub(crate) fn should_collect(&self) -> bool {
        let growth = self.live() - self.last_live;
        // A fixed partition can fill before aggregate payload growth
        // reaches the normal threshold. Request compaction while it fits.
        if growth != 0
            && self.incremental.is_some()
            && matches!(self.limits.storage, Storage::Fixed)
            && !self.has_headroom()
        {
            return true;
        }
        // Incremental sweeping uses its bounded step thresholds. Full
        // collection must amortize traversal as the surviving set grows.
        let (object_threshold, byte_threshold) = if self.incremental.is_some() {
            (
                if self.step_time.is_some() {
                    16
                } else {
                    // Once survivors span a full sweep window, spread reclamation
                    // across smaller bursts to reduce long pauses.
                    let burst = if self.last_live >= incremental::MAX_WINDOW {
                        64
                    } else {
                        96
                    };
                    burst.min(self.step_limit / 2)
                },
                16384,
            )
        } else {
            (
                (self.last_live / 2).max(32),
                (self.last_payload / 2).max(16384),
            )
        };
        let objects =
            (self.limits.objects.saturating_sub(self.last_live) / 2).clamp(1, object_threshold);
        let bytes =
            (self.limits.bytes.saturating_sub(self.last_payload) / 4).clamp(1, byte_threshold);
        growth >= objects || self.active_payload() - self.last_payload >= bytes
    }
    pub fn collections(&self) -> usize {
        self.collections
    }
    pub(crate) fn collection_cost(&self) -> usize {
        let cells = self.cells.len();
        let saved = self.undo.as_ref().map_or(0, |u| u.len().saturating_mul(2));
        if self.can_step() {
            return self
                .step_cost()
                .saturating_add(self.atoms.len())
                .saturating_add(saved);
        }
        let passes =
            4 + usize::from(self.incremental.is_some()) * 2 + 2 * cells.max(1).ilog2() as usize;
        cells
            .saturating_mul(passes)
            .saturating_add(self.payload())
            .saturating_add(self.atoms.len())
            .saturating_add(self.roots.len())
            .saturating_add(saved)
    }
    pub(crate) fn revision(&self) -> (u32, usize) {
        (self.owner.id(), self.collections)
    }
    // A limited sweep requires the caller to have checked can_step().
    pub(crate) fn collect(&mut self, roots: impl Iterator<Item = Value>, window: Option<usize>) {
        let started = self.profile.as_ref().map(|_| Instant::now());
        self.collections = self.collections.saturating_add(1);
        self.empty_values.fill(None);
        self.literals.fill(None);
        if let Some(cap) = window {
            self.step(roots, cap);
        } else {
            self.collect_inner(roots);
            if let Some(gc) = &mut self.incremental {
                *gc = Incremental::default_with_steps(gc.steps);
                self.rebuild_edges();
            }
        }
        if let (Some(started), Some(profile)) = (started, &mut self.profile) {
            profile.collections += 1;
            let elapsed = started.elapsed();
            profile.full_collections += u64::from(window.is_none());
            profile.collection_time += elapsed;
            profile.max_collection_time = profile.max_collection_time.max(elapsed);
        }
    }

    fn collect_inner(&mut self, roots: impl Iterator<Item = Value>) {
        let owner = self.owner;
        let mark = |v: Value, cells: &mut [Cell<'a>], work: &mut Pool<'_, u32>| {
            if let Value::Ref(h) = v
                && h.owner() == owner.id()
                && let Some(c) = cells.get_mut(h.index() as usize)
                && c.generation == h.generation()
                && c.data.is_some()
                && !c.marked
            {
                c.marked = true;
                work.push(h.index());
            }
        };
        // The host root iterator can unwind. Never let a queued live
        // index become a free slot if the host catches that panic.
        struct RootScan<'h, 'a> {
            heap: &'h mut Heap<'a>,
            prefix: usize,
        }
        impl Drop for RootScan<'_, '_> {
            fn drop(&mut self) {
                for &i in &self.heap.free[self.prefix..] {
                    self.heap.cells[i as usize].marked = false;
                }
                self.heap.free.truncate(self.prefix);
            }
        }
        let prefix = self.free.len();
        let mut scan = RootScan { heap: self, prefix };
        let heap = &mut *scan.heap;
        if let Some(undo) = &heap.undo {
            for &(cell, v) in undo.values() {
                mark(cell, &mut heap.cells, &mut heap.free);
                mark(v, &mut heap.cells, &mut heap.free);
            }
        }
        for (_, w) in &heap.roots {
            if let Some(v) = w.upgrade() {
                mark(*v, &mut heap.cells, &mut heap.free)
            }
        }
        for v in roots.chain(heap.atoms.iter().copied()) {
            mark(v, &mut heap.cells, &mut heap.free)
        }
        scan.prefix = scan.heap.free.len();
        drop(scan);
        while self.free.len() > prefix {
            let i = self.free.pop().unwrap() as usize;
            if self.cells[i].scalar_array {
                continue;
            }
            if let Some(Stored::Values(r) | Stored::Collect(r, _) | Stored::Buffer(r, _, _)) =
                &self.cells[i].data
            {
                for &v in &self.values[r.clone()] {
                    mark(v, &mut self.cells, &mut self.free)
                }
            }
        }
        for (i, c) in self.cells.iter_mut().enumerate() {
            if !c.marked
                && let Some(data) = c.data.take()
            {
                if let Stored::Owned(text) = data {
                    self.owned_capacity -= text.capacity();
                }
                self.free.push(i as u32)
            }
            c.marked = false;
        }
        self.host_index
            .retain(|e| self.cells[e.index as usize].data.is_some());
        self.last_live = self.live();
        if self.last_live == 0 {
            self.bytes.clear();
            self.values.clear();
            self.last_payload = 0;
            return;
        }
        compact(&mut self.bytes, &mut self.cells, &mut self.free, |d| {
            if let Stored::Bytes(r) = d {
                Some(r)
            } else {
                None
            }
        });
        compact(&mut self.values, &mut self.cells, &mut self.free, |d| {
            if let Stored::Values(r) | Stored::Collect(r, _) | Stored::Buffer(r, _, _) = d {
                Some(r)
            } else {
                None
            }
        });
        self.last_payload = self.payload();
    }
}

impl<'a> Heap<'a> {
    pub(crate) fn identity(&self) -> HandleOwner {
        self.owner
    }
    pub(crate) fn resolve(&self, bits: u64, ty: Type) -> Result<Value, Trap> {
        let v = Value::Ref(Handle::from_bits(bits, self.owner, ty).ok_or(Trap::InvalidHandle)?);
        self.get(v)?;
        Ok(v)
    }
}

impl Heap<'_> {
    #[inline]
    pub(crate) fn closure_is(&self, closure: Value, site: usize) -> Result<bool, Trap> {
        match self.get(closure)? {
            View::EmptyClosure(tag) => Ok(tag == site),
            View::Values(env) => Ok(env.first() == Some(&Value::I64(site as i64))),
            _ => Err(Trap::InvalidHandle),
        }
    }
    #[inline]
    pub(crate) fn capture(&self, closure: Value, site: usize, index: usize) -> Result<Value, Trap> {
        let View::Values(env) = self.get(closure)? else {
            return Err(Trap::InvalidVariant);
        };
        if env.first() != Some(&Value::I64(site as i64)) {
            return Err(Trap::InvalidVariant);
        }
        env.get(1 + index).copied().ok_or(Trap::InvalidVariant)
    }
    pub(crate) fn close(&mut self, ty: Type, site: usize, args: &[Value]) -> Result<Value, Trap> {
        if args.is_empty() {
            if self.owner.id() == 0 || site >= MAX_CODE {
                return Err(Trap::HeapLimit);
            }
            return Ok(Value::Ref(
                self.owner
                    .handle(site as u32 + 1, 0, ty)
                    .ok_or(Trap::InvalidHandle)?,
            ));
        }
        // Small capture lists can claim a recycled range directly, avoiding
        // growing the tail and moving the environment after publication.
        if let [one] = args {
            return self.insert_values(ty, &[Value::I64(site as i64), *one]);
        }
        if let [one, two] = args {
            return self.insert_values(ty, &[Value::I64(site as i64), *one, *two]);
        }
        let room = self.prepare()?;
        let r = reserve_tail(
            &mut self.values,
            args.len() + 1,
            self.limits.storage,
            room,
            &mut self.profile,
        )?;
        self.values.push(Value::I64(site as i64));
        self.values.extend_from_slice(args);
        Ok(self.publish_tail(ty, Stored::Values(r)))
    }
    #[inline]
    pub fn array(&mut self, types: &Registry, ty: Type, values: &[Value]) -> Result<Value, Trap> {
        let Some(Kind::Array(element)) = types.descriptor(ty).map(|d| &d.kind) else {
            return Err(Trap::SignatureMismatch);
        };
        for &value in values {
            if value.ty() != *element {
                return Err(Trap::SignatureMismatch);
            }
            self.validate(types, value)?;
        }
        if values.is_empty() {
            return self.empty_values(ty);
        }
        let range = self.copy_values(values)?;
        if element.is_numeric() || *element == Type::Bool {
            return Ok(self.publish_scalars(ty, range));
        }
        // All handles were checked above. No safe point can intervene.
        // Count edges only once all fallible operations have succeeded.
        if self.incremental.is_some() {
            for &v in values {
                if let Value::Ref(h) = v
                    && h.generation() != 0
                {
                    let c = &mut self.cells[h.index() as usize];
                    c.incoming = c.incoming.saturating_add(1);
                }
            }
        }
        Ok(self.publish_cell(ty, Stored::Values(range), 0))
    }
    pub fn pack(
        &mut self,
        types: &Registry,
        t: Type,
        tag: usize,
        fields: &[Value],
    ) -> Result<Value, Trap> {
        let v = types.variant(t, tag).ok_or(Trap::InvalidVariant)?;
        if !(1..=MAX_WIDTH).contains(&types.width(t)) || fields.len() != v.fields.len() {
            return Err(Trap::SignatureMismatch);
        }
        let mut data = [Value::Bool(false); MAX_WIDTH];
        let vals = &mut data[..types.width(t)];
        vals[0] = Value::I64(tag as i64);
        let mut offset = 1;
        for (&arg, (_, ty)) in fields.iter().zip(&v.fields) {
            self.validate(types, arg)?;
            if arg.ty() != *ty {
                return Err(Trap::SignatureMismatch);
            }
            if types.inline(*ty) {
                let src = self.values(arg)?;
                vals[offset..offset + src.len()].copy_from_slice(src);
                offset += src.len()
            } else {
                vals[offset] = arg;
                offset += 1
            }
        }
        self.insert_values(t, vals)
    }
}
