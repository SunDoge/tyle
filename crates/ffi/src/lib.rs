//! C ABI. Safety contracts are shared with include/tyle.h.
//! Raw pointers never enter the compiler, verifier or interpreter.
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::Arc,
};
use tyle_vm::*;
mod task;
mod values;
use values::{Arena, Tags};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CValue {
    tag: u32,
    bits: u64,
    data: *const u8,
    len: usize,
}
#[repr(C)]
pub struct CError {
    start: usize,
    end: usize,
    message: [u8; 256],
}
type Callback = unsafe extern "C" fn(u64, *const CValue, usize, *mut CValue) -> i32;
#[derive(Clone, Copy)]
enum Handler {
    Sync(Callback),
    Suspend(task::Start, Option<task::Cancel>),
}
struct Grant {
    name: String,
    params: Vec<Type>,
    result: Type,
    cost: u64,
    handler: Handler,
    user: u64,
}
pub struct Tyle {
    module: Arc<VerifiedModule>,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
    limits: Limits,
    grants: Vec<Grant>,
    tags: Arc<Tags>,
    output: Arena,
    active: Option<task::Session>,
}
struct Error(i32, Span, String);
fn invalid(message: &str) -> Error {
    Error(3, Span::default(), message.into())
}
impl From<Trap> for Error {
    fn from(t: Trap) -> Self {
        Self(2, Span::default(), format!("{t:?}"))
    }
}
unsafe fn boundary(error: *mut CError, run: impl FnOnce() -> Result<(), Error>) -> i32 {
    let Error(status, span, text) = match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Ok(())) => return 0,
        Ok(Err(e)) => e,
        Err(_) => Error(4, Span::default(), "Rust panic".into()),
    };
    if !error.is_null() {
        let mut message = [0; 256];
        let n = text.floor_char_boundary(text.len().min(255));
        message[..n].copy_from_slice(&text.as_bytes()[..n]);
        unsafe {
            error.write(CError {
                start: span.start,
                end: span.end,
                message,
            })
        };
    }
    status
}

// SAFETY: caller supplies a live, aligned input buffer for the read lifetime.
unsafe fn input<'a, T>(p: *const T, n: usize) -> Result<&'a [T], Error> {
    if n == 0 {
        return Ok(&[]);
    }
    if p.is_null() || n > isize::MAX as usize / size_of::<T>() {
        return Err(invalid("invalid buffer"));
    }
    Ok(unsafe { std::slice::from_raw_parts(p, n) })
}
unsafe fn identifier<'a>(p: *const u8, n: usize) -> Result<&'a str, Error> {
    if n == 0 || n > tyle_compiler::MAX_BYTES {
        return Err(invalid("invalid name length"));
    }
    std::str::from_utf8(unsafe { input(p, n)? }).map_err(|_| invalid("invalid name"))
}

const TAGS: [Type; 15] = [
    Type::Bool,
    Type::I64,
    Type::F64,
    Type::Str,
    Type::Bytes,
    Type::Type,
    Type::I8,
    Type::I16,
    Type::I32,
    Type::U8,
    Type::U16,
    Type::U32,
    Type::U64,
    Type::F32,
    Type::Atom,
];
fn ty(types: &Registry, tag: u32) -> Result<Type, Trap> {
    if tag == 0 {
        types.lookup("void")
    } else {
        TAGS.get(tag as usize - 1).copied()
    }
    .ok_or(Trap::SignatureMismatch)
}
fn tag(types: &Registry, t: Type) -> Result<u32, Trap> {
    if types.lookup("void") == Some(t) {
        return Ok(0);
    }
    TAGS.iter()
        .position(|&v| v == t)
        .map(|i| i as u32 + 1)
        .ok_or(Trap::SignatureMismatch)
}

