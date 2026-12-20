//! Scoped handle registry. Keys carry no graph fields or payloads. The VM
//! traces each registered Cell<T>, including its current script value.
use super::*;
use crate::vm::HostPtr;
use std::collections::BTreeMap;
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Key(i64, Option<Arc<AtomicBool>>);
impl Drop for Key {
    fn drop(&mut self) {
        if let Some(flag) = &self.1 {
            flag.store(true, Ordering::Release);
        }
    }
}
struct Entry {
    owner: Option<Weak<Key>>,
    value: Persistent<Value>,
}

#[derive(Default)]
pub(super) struct Pool {
    slots: BTreeMap<i64, Entry>,
    limit: usize,
    next: i64,
    checkpoint: i64,
    removed: BTreeMap<i64, Entry>,
    dirty: Arc<AtomicBool>,
    dead: Vec<i64>,
}
impl Pool {
    pub fn finish(&mut self, success: bool) {
        if success {
            self.removed.clear();
        } else {
            drop(self.slots.split_off(&self.checkpoint));
            self.slots.append(&mut self.removed);
            self.dirty.store(true, Ordering::Release);
        }
        self.checkpoint = self.next;
    }
    fn at(&self, id: i64) -> Result<Value, Trap> {
        self.slots
            .get(&id)
            .map(|x| *x.value)
            .ok_or(Trap::InvalidHandle)
    }
    fn allocate(
        &mut self,
        h: &mut Heap,
        ptr: HostPtr<Key>,
        pin: bool,
        v: Value,
    ) -> Result<Value, Trap> {
        if !self.slots.contains_key(&0) {
            return Err(Trap::InvalidHandle);
        }
        if self.slots.len() > self.limit {
            return Err(Trap::HeapLimit);
        }
        let id = self.next;
        self.next = id.checked_add(1).ok_or(Trap::HeapLimit)?;
        let key = Arc::new(Key(id, (!pin).then(|| self.dirty.clone())));
        let owner = (!pin).then(|| Arc::downgrade(&key));
        let value = h.persist(v)?;
        let token = ptr.share(h, key)?;
        self.slots.insert(id, Entry { owner, value });
        Ok(token)
    }
    fn dead(&mut self) -> Value {
        // Sweeping unrelated objects cannot invalidate a registered key.
        if self.dirty.swap(false, Ordering::AcqRel) {
            self.dead = self
                .slots
                .iter()
                .filter_map(|(&id, r)| {
                    r.owner
                        .as_ref()
                        .is_some_and(|w| w.strong_count() == 0)
                        .then_some(id)
                })
                .collect();
        }
        Value::I64(self.dead.pop().unwrap_or(0))
    }
}

type Op = dyn Fn(&mut Pool, &mut Heap, &[Value]) -> Result<Value, Trap> + Send + Sync;
pub(super) fn bind(vm: &mut Vm, limit: usize) -> Result<Arc<Mutex<Pool>>, Trap> {
    use Type::{Bool, I64};
    let types = vm.module().registry();
    let context = types.lookup("RxContext").ok_or(Trap::SignatureMismatch)?;
    let cell = types
        .lookup("Cell<RxRecord>")
        .ok_or(Trap::SignatureMismatch)?;
    let key = HostPtr::<Key>::bind(types, "RxNode")?;
    let pin = HostPtr::<Key>::bind(types, "RxEffect")?;
    let pool = Arc::new(Mutex::new(Pool {
        limit,
        next: 1,
        ..Pool::default()
    }));
    let mut bind = |name: &str, params: &[Type], out: Type, op: Box<Op>| {
        let shared = pool.clone();
        vm.runtime.grant(name, params, out, 2, move |h, a| {
            let mut table = shared.lock().map_err(|_| Trap::HostError)?;
            op(&mut table, h, a)
        });
    };
    bind(
        "poolReady",
        &[],
        Bool,
        Box::new(|t, _, _| Ok(Value::Bool(t.slots.contains_key(&0)))),
    );
    bind(
        "poolInit",
        &[context],
        Bool,
        Box::new(|t, h, a| {
            if t.slots.contains_key(&0) {
                return Err(Trap::InvalidHandle);
            }
            t.slots.insert(
                0,
                Entry {
                    owner: None,
                    value: h.persist(a[0])?,
                },
            );
            Ok(Value::Bool(true))
        }),
    );
    bind("poolLocal", &[], context, Box::new(|t, _, _| t.at(0)));
    bind(
        "poolBind",
        &[cell],
        key.ty(),
        Box::new(move |t, h, a| t.allocate(h, key, false, a[0])),
    );
    bind(
        "poolPin",
        &[cell],
        pin.ty(),
        Box::new(move |t, h, a| t.allocate(h, pin, true, a[0])),
    );
    bind(
        "poolId",
        &[key.ty()],
        I64,
        Box::new(move |t, h, a| {
            let id = key.get(h, a[0])?.0;
            t.at(id)?;
            Ok(Value::I64(id))
        }),
    );
    bind(
        "poolPinnedId",
        &[pin.ty()],
        I64,
        Box::new(move |t, h, a| {
            let id = pin.get(h, a[0])?.0;
            Ok(Value::I64(if t.slots.contains_key(&id) { id } else { 0 }))
        }),
    );
    bind(
        "poolAt",
        &[I64],
        cell,
        Box::new(|t, _, a| match a[0] {
            Value::I64(id) if id > 0 => t.at(id),
            _ => Err(Trap::InvalidHandle),
        }),
    );
    bind(
        "poolRelease",
        &[I64],
        Bool,
        Box::new(|t, _, a| {
            let Value::I64(id) = a[0] else {
                return Err(Trap::SignatureMismatch);
            };
            if id == 0 {
                return Err(Trap::InvalidHandle);
            }
            let entry = t.slots.remove(&id).ok_or(Trap::InvalidHandle)?;
            if id < t.checkpoint {
                t.removed.insert(id, entry);
            }
            Ok(Value::Bool(true))
        }),
    );
    bind("poolDead", &[], I64, Box::new(|t, _, _| Ok(t.dead())));
    bind(
        "poolLimit",
        &[],
        I64,
        Box::new(|t, _, _| Ok(Value::I64(t.limit as i64))),
    );
    bind(
        "poolFail",
        &[I64],
        Bool,
        Box::new(|_, _, a| {
            Err(match a[0] {
                Value::I64(1) => Trap::PermissionDenied,
                Value::I64(3) => Trap::HeapLimit,
                Value::I64(4) => Trap::SignatureMismatch,
                _ => Trap::HostError,
            })
        }),
    );
    Ok(pool)
}
