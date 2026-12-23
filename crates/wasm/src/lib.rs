//! Experimental Wasmi backend for immutable, verified Tyle modules.
mod emit;
use tyle_vm::*;
use wasmi::{Caller, Config, Engine, Error, Instance, Linker, Module, Store, Val};

fn offsets(m: &VerifiedModule, id: usize) -> Vec<usize> {
    m.slot_offsets(id).unwrap().iter().map(|x| x * 8).collect()
}
pub struct Program<'m> {
    module: &'m VerifiedModule,
    engine: Engine,
    code: Module,
    types: Vec<Type>,
    slots: usize,
    depth: usize,
    pub bytes: usize,
}
impl<'m> Program<'m> {
    pub fn compile(m: &'m VerifiedModule, slots: usize, depth: usize) -> Result<Self, String> {
        let types = Registry::BUILTINS
            .into_iter()
            .chain(m.registry().declarations())
            .collect::<Vec<_>>();
        let bytes = emit::emit(m, slots, depth, &types)?;
        let mut cfg = Config::default();
        cfg.set_max_recursion_depth(1024);
        let engine = Engine::new(&cfg);
        let code = Module::new(&engine, &bytes).map_err(|e| e.to_string())?;
        Ok(Self {
            module: m,
            engine,
            code,
            types,
            slots,
            depth,
            bytes: bytes.len(),
        })
    }
    pub fn instantiate<'a>(&'a self, runtime: Runtime<'a>) -> Result<WasmVm<'a>, String> {
        runtime.link(self.module).map_err(|e| format!("{e:?}"))?;
        let mut store = Store::new(
            &self.engine,
            State {
                module: self.module,
                types: &self.types,
                refs: vec![],
                cleanups: Cleanups::default(),
                failure: None,
                runtime,
            },
        );
        let mut linker = Linker::new(&self.engine);
        linker
            .func_wrap("tyle", "fail", fail)
            .map_err(|e| e.to_string())?;
        linker
            .func_wrap("tyle", "runtime", native)
            .map_err(|e| e.to_string())?;
        let instance = linker
            .instantiate_and_start(&mut store, &self.code)
            .map_err(|e| e.to_string())?;
        Ok(WasmVm {
            snapshot: None,
            store,
            instance,
            slots: self.slots,
            depth: self.depth,
        })
    }
}

struct State<'a> {
    module: &'a VerifiedModule,
    types: &'a [Type],
    refs: Vec<Value>,
    cleanups: Cleanups,
    failure: Option<Failure>,
    runtime: Runtime<'a>,
}
fn fail(mut caller: Caller<'_, State>, code: i32, id: i32, pc: i32) -> Result<(), Error> {
    use Trap::*;
    let trap = match code {
        1 => OutOfFuel,
        2 => Overflow,
        3 => DivisionByZero,
        4 => InvalidVariant,
        5 => StackLimit,
        _ => SlotLimit,
    };
    Err(caller.data_mut().failure(trap, id, pc))
}
fn native(
    mut caller: Caller<'_, State>,
    id: i32,
    pc: i32,
    base: i32,
    balance: i64,
) -> Result<i64, Error> {
    let mem = caller.get_export("memory").unwrap().into_memory().unwrap();
    let (data, state) = mem.data_and_store_mut(&mut caller);
    let mut fuel = balance as u64;
    state
        .invoke(data, id as usize, pc as usize, base as usize, &mut fuel)
        .map_err(|e| state.failure(e, id, pc))?;
    Ok(fuel as i64)
}
fn word(data: &[u8], offset: usize) -> i64 {
    i64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}
