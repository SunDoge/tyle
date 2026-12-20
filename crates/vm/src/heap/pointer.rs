//! Borrowed host objects. A script sees only a typed, generational slot.
//! For dynamic dispatch bind a sized holder such as Box<dyn Draw + Send + Sync>.
use super::*;
use std::marker::PhantomData;

/// Couples a module-local ptr type to the Rust type checked at each access.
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
        if !matches!(types.descriptor(ty).map(|d| &d.kind), Some(Kind::Ptr(_))) {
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
        heap.prepare_cell()?;
        Ok(heap.publish(self.ty, Stored::Pointer(Some(object))))
    }

    pub fn share(self, heap: &mut Heap, object: std::sync::Arc<T>) -> Result<Value, Trap> {
        heap.prepare_cell()?;
        Ok(heap.publish(self.ty, Stored::Shared(object)))
    }
    pub fn shared(self, heap: &Heap, value: Value) -> Result<std::sync::Arc<T>, Trap> {
        if value.ty() != self.ty {
            return Err(Trap::SignatureMismatch);
        }
        match heap.stored(value)? {
            Stored::Shared(object) => object
                .clone()
                .downcast()
                .map_err(|_| Trap::SignatureMismatch),
            _ => Err(Trap::InvalidHandle),
        }
    }
    pub fn get<'h>(self, heap: &'h Heap<'_>, value: Value) -> Result<&'h T, Trap> {
        if value.ty() != self.ty {
            return Err(Trap::SignatureMismatch);
        }
        match heap.stored(value)? {
            Stored::Shared(object) => object.downcast_ref::<T>().ok_or(Trap::SignatureMismatch),
            Stored::Pointer(Some(object)) => {
                object.downcast_ref::<T>().ok_or(Trap::SignatureMismatch)
            }
            _ => Err(Trap::InvalidHandle),
        }
    }

    /// Revoke all copies of this handle. The cell is reclaimed by the next unrooted GC.
    pub fn revoke(self, heap: &mut Heap<'_>, value: Value) -> Result<(), Trap> {
        self.get(heap, value)?;
        let Value::Ref(handle) = value else {
            return Err(Trap::InvalidHandle);
        };
        heap.cells[handle.index() as usize].data = Some(Stored::Pointer(None));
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