impl CValue {
    // SAFETY: str/bytes data must remain readable until copied.
    unsafe fn decode_scalar(self, types: &Registry, heap: &mut Heap) -> Result<Value, Trap> {
        let b = self.bits;
        let t = ty(types, self.tag)?;
        Ok(match t {
            Type::Bool if b <= 1 => Value::Bool(b != 0),
            Type::I64 => Value::I64(b as i64),
            Type::F64 => Value::F64(f64::from_bits(b)),
            Type::F32 => Value::F32(f32::from_bits(b as u32)),
            Type::I8 => Value::I8(b as i8),
            Type::I16 => Value::I16(b as i16),
            Type::I32 => Value::I32(b as i32),
            Type::U8 => Value::U8(b as u8),
            Type::U16 => Value::U16(b as u16),
            Type::U32 => Value::U32(b as u32),
            Type::U64 => Value::U64(b),
            Type::Named(_) => heap.pack(types, t, 0, &[])?,
            Type::Bytes | Type::Str | Type::Atom => {
                let bytes =
                    unsafe { input(self.data, self.len) }.map_err(|_| Trap::InvalidHandle)?;
                if t == Type::Bytes {
                    heap.bytes(bytes)?
                } else {
                    let text = std::str::from_utf8(bytes).map_err(|_| Trap::Decode)?;
                    if t == Type::Atom {
                        heap.atom(text)?
                    } else {
                        heap.text(text)?
                    }
                }
            }
            _ => return Err(Trap::SignatureMismatch),
        })
    }
    fn encode_scalar(types: &Registry, v: Value) -> Result<Self, Trap> {
        let mut out = Self {
            tag: tag(types, v.ty())?,
            ..Self::default()
        };
        out.bits = match v {
            Value::Bool(b) => b as u64,
            Value::I64(x) => x as u64,
            Value::I32(x) => x as u32 as u64,
            Value::I16(x) => x as u16 as u64,
            Value::I8(x) => x as u8 as u64,
            Value::U8(x) => x as u64,
            Value::U16(x) => x as u64,
            Value::U32(x) => x as u64,
            Value::U64(x) => x,
            Value::F32(x) => x.to_bits() as u64,
            Value::F64(x) => x.to_bits(),
            Value::Type(t) => tag(types, t)? as u64,
            Value::Ref(_) if out.tag == 0 => 0,
            Value::Ref(_) => return Err(Trap::SignatureMismatch),
        };
        Ok(out)
    }
}

impl Grant {
    fn install(
        &self,
        runtime: &mut Runtime,
        module: Arc<VerifiedModule>,
        tags: Arc<Tags>,
        pending: Option<task::Pending>,
    ) {
        let user = self.user;
        let result = self.result;
        let callback = match self.handler {
            Handler::Sync(callback) => callback,
            Handler::Suspend(start, cancel) => {
                runtime.grant_suspend(
                    &self.name,
                    &self.params,
                    result,
                    self.cost,
                    move |heap, args, id| {
                        let pending = pending.as_ref().ok_or(Trap::WouldBlock)?;
                        let mut arena = Arena::default();
                        let mut buffer = [CValue::default(); 128];
                        for (slot, &v) in buffer.iter_mut().zip(args) {
                            *slot = arena.encode(&tags, module.registry(), heap, v, 0)?;
                        }
                        // SAFETY: the grant contract keeps the callbacks valid.
                        if unsafe { start(user, id.get(), buffer.as_ptr(), args.len()) } != 0 {
                            return Err(Trap::HostError);
                        }
                        pending.add(id, result, cancel, user);
                        Ok(HostResult::Pending)
                    },
                );
                return;
            }
        };
        runtime.grant(
            &self.name,
            &self.params,
            self.result,
            self.cost,
            move |heap, args| {
                let types = module.registry();
                let mut arena = Arena::default();
                let mut buffer = [CValue::default(); 128];
                for (slot, &v) in buffer.iter_mut().zip(args) {
                    *slot = arena.encode(&tags, types, heap, v, 0)?;
                }
                let mut out = CValue::default();
                // SAFETY: grant contract. The heap and buffer stay live through
                // callback return. The host must keep result data alive for decode.
                if unsafe { callback(user, buffer.as_ptr(), args.len(), &mut out) } != 0 {
                    return Err(Trap::HostError);
                }
                // The callback can return one of its borrowed arguments. Leave
                // its owner untouched while validating the returned tree.
                unsafe { Arena::default().decode(&tags, types, heap, out, result, 0) }
            },
        );
    }
}

fn workspace<T: Default>(count: usize) -> Result<Vec<T>, Error> {
    if count > (64 << 20) / size_of::<T>() {
        return Err(invalid("workspace exceeds 64 MiB"));
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(count)
        .map_err(|_| Trap::OutOfMemory)?;
    buf.resize_with(count, T::default);
    Ok(buf)
}

/// # Safety
/// Provide readable source and exclusive writable output pointers as in tyle.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_compile(
    source: *const u8,
    len: usize,
    depth: usize,
    heap_bytes: usize,
    out: *mut *mut Tyle,
    error: *mut CError,
) -> i32 {
    unsafe {
        boundary(error, || {
            if out.is_null() {
                return Err(invalid("null output"));
            }
            out.write(ptr::null_mut());
            if depth == 0 || heap_bytes > 64 << 20 {
                return Err(invalid("invalid workspace limits"));
            }
            let module = tyle_compiler::compile(input(source, len)?)
                .map_err(|d| Error(1, d.span, format!("{} {}", d.code, d.message)))?;
            let slots = workspace(module.slots_for_depth(depth).ok_or(Trap::SlotLimit)?)?;
            let frames = workspace(depth)?;
            out.write(Box::into_raw(Box::new(Tyle {
                module: Arc::new(module),
                slots,
                frames,
                limits: Limits {
                    bytes: heap_bytes,
                    ..Limits::default()
                },
                grants: vec![],
                tags: Arc::default(),
                output: Arena::default(),
                active: None,
            })));
            Ok(())
        })
    }
}

/// # Safety
/// Handle must be null or uniquely owned, live and returned by tyle_compile.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_free(vm: *mut Tyle) {
    if !vm.is_null() {
        unsafe { drop(Box::from_raw(vm)) }
    }
}

