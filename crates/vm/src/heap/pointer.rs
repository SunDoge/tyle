//! Typed host objects. A script sees only a typed, generational slot.
//! For dynamic dispatch bind a sized holder such as Box<dyn Draw + Send + Sync>.
use super::*;
use std::marker::PhantomData;

/// Bind an opaque type to a Rust carrier. While registrations are live,
/// a heap accepts only one carrier and one mode (borrowed, shared or key)
/// for each Tyle type. Conflicting registrations return SignatureMismatch.
pub struct HostPtr<T> {
    ty: Type,
    marker: PhantomData<fn(T) -> T>,
}
impl<T> Copy for HostPtr<T> {}
impl<T> Clone for HostPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> HostPtr<T> {
    pub fn bind(types: &Registry, name: &str) -> Result<Self, Trap> {
        let ty = types.lookup(name).ok_or(Trap::SignatureMismatch)?;
        if !matches!(types.descriptor(ty).map(|d| &d.kind), Some(Kind::Opaque)) {
            return Err(Trap::SignatureMismatch);
        }
        Ok(Self {
            ty,
            marker: PhantomData,
        })
    }

    pub fn ty(self) -> Type {
        self.ty
    }

    /// Register one distinct handle. The host retains ownership of the object.
    pub fn borrow<'a>(self, heap: &mut Heap<'a>, object: &'a T) -> Result<Value, Trap> {
        heap.register_host(Stored::Pointer(self.ty, Some(object)))
    }

    /// Reuse a live registration for this Arc allocation. All aliases revoke together.
    pub fn share(self, heap: &mut Heap, object: std::sync::Arc<T>) -> Result<Value, Trap> {
        heap.register_host(Stored::Shared(self.ty, object))
    }
    /// Clone a shared Arc. Borrowed handles cannot be upgraded to ownership.
    pub fn shared(self, heap: &Heap, value: Value) -> Result<std::sync::Arc<T>, Trap> {
        self.shared_arc(heap, value)?
            .clone()
            .downcast()
            .map_err(|_| Trap::SignatureMismatch)
    }

    /// Borrow a shared receiver without incrementing its Arc count. Unlike
    /// get(), this enforces the shared-only contract of generated methods.
    pub fn shared_ref<'h>(self, heap: &'h Heap<'_>, value: Value) -> Result<&'h T, Trap> {
        self.shared_arc(heap, value)?
            .downcast_ref()
            .ok_or(Trap::SignatureMismatch)
    }

    fn shared_arc<'h>(
        self,
        heap: &'h Heap<'_>,
        value: Value,
    ) -> Result<&'h std::sync::Arc<dyn std::any::Any + Send + Sync>, Trap> {
        if value.ty() != self.ty {
            return Err(Trap::SignatureMismatch);
        }
        match heap.stored(value)? {
            Stored::Shared(_, object) => Ok(object),
            Stored::Pointer(_, Some(_)) | Stored::External(..) => Err(Trap::SignatureMismatch),
            _ => Err(Trap::InvalidHandle),
        }
    }
    /// Access a live borrowed or shared object for the lifetime of this heap borrow.
    pub fn get<'h>(self, heap: &'h Heap<'_>, value: Value) -> Result<&'h T, Trap> {
        if value.ty() != self.ty {
            return Err(Trap::SignatureMismatch);
        }
        match heap.stored(value)? {
            Stored::Shared(_, object) => object.downcast_ref::<T>().ok_or(Trap::SignatureMismatch),
            Stored::Pointer(_, Some(object)) => {
                object.downcast_ref::<T>().ok_or(Trap::SignatureMismatch)
            }
            Stored::External(..) => Err(Trap::SignatureMismatch),
            _ => Err(Trap::InvalidHandle),
        }
    }

    /// Revoke all copies of this handle. The cell is reclaimed by the next unrooted GC.
    pub fn revoke(self, heap: &mut Heap<'_>, value: Value) -> Result<(), Trap> {
        self.get(heap, value)?;
        let Value::Ref(handle) = value else {
            return Err(Trap::InvalidHandle);
        };
        let cell = &mut heap.cells[handle.index() as usize];
        forget(
            &mut heap.host_index,
            cell.data.as_ref().unwrap(),
            handle.index(),
        );
        cell.data = Some(Stored::Pointer(self.ty, None));
        Ok(())
    }

    /// Authorize one import, checking and removing its first (receiver) argument.
    pub fn grant(
        self,
        runtime: &mut Runtime<'_>,
        name: &str,
        params: &[Type],
        result: Type,
        cost: u64,
        mut call: impl FnMut(&T, &Heap<'_>, &[Value]) -> Result<Value, Trap> + Send + Sync + 'static,
    ) {
        let signature = [std::slice::from_ref(&self.ty), params].concat();
        runtime.grant(name, &signature, result, cost, move |heap, args| {
            let (receiver, rest) = args.split_first().ok_or(Trap::SignatureMismatch)?;
            call(self.get(heap, *receiver)?, heap, rest)
        });
    }
}

