//! Host-owned roots. Registration is explicit and may allocate host metadata.
//! Collection never has to allocate a list of live roots.
use super::*;
use std::sync::Arc;

/// The single VM value keeping this host wrapper alive across collections.
pub trait RootValue {
    fn root_value(&self) -> Value;
}
impl RootValue for Value {
    fn root_value(&self) -> Value {
        *self
    }
}

#[derive(Clone, Debug)]
pub struct Persistent<T> {
    value: T,
    root: Arc<Value>,
}
impl<T> std::ops::Deref for Persistent<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}
impl<T> Persistent<T> {
    pub fn downgrade(&self) -> WeakValue {
        WeakValue(*self.root)
    }
}

/// Non-owning, generational reference. It can still be read after the last
/// guard drops if some other root keeps the object alive.
#[derive(Clone, Copy, Debug)]
pub struct WeakValue(Value);
impl WeakValue {
    pub fn get(self, vm: &Vm) -> Option<Value> {
        vm.runtime
            .heap
            .validate(vm.module().registry(), self.0)
            .ok()?;
        Some(self.0)
    }
}
impl Heap<'_> {
    /// For host callbacks that retain a script value after the import returns.
    pub fn persist<T: RootValue>(&mut self, value: T) -> Result<Persistent<T>, Trap> {
        let v = value.root_value();
        if matches!(v, Value::Ref(_)) {
            self.get(v)?;
        }
        // Prune on growth or quota pressure instead of rescanning all live
        // registrations on every insertion. No allocation during collection.
        if self.roots.len() == self.roots.capacity() || self.roots.len() >= self.limits.objects {
            self.roots.retain(|(_, w)| w.strong_count() > 0);
        }
        if self.roots.len() >= self.limits.objects {
            return Err(Trap::HeapLimit);
        }
        self.roots.try_reserve(1).map_err(|_| Trap::OutOfMemory)?;
        let root = Arc::new(v);
        // Handle indices survive payload compaction. Non-heap values retain
        // their quota slot, but need no protection in a sweep window.
        let index = match v {
            Value::Ref(h) if h.generation() != 0 => h.index(),
            _ => u32::MAX,
        };
        let at = self.roots.partition_point(|&(i, _)| i <= index);
        self.roots.insert(at, (index, Arc::downgrade(&root)));
        Ok(Persistent { value, root })
    }
}
impl Vm<'_, '_> {
    pub fn persist<T: RootValue>(&mut self, value: T) -> Result<Persistent<T>, Trap> {
        self.runtime
            .heap
            .validate(self.module().registry(), value.root_value())?;
        self.runtime.heap.persist(value)
    }
}