/// # Safety
/// Exclusive handle and valid buffers. Callback must respect the lifetime,
/// initialization and non-reentrancy contract in tyle.h for all future calls.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_grant(
    vm: *mut Tyle,
    name: *const u8,
    len: usize,
    params: *const u32,
    count: usize,
    result: u32,
    cost: u64,
    callback: Option<Callback>,
    user: u64,
    error: *mut CError,
) -> i32 {
    unsafe {
        boundary(error, || {
            let vm = vm.as_mut().ok_or_else(|| invalid("null handle"))?;
            check_count(count)?;
            vm.grant(
                identifier(name, len)?,
                input(params, count)?,
                result,
                cost,
                Handler::Sync(callback.ok_or_else(|| invalid("null callback"))?),
                user,
            )?;
            Ok(())
        })
    }
}

/// # Safety
/// Exclusive live handle. All inputs including embedded buffers must be
/// readable and disjoint from the handle and writable outputs. See tyle.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_call(
    vm: *mut Tyle,
    name: *const u8,
    len: usize,
    args: *const CValue,
    count: usize,
    fuel: u64,
    out: *mut CValue,
    error: *mut CError,
) -> i32 {
    unsafe {
        boundary(error, || {
            if out.is_null() {
                return Err(invalid("null output"));
            }
            out.write(CValue::default());
            let vm = vm.as_mut().ok_or_else(|| invalid("null handle"))?;
            let name = identifier(name, len)?;
            let (runtime, values) = vm.prepare(name, args, count, None)?;
            let module = &vm.module;
            let types = module.registry();
            let mut machine = Vm::with_runtime(module, &mut vm.slots, &mut vm.frames, runtime);
            let v = machine
                .call(name, &values, fuel)
                .map_err(|e| Error(2, e.span, format!("{:?}", e.trap)))?;
            let result = vm
                .output
                .encode(&vm.tags, types, &machine.runtime.heap, v, 0)?;
            out.write(result);
            Ok(())
        })
    }
}

/// Register one module-local aggregate name for C input and output.
///
/// # Safety
/// Provide an exclusive live handle, readable name, and disjoint outputs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_type(
    vm: *mut Tyle,
    name: *const u8,
    len: usize,
    out: *mut u32,
    error: *mut CError,
) -> i32 {
    unsafe {
        boundary(error, || {
            let vm = vm.as_mut().ok_or_else(|| invalid("null handle"))?;
            if out.is_null() {
                return Err(invalid("null output"));
            }
            vm.idle()?;
            let name = identifier(name, len)?;
            let id = Arc::make_mut(&mut vm.tags).register(vm.module.registry(), name)?;
            out.write(id);
            Ok(())
        })
    }
}

fn check_count(count: usize) -> Result<(), Error> {
    if count > 128 {
        Err(invalid("too many callback arguments"))
    } else {
        Ok(())
    }
}
impl Tyle {
    fn idle(&self) -> Result<(), Error> {
        if self.active.is_some() {
            Err(invalid("invocation active"))
        } else {
            Ok(())
        }
    }
    fn grant(
        &mut self,
        name: &str,
        params: &[u32],
        result: u32,
        cost: u64,
        handler: Handler,
        user: u64,
    ) -> Result<(), Error> {
        self.idle()?;

        let types = self.module.registry();
        let grant = Grant {
            name: name.into(),
            params: params
                .iter()
                .map(|&t| self.tags.ty(types, t))
                .collect::<Result<_, _>>()?,
            result: self.tags.ty(types, result)?,
            cost,
            handler,
            user,
        };
        if let Some(old) = self.grants.iter_mut().find(|g| g.name == name) {
            *old = grant
        } else {
            self.grants.push(grant)
        }

        Ok(())
    }
    unsafe fn prepare(
        &mut self,
        name: &str,
        args: *const CValue,
        count: usize,
        pending: Option<task::Pending>,
    ) -> Result<(Runtime<'static>, Vec<Value>), Error> {
        self.idle()?;
        let module = &self.module;
        let f = module.function(name).ok_or(Trap::UnknownFunction)?;
        if !module.registry().is_public(name) {
            return Err(Trap::PermissionDenied.into());
        }
        if count != f.params {
            return Err(Trap::SignatureMismatch.into());
        }
        let types = module.registry();
        self.tags.tag(types, f.result)?;
        self.output = Arena::default();
        let mut runtime = Runtime::new(self.limits);
        for g in &self.grants {
            g.install(
                &mut runtime,
                module.clone(),
                self.tags.clone(),
                pending.clone(),
            )
        }
        let mut arena = Arena::default();
        let values = unsafe { input(args, count)? }
            .iter()
            .zip(&f.regs[..count])
            .map(|(v, &expected)| unsafe {
                arena.decode(&self.tags, types, &mut runtime.heap, *v, expected, 0)
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok((runtime, values))
    }
}