impl State<'_> {
    fn failure(&mut self, trap: Trap, id: i32, pc: i32) -> Error {
        self.failure = Some(Failure {
            trap,
            span: self.module.functions()[id as usize].code[pc as usize].span,
        });
        Error::new("Tyle trap")
    }
    fn write(&mut self, data: &mut [u8], mut offset: usize, v: Value) -> Result<(), Trap> {
        let ty = self.module.registry();
        if ty.inline(v.ty()) {
            let fields = self.runtime.heap.values(v)?.to_vec();
            for x in fields {
                self.write(data, offset, x)?;
                offset += 8
            }
            return Ok(());
        }
        let n = match v {
            Value::Bool(b) => i64::from(b),
            Value::Type(t) => self
                .types
                .iter()
                .position(|x| *x == t)
                .ok_or(Trap::SignatureMismatch)? as i64,
            Value::Ref(_) => {
                if let Some(i) = self.refs.iter().position(|a| *a == v) {
                    i as i64
                } else {
                    self.refs.push(v);
                    (self.refs.len() - 1) as i64
                }
            }
            n => n.number_bits().ok_or(Trap::SignatureMismatch)? as i64,
        };
        data[offset..offset + 8].copy_from_slice(&n.to_le_bytes());
        Ok(())
    }
    fn read(&mut self, data: &[u8], offset: usize, t: Type) -> Result<Value, Trap> {
        let types = self.module.registry();
        let scalar = |at: usize, ty: Type| {
            let n = word(data, offset + at * 8);
            Ok(match ty {
                t if t.is_numeric() => t
                    .number_from_bits(n as u64)
                    .ok_or(Trap::SignatureMismatch)?,
                Type::Bool => Value::Bool(n != 0),
                Type::Type => {
                    Value::Type(*self.types.get(n as usize).ok_or(Trap::SignatureMismatch)?)
                }
                _ => *self.refs.get(n as usize).ok_or(Trap::InvalidHandle)?,
            })
        };
        if types.inline(t) {
            self.runtime.import_inline(types, t, scalar)
        } else {
            scalar(0, t)
        }
    }
    fn invoke(
        &mut self,
        data: &mut [u8],
        id: usize,
        pc: usize,
        base: usize,
        fuel: &mut u64,
    ) -> Result<(), Trap> {
        let f = &self.module.functions()[id];
        let offsets = offsets(self.module, id);
        let at = |r: Reg| base + offsets[r];
        let (d, v) = match &f.code[pc].op {
            // The emitted caller already paid for the inline result slots.
            // Copy a private record directly into Wasm memory, without
            // allocating or charging a second detached snapshot.
            Op::Native(d, Native::RefGet, regs) if self.module.registry().inline(f.regs[*d]) => {
                let cell = self.read(data, at(regs[0]), f.regs[regs[0]])?;
                let types = self.module.registry();
                self.runtime.heap.validate(types, cell)?;
                *fuel = fuel.checked_sub(2).ok_or(Trap::OutOfFuel)?;
                let payload = match self.runtime.heap.values(cell)? {
                    &[value] if value.ty() == f.regs[*d] => value,
                    _ => self.runtime.heap.read_ref(types, cell, fuel)?,
                };
                (*d, payload)
            }
            Op::Native(d, n, regs) => {
                let args = regs
                    .iter()
                    .map(|&r| self.read(data, at(r), f.regs[r]))
                    .collect::<Result<Vec<_>, _>>()?;
                (
                    *d,
                    self.runtime.invoke_scoped(
                        self.module.registry(),
                        n,
                        &args,
                        fuel,
                        (&mut self.cleanups, base),
                    )?,
                )
            }
            Op::Binary(d, b, l, r) => {
                let x = self.read(data, at(*l), f.regs[*l])?;
                let y = self.read(data, at(*r), f.regs[*r])?;
                *fuel = fuel
                    .checked_sub(self.runtime.heap.as_bytes(x)?.len().saturating_sub(1) as u64)
                    .ok_or(Trap::OutOfFuel)?;
                (
                    *d,
                    Value::Bool(self.runtime.heap.equal(x, y)? == matches!(b, Bin::Eq)),
                )
            }
            _ => return Err(Trap::HostError),
        };
        self.write(data, at(d), v)
    }
}
pub struct WasmVm<'a> {
    snapshot: Option<ProviderSnapshot<'a>>,
    store: Store<State<'a>>,
    instance: Instance,
    slots: usize,
    depth: usize,
}
impl<'a> WasmVm<'a> {
    pub fn runtime(&mut self) -> &mut Runtime<'a> {
        &mut self.store.data_mut().runtime
    }
    pub fn call(&mut self, name: &str, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        if let Some(cache) = &self.snapshot
            && let Some(v) = cache.lookup(&self.store.data().runtime, name, args, fuel)
        {
            return Ok(v);
        }
        self.store
            .data()
            .runtime
            .check_links(self.store.data().module)?;
        let checkpoint = self.runtime().checkpoint();
        let mut result = self.execute(name, args, fuel);
        let state = self.store.data_mut();
        if state
            .cleanups
            .unwind(&mut state.runtime, state.module.registry())
            && result.is_ok()
        {
            result = Err(Failure {
                trap: Trap::InvalidHandle,
                span: Span::default(),
            });
        }
        if result.is_err() {
            self.runtime().rollback(checkpoint)
        }
        self.store.data_mut().refs.clear();
        result
    }
    fn execute(&mut self, name: &str, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        let err = |trap| Failure {
            trap,
            span: Span::default(),
        };
        let m = self.store.data().module;
        let id = m
            .functions()
            .iter()
            .position(|f| &*f.name == name)
            .ok_or(err(Trap::UnknownFunction))?;
        let f = &m.functions()[id];
        if f.params != args.len() || args.iter().zip(&f.regs).any(|(v, &t)| v.ty() != t) {
            return Err(err(Trap::SignatureMismatch));
        }
        if self.depth == 0 {
            return Err(err(Trap::StackLimit));
        }
        if self.slots < m.frame_size(id).unwrap() {
            return Err(err(Trap::SlotLimit));
        }
        let mem = self.instance.get_memory(&self.store, "memory").unwrap();
        let (data, state) = mem.data_and_store_mut(&mut self.store);
        state.failure = None;
        for (&v, offset) in args.iter().zip(offsets(m, id)) {
            state.runtime.heap.validate(m.registry(), v).map_err(err)?;
            state.write(data, offset, v).map_err(err)?;
        }
        self.instance
            .get_global(&self.store, "fuel")
            .unwrap()
            .set(&mut self.store, Val::I64(fuel as i64))
            .map_err(|_| err(Trap::HostError))?;
        let entry = self
            .instance
            .get_typed_func::<(i32, i32), i32>(&self.store, &format!("fn{id}"))
            .unwrap();
        let result = entry.call(&mut self.store, (0, 1)).map_err(|_| {
            self.store
                .data_mut()
                .failure
                .take()
                .unwrap_or(err(Trap::HostError))
        })?;
        let (data, state) = mem.data_and_store_mut(&mut self.store);
        let value = state
            .read(data, result as usize, f.result)
            .map_err(|trap| {
                let pc = self
                    .instance
                    .get_global(&self.store, "return_pc")
                    .unwrap()
                    .get(&self.store)
                    .i32()
                    .unwrap();
                Failure {
                    trap,
                    span: f.code[pc as usize].span,
                }
            })?;
        if let Some(snapshot) =
            ProviderSnapshot::capture(m, &self.store.data().runtime, id, fuel, value)
        {
            self.snapshot = Some(snapshot);
        }
        Ok(value)
    }
}
