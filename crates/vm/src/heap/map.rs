//! A lazy chained index for the most recently queried immutable map.
//! Store entry numbers, never payload addresses or roots. Compaction preserves
//! the entry order. A generation check precedes every use, including hits.
use super::*;
use library::charge;

const INLINE: usize = 512;
pub(super) struct Index<'a> {
    candidate: u64,
    indexed: u64,
    small: [u16; INLINE],
    large: Pool<'a, u16>,
}
impl<'a> Index<'a> {
    pub(super) fn new(alloc: HostAllocator<'a>) -> Self {
        Self {
            candidate: 0,
            indexed: 0,
            small: [0; INLINE],
            large: Vec::new_in(alloc),
        }
    }
    pub(super) fn reserved(&self) -> usize {
        self.large.capacity() * size_of::<u16>()
    }
    fn table(&mut self, size: usize) -> &mut [u16] {
        if size <= INLINE {
            &mut self.small[..size]
        } else {
            &mut self.large[..size]
        }
    }
}

impl Heap<'_> {
    // Reserve once. The index refers only to the unpublished destination.
    pub(super) fn merge(
        &mut self,
        ty: Type,
        args: &[Value],
        map: bool,
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        let mut size = 0usize;
        for &arg in args {
            let Stored::Values(r) = self.stored(arg)? else {
                return Err(Trap::InvalidHandle);
            };
            if map && !r.len().is_multiple_of(2) {
                return Err(Trap::InvalidHandle);
            }
            size = size.checked_add(r.len()).ok_or(Trap::HeapLimit)?;
        }
        charge(fuel, size)?;
        self.prepare_cell()?;
        if size == 0 {
            return self.empty_values(ty);
        }
        let mut inline = [0usize; 64];
        let mut large = Vec::new_in(self.allocator());
        let mut room = self.remaining()?;
        let slots = if map && size > inline.len() {
            room = room
                .checked_sub(
                    size.checked_mul(size_of::<usize>())
                        .ok_or(Trap::HeapLimit)?,
                )
                .ok_or(Trap::HeapLimit)?;
            large
                .try_reserve_exact(size)
                .map_err(|_| Trap::OutOfMemory)?;
            large.resize(size, 0usize);
            large.as_mut_slice()
        } else {
            &mut inline[..]
        };
        let start = reserve_tail(
            &mut self.values,
            size,
            self.limits.storage,
            room,
            &mut self.profile,
        )?
        .start;
        let result = (|| {
            for &arg in args {
                let Stored::Values(r) = self.stored(arg)? else {
                    return Err(Trap::InvalidHandle);
                };
                let range = r.clone();
                if !map {
                    self.values.extend_from_within(range);
                    continue;
                }
                for i in range.step_by(2) {
                    let key = self.values[i];
                    let value = self.values[i + 1];
                    let mut pos = self.bucket(key, size)?;
                    let cost = if matches!(key.ty(), Type::Str | Type::Bytes) {
                        1 + self.as_bytes(key)?.len()
                    } else {
                        1
                    };
                    loop {
                        let index = slots[pos];
                        if index == 0 {
                            slots[pos] = self.values.len() + 1;
                            self.values.push(key);
                            self.values.push(value);
                            break;
                        }
                        charge(fuel, cost)?;
                        if self.equal(self.values[index - 1], key)? {
                            self.values[index] = value;
                            break;
                        }
                        pos = (pos + 1) % size;
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.values.truncate(start);
            return Err(e);
        }
        Ok(self.publish(ty, Stored::Values(start..self.values.len())))
    }

    // Verified alternating inputs. Preserve first insertion order and replace
    // the value at an existing key, just like a sequence of put operations.
    pub(crate) fn map_literal(
        &mut self,
        ty: Type,
        args: &[Value],
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        if args.len() > MAX_REGS || !args.len().is_multiple_of(2) {
            return Err(Trap::SignatureMismatch);
        }
        let mut entries = arrayvec::ArrayVec::<Value, MAX_REGS>::new();
        let mut slots = [0u16; MAX_REGS];
        let size = args.len();
        for &[key, value] in args.as_chunks::<2>().0 {
            let mut pos = self.bucket(key, size)?;
            let cost = if matches!(key.ty(), Type::Str | Type::Bytes) {
                1 + self.as_bytes(key)?.len()
            } else {
                1
            };
            loop {
                let index = usize::from(slots[pos]);
                if index == 0 {
                    charge(fuel, 1)?;
                    slots[pos] = (entries.len() + 1) as u16;
                    entries.push(key);
                    entries.push(value);
                    break;
                }
                charge(fuel, cost)?;
                if self.equal(entries[index - 1], key)? {
                    entries[index] = value;
                    break;
                }
                pos = (pos + 1) % size;
            }
        }
        self.insert_values(ty, &entries)
    }

    /// Construct a map from alternating keys and values in iteration order.
    /// Sort a temporary key index, never the caller's entries.
    pub fn map(&mut self, types: &Registry, ty: Type, entries: &[Value]) -> Result<Value, Trap> {
        let Some(Kind::Map(k, v)) = types.descriptor(ty).map(|d| &d.kind) else {
            return Err(Trap::SignatureMismatch);
        };
        if !entries.len().is_multiple_of(2) {
            return Err(Trap::SignatureMismatch);
        }
        let n = entries.len() / 2;
        if n > self.remaining()? / size_of::<(u64, &[u8])>() {
            return Err(Trap::HeapLimit);
        }
        let mut keys = Vec::new_in(self.allocator());
        keys.try_reserve_exact(n).map_err(|_| Trap::OutOfMemory)?;
        for pair in entries.as_chunks::<2>().0 {
            if pair[0].ty() != *k || pair[1].ty() != *v {
                return Err(Trap::SignatureMismatch);
            }
            self.validate(types, pair[0])?;
            self.validate(types, pair[1])?;
            let empty = &[][..];
            keys.push(match pair[0] {
                Value::Bool(b) => (b as u64, empty),
                Value::Type(t) => (u64::from(Registry::encode_type(t)), empty),
                key if key.ty().is_integer() => (key.number_bits().unwrap(), empty),
                key if matches!(k, Type::Str | Type::Bytes | Type::Atom) => {
                    (0, self.as_bytes(key)?)
                }
                _ => return Err(Trap::SignatureMismatch),
            });
        }
        keys.sort_unstable();
        if keys.windows(2).any(|p| p[0] == p[1]) {
            return Err(Trap::SignatureMismatch);
        }
        drop(keys);
        self.insert_values(ty, entries)
    }

    // Bound work even for very long text keys. Equality resolves all hash
    // collisions, including equal text held by distinct string handles.
    #[inline]
    fn bucket(&self, key: Value, n: usize) -> Result<usize, Trap> {
        let bits = match key {
            Value::Ref(_) if matches!(key.ty(), Type::Str | Type::Bytes) => {
                let bytes = self.as_bytes(key)?;
                let mut sample = [0; 8];
                let half = 4.min(bytes.len());
                sample[..half].copy_from_slice(&bytes[..half]);
                sample[4..4 + half].copy_from_slice(&bytes[bytes.len() - half..]);
                u64::from_le_bytes(sample) ^ bytes.len() as u64
            }
            Value::Ref(h) => h.bits(),
            Value::Bool(b) => b as u64,
            Value::Type(t) => u64::from(Registry::encode_type(t)),
            _ => key.number_bits().ok_or(Trap::SignatureMismatch)?,
        };
        let hash = bits.wrapping_mul(0x9e3779b97f4a7c15);
        Ok((((hash >> 32) * n as u64) >> 32) as usize)
    }
    #[cold]
    fn build_index(&mut self, id: u64, range: Range<usize>, fuel: &mut u64) -> Result<bool, Trap> {
        // A sequence of put operations sees each version only once.
        if self.map_index.candidate != id {
            self.map_index.candidate = id;
            return Ok(false);
        }
        let size = range.len();
        let n = size / 2;
        if size > INLINE {
            let extra = size.saturating_sub(self.map_index.large.capacity()) * size_of::<u16>();
            if matches!(self.limits.storage, Storage::Fixed) || self.room(extra).is_err() {
                return Ok(false);
            }
        }
        // Choose the algorithm independently of the remaining budget.
        // Charge before allocating, clearing buckets or hashing entries.
        charge(fuel, size)?;
        if size > INLINE {
            if reserve(&mut self.map_index.large, size, &mut self.profile).is_err() {
                *fuel += size as u64;
                return Ok(false);
            }
            self.map_index.large.resize(size, 0);
        }
        self.map_index.indexed = 0;
        self.map_index.table(size)[..n].fill(0);
        // One-based links leave zero as the sentinel. Reverse insertion
        // preserves the first match even for host-provided duplicate keys.
        for i in (0..n).rev() {
            let bucket = self.bucket(self.values[range.start + 2 * i], n)?;
            let table = self.map_index.table(size);
            table[n + i] = table[bucket];
            table[bucket] = (i + 1) as u16;
        }
        self.map_index.indexed = id;
        Ok(true)
    }
    pub(crate) fn map_find(
        &mut self,
        map: Value,
        key: Value,
        fuel: &mut u64,
    ) -> Result<Option<usize>, Trap> {
        let Value::Ref(handle) = map else {
            return Err(Trap::InvalidHandle);
        };
        let Stored::Values(range) = self.stored(map)? else {
            return Err(Trap::InvalidHandle);
        };
        self.find_in_range(handle.bits(), range.clone(), key, fuel)
    }

    // The VM supplies an already-typed live frame slot. Resolve the handle
    // once and charge the same payload cost as the generic native operation.
    #[inline]
    pub(crate) fn get_i64_key(&mut self, id: u64, key: i64, fuel: &mut u64) -> Result<Value, Trap> {
        let cell = self
            .cells
            .get(id as u32 as usize)
            .filter(|c| c.generation == (id >> 32) as u32)
            .ok_or(Trap::InvalidHandle)?;
        let Some(Stored::Values(range)) = &cell.data else {
            return Err(Trap::InvalidHandle);
        };
        let range = range.clone();
        *fuel = fuel.checked_sub(1).ok_or(Trap::OutOfFuel)?;
        let start = range.start;
        let pos = self
            .find_in_range(id, range, Value::I64(key), fuel)?
            .ok_or(Trap::Bounds)?;
        Ok(self.values[start + pos + 1])
    }

    #[inline]
    fn find_in_range(
        &mut self,
        id: u64,
        range: Range<usize>,
        key: Value,
        fuel: &mut u64,
    ) -> Result<Option<usize>, Trap> {
        let size = range.len();
        if !size.is_multiple_of(2) {
            return Err(Trap::InvalidHandle);
        }
        // Hashing samples at most eight bytes. Equality can inspect
        // the entire key for every collision, even in the linear fallback.
        let probe = if matches!(key.ty(), Type::Str | Type::Bytes) {
            1 + self.as_bytes(key)?.len()
        } else {
            1
        };
        if !(32..=2 * u16::MAX as usize).contains(&size)
            || (self.map_index.indexed != id && !self.build_index(id, range.clone(), fuel)?)
        {
            for (i, &candidate) in self.values[range].iter().step_by(2).enumerate() {
                charge(fuel, probe)?;
                if self.equal(candidate, key)? {
                    return Ok(Some(2 * i));
                }
            }
            return Ok(None);
        }
        let n = size / 2;
        charge(fuel, 1)?;
        let bucket = self.bucket(key, n)?;
        let mut entry = self.map_index.table(size)[bucket];
        while entry != 0 {
            charge(fuel, probe)?;
            let pos = usize::from(entry - 1);
            let candidate = self.values[range.start + 2 * pos];
            let equal = match (candidate, key) {
                (Value::I64(x), Value::I64(y)) => x == y,
                _ => self.equal(candidate, key)?,
            };
            if equal {
                return Ok(Some(2 * pos));
            }
            entry = self.map_index.table(size)[n + pos];
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn map_type(key: Type) -> Type {
        let mut registry = Registry::default();
        let ty = registry.declare("TestMap").unwrap();
        registry.define(ty, Kind::Map(key, Type::I64)).unwrap();
        ty
    }

    #[test]
    fn index_tracks_the_version_across_compaction_and_reuse() {
        let ty = map_type(Type::I64);
        for storage in [Storage::Fixed, Storage::Pages(64)] {
            let mut heap = Heap::new(Limits {
                storage,
                ..Limits::default()
            });
            for n in [15, 16, 128, 256, 257, 1024, 32] {
                let data: Vec<_> = (0..n)
                    .flat_map(|k| [Value::I64(-k), Value::I64(k)])
                    .collect();
                let _dead = heap.insert_values(ty, &data).unwrap();
                let map = heap.insert_values(ty, &data).unwrap();
                let Value::Ref(h) = map else { unreachable!() };
                for _ in 0..2 {
                    for k in [0, n - 1, n / 2] {
                        let mut fuel = n as u64 * 4 + 2;
                        assert_eq!(heap.get_i64_key(h.bits(), -k, &mut fuel), Ok(Value::I64(k)));
                        assert!(fuel < n as u64 * 4 + 2);
                    }
                    let mut fuel = 1;
                    assert_eq!(
                        heap.get_i64_key(h.bits(), 1, &mut fuel),
                        Err(Trap::OutOfFuel)
                    );
                    assert_eq!(heap.map_find(map, Value::I64(1), &mut 10000), Ok(None));
                    heap.collect([map].into_iter(), None);
                }
                assert_eq!(
                    heap.map_index.indexed == h.bits(),
                    n >= 16 && (n <= 256 || matches!(storage, Storage::Pages(_)))
                );
                heap.collect(std::iter::empty(), None);
                assert_eq!(
                    heap.get_i64_key(h.bits(), 0, &mut 9999),
                    Err(Trap::InvalidHandle)
                );
            }
        }
    }

    #[test]
    fn cold_build_and_warm_lookups_charge_different_work() {
        let mut heap = Heap::default();
        let data: Vec<_> = (0..1000)
            .flat_map(|k| [Value::I64(k), Value::I64(k)])
            .collect();
        let map = heap.insert_values(map_type(Type::I64), &data).unwrap();
        let Value::Ref(h) = map else { unreachable!() };
        let lookup = |heap: &mut Heap, fuel: &mut u64| heap.get_i64_key(h.bits(), 0, fuel);
        assert_eq!(lookup(&mut heap, &mut 2), Ok(Value::I64(0)));
        assert_eq!(lookup(&mut heap, &mut 2), Err(Trap::OutOfFuel));
        let mut budget = 2003;
        assert_eq!(lookup(&mut heap, &mut budget), Ok(Value::I64(0)));
        assert_eq!(budget, 0);
        assert_eq!(lookup(&mut heap, &mut 2), Err(Trap::OutOfFuel));
        assert_eq!(lookup(&mut heap, &mut 3), Ok(Value::I64(0)));
        let mut generic = 2;
        assert_eq!(heap.map_find(map, Value::I64(0), &mut generic), Ok(Some(0)));
        assert_eq!(generic, 0);
    }

    #[test]
    fn distinct_string_handles_and_hash_collisions_use_content() {
        let ty = map_type(Type::Str);
        let mut heap = Heap::default();
        let mut data = vec![];
        for k in 0..64 {
            data.extend([
                heap.text(&format!("same{k:02}tail")).unwrap(),
                Value::I64(k),
            ]);
        }
        let map = heap.insert_values(ty, &data).unwrap();
        for k in (0..64).rev() {
            let key = heap.text(&format!("same{k:02}tail")).unwrap();
            assert_eq!(heap.map_find(map, key, &mut 10000), Ok(Some(k * 2)));
        }
        let absent = heap.text("sameXXtail").unwrap();
        assert_eq!(heap.map_find(map, absent, &mut 704), Err(Trap::OutOfFuel));
        assert_eq!(heap.map_find(map, absent, &mut 705), Ok(None));
    }
}