// The index owns neither roots nor Arcs. The address is only an internal
// lookup key while the corresponding cell holds the allocation alive.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Entry {
    ty: Type,
    key: u64,
    pub(super) index: u32,
}

impl Stored<'_> {
    fn entry(&self, index: u32) -> Option<Entry> {
        let (ty, key) = match self {
            Self::External(t, k) => (*t, *k),
            Self::Shared(t, a) => (*t, std::sync::Arc::as_ptr(a).cast::<()>().addr() as u64),
            Self::Pointer(t, Some(_)) => (*t, 0),
            _ => return None,
        };
        Some(Entry { ty, key, index })
    }

    fn compatible(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::External(..), Self::External(..)) => true,
            (Self::Shared(_, a), Self::Shared(_, b)) => {
                a.as_ref().type_id() == b.as_ref().type_id()
            }
            (Self::Pointer(_, Some(a)), Self::Pointer(_, Some(b))) => {
                (*a).type_id() == (*b).type_id()
            }
            _ => false,
        }
    }
}

pub(super) fn forget(entries: &mut Pool<'_, Entry>, data: &Stored<'_>, index: u32) {
    if !entries.is_empty()
        && let Some(entry) = data.entry(index)
    {
        let pos = entries
            .binary_search(&entry)
            .expect("live host registration");
        entries.remove(pos);
    }
}

impl<'a> Heap<'a> {
    // A nominal type has one carrier and ownership mode while live. Check
    // before allocating, so a duplicate still works at the object limit.
    pub(super) fn register_host(&mut self, data: Stored<'a>) -> Result<Value, Trap> {
        let mut entry = data.entry(0).expect("host registration");
        let ty = entry.ty;
        let check = |existing: &Entry| -> Result<Option<Value>, Trap> {
            let cell = &self.cells[existing.index as usize];
            if !data.compatible(cell.data.as_ref().unwrap()) {
                return Err(Trap::SignatureMismatch);
            }
            Ok(
                (!matches!(data, Stored::Pointer(..)) && existing.key == entry.key).then(|| {
                    Value::Ref(
                        self.owner
                            .handle(existing.index, cell.generation, ty)
                            .unwrap(),
                    )
                }),
            )
        };
        let paged = matches!(self.limits.storage, Storage::Pages(_));
        if paged {
            // Equal types are contiguous. If there is no exact key, one
            // neighbour suffices to check the active carrier and mode.
            let pos = self.host_index.partition_point(|e| e < &entry);
            if let Some(existing) = self
                .host_index
                .get(pos)
                .filter(|e| e.ty == ty)
                .or_else(|| self.host_index[..pos].last().filter(|e| e.ty == ty))
                && let Some(v) = check(existing)?
            {
                return Ok(v);
            }
        } else {
            // Fixed arenas have no spare allocator capacity for a side index.
            for (i, c) in self.cells.iter().enumerate() {
                if let Some(e) = c.data.as_ref().and_then(|d| d.entry(i as u32))
                    && e.ty == ty
                    && let Some(v) = check(&e)?
                {
                    return Ok(v);
                }
            }
        }
        self.prepare_cell()?;
        if paged {
            let available = self.remaining()?;
            reserve_tail(
                &mut self.host_index,
                1,
                self.limits.storage,
                available,
                &mut self.profile,
            )?;
            entry.index = *self.free.last().unwrap();
            let pos = self.host_index.partition_point(|e| e < &entry);
            self.host_index.insert(pos, entry);
        }
        Ok(self.publish(ty, data))
    }
}
