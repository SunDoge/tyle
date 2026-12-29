//! One successful scalar result per VM. A snapshot belongs to one immutable
//! module and one instance with fixed workspace limits. Never cache host calls,
//! trace records, heap references, failures, or untrusted type identities.
use super::*;

pub struct ProviderSnapshot<'m> {
    name: &'m str,
    bindings: usize,
    heap: (u32, usize),
    fuel: u64,
    value: Value,
}
impl<'m> ProviderSnapshot<'m> {
    /// Backend hook after a successful, linked call. Each backend owns its
    /// snapshot privately for the lifetime of the instance.
    pub fn capture(
        module: &'m VerifiedModule,
        rt: &Runtime,
        id: usize,
        fuel: u64,
        value: Value,
    ) -> Option<Self> {
        let f = module.stored_functions().get(id)?;
        let bindings = rt.epoch();
        let heap = rt.heap.revision();
        if bindings == 0
            || heap.1 == usize::MAX
            || !module.streams[id].read_only_provider
            || f.result != value.ty()
        {
            return None;
        }
        Some(Self {
            name: &f.name,
            bindings,
            heap,
            fuel,
            value,
        })
    }
    /// Use the budget of a previously successful invocation as a conservative
    /// upper bound. A lower budget must run normally for exact trap locations.
    #[inline]
    pub fn lookup(&self, rt: &Runtime, name: &str, args: &[Value], fuel: u64) -> Option<Value> {
        (args.is_empty()
            && fuel >= self.fuel
            && self.bindings == rt.epoch()
            && self.heap == rt.heap.revision()
            && self.name == name)
            .then_some(self.value)
    }
}

pub(crate) fn eligible(f: &Function) -> bool {
    if f.params != 0 || !(f.result.is_numeric() || f.result == Type::Bool) {
        return false;
    }
    let mut found = false;
    for i in &f.code {
        match &i.op {
            Op::Native(_, Native::Provider(..), _) => found = true,
            Op::Native(
                _,
                Native::Literal(..)
                | Native::Narrow(_)
                | Native::Length
                | Native::Get
                | Native::TextCases(_),
                _,
            ) => {}
            Op::Select(..)
            | Op::Spawn(..)
            | Op::Fork(..)
            | Op::Yield(_)
            | Op::Exchange(..)
            | Op::Native(..)
            | Op::Call(..) => {
                return false;
            }
            _ => {}
        }
    }
    found
}
