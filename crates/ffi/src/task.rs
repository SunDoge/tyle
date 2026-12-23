//! Poll exactly one host command at a time. The pinned future owns the module,
//! register buffers and VM so a suspended Task never borrows a C stack frame.
use super::*;
use std::{
    cell::Cell,
    future::{Future, poll_fn},
    pin::Pin,
    rc::Rc,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

pub(super) type Start = unsafe extern "C" fn(u64, usize, *const CValue, usize) -> i32;
pub(super) type Cancel = unsafe extern "C" fn(u64, usize);
const YIELDED: i32 = 5;
const WAITING: i32 = 6;
const PAUSED: i32 = 7;
const LIMITS: MessageLimits = MessageLimits {
    nodes: 65536,
    bytes: 64 << 20,
};

struct Request {
    id: RequestId,
    result: Type,
    cancel: Option<Cancel>,
    user: u64,
}
impl Request {
    fn cancel(self) {
        if let Some(cancel) = self.cancel {
            // SAFETY: the host keeps this grant valid through teardown.
            unsafe { cancel(self.user, self.id.get()) }
        }
    }
}
#[derive(Default, Clone)]
pub(super) struct Pending(Arc<Mutex<Vec<Request>>>);
impl Pending {
    pub fn add(&self, id: RequestId, result: Type, cancel: Option<Cancel>, user: u64) {
        self.0.lock().unwrap().push(Request {
            id,
            result,
            cancel,
            user,
        });
    }
    fn take(&self, token: usize) -> Result<Request, Error> {
        let mut list = self.0.lock().unwrap();
        let i = list
            .iter()
            .position(|r| r.id.get() == token)
            .ok_or_else(|| invalid("stale request"))?;
        Ok(list.swap_remove(i))
    }
    fn reconcile(&self, task: Option<&Task<'_, '_, '_>>) {
        // select may abandon several requests at one instruction. Release
        // the lock before notifying the event loop.
        loop {
            let mut list = self.0.lock().unwrap();
            let Some(i) = list
                .iter()
                .position(|r| !task.is_some_and(|t| t.pending().any(|id| id == r.id)))
            else {
                break;
            };
            let r = list.swap_remove(i);
            drop(list);
            r.cancel();
        }
    }
}

enum Command {
    Resume(u64),
    Complete(RequestId, Result<MessagePayload, Trap>),
    Cancel,
}
#[derive(Default)]
struct Port {
    command: Cell<Option<Command>>,
    value: Cell<(i32, CValue, Arena)>,
}
type Buffers = (Vec<Slot>, Vec<Frame>);
type Driver = Pin<Box<dyn Future<Output = (Buffers, Result<(), Error>)>>>;
pub(super) struct Session {
    driver: Driver,
    pending: Pending,
    port: Rc<Port>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.pending.reconcile(None);
    }
}

impl From<Failure> for Error {
    fn from(f: Failure) -> Self {
        Error(2, f.span, format!("{:?}", f.trap))
    }
}

impl Tyle {
    fn drive(&mut self, command: Command) -> Result<(i32, CValue), Error> {
        let session = self
            .active
            .as_mut()
            .ok_or_else(|| invalid("no invocation"))?;
        session.port.command.set(Some(command));
        let ready = session
            .driver
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        let (status, value, arena) = session.port.value.take();
        self.output = arena;
        if let Poll::Ready(((slots, frames), result)) = ready {
            self.slots = slots;
            self.frames = frames;
            self.active = None;
            result?;
        }
        Ok((status, value))
    }
}

/// # Safety
/// The host must keep both callbacks and the user context valid until the
/// grant is replaced or the handle is freed. See tyle.h for buffer lifetimes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_grant_suspend(
    vm: *mut Tyle,
    name: *const u8,
    len: usize,
    params: *const u32,
    count: usize,
    result: u32,
    cost: u64,
    start: Option<Start>,
    cancel: Option<Cancel>,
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
                Handler::Suspend(start.ok_or_else(|| invalid("null callback"))?, cancel),
                user,
            )
        })
    }
}

/// # Safety
/// Same inputs as tyle_call. Drive or drop the invocation on this thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_begin(
    vm: *mut Tyle,
    name: *const u8,
    len: usize,
    args: *const CValue,
    count: usize,
    fuel: u64,
    error: *mut CError,
) -> i32 {
    unsafe {
        boundary(error, || {
            let host = vm.as_mut().ok_or_else(|| invalid("null handle"))?;
            let name = identifier(name, len)?.to_owned();
            let pending = Pending::default();
            let (runtime, args) = host.prepare(&name, args, count, Some(pending.clone()))?;
            let mut slots = std::mem::take(&mut host.slots);
            let mut frames = std::mem::take(&mut host.frames);
            let module = host.module.clone();
            let tags = host.tags.clone();
            let port = Rc::new(Port::default());
            let io = port.clone();
            let requests = pending.clone();
            let driver = Box::pin(async move {
                let result = {
                    let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, runtime);
                    let mut task = vm.task(&name, &args, fuel);
                    poll_fn(|_| {
                        let (status, value) = match io.command.take().unwrap() {
                            Command::Cancel => return Poll::Ready(Ok(())),
                            Command::Complete(id, reply) => {
                                task.complete_message(id, reply, LIMITS)?;
                                requests.reconcile(Some(&task));
                                return Poll::Pending;
                            }
                            Command::Resume(budget) => match task.resume(budget).unwrap()? {
                                Step::Returned(value) => (0, Some(value)),
                                Step::Yielded(_) if task.input_type().is_some() => {
                                    return Poll::Ready(Err(Trap::WouldBlock.into()));
                                }
                                Step::Yielded(value) => (YIELDED, value),
                                Step::Pending(_) if !task.is_waiting() => (PAUSED, None),
                                Step::Pending(_) | Step::Waiting => (WAITING, None),
                                Step::TimeSliceExpired => (PAUSED, None),
                            },
                        };
                        requests.reconcile(Some(&task));
                        let mut arena = Arena::default();
                        let output = match value {
                            Some(v) => arena.encode(
                                &tags,
                                module.registry(),
                                &task.runtime().heap,
                                v,
                                0,
                            )?,
                            None => CValue::default(),
                        };
                        io.value.set((status, output, arena));
                        if status == 0 {
                            Poll::Ready(Ok(()))
                        } else {
                            Poll::Pending
                        }
                    })
                    .await
                };
                ((slots, frames), result)
            });
            host.active = Some(Session {
                driver,
                pending,
                port,
            });
            Ok(())
        })
    }
}

/// # Safety
/// Exclusive live handle and non-overlapping writable outputs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_resume(
    vm: *mut Tyle,
    instructions: u64,
    out: *mut CValue,
    error: *mut CError,
) -> i32 {
    let mut status = 0;
    let failure = unsafe {
        boundary(error, || {
            let vm = vm.as_mut().ok_or_else(|| invalid("null handle"))?;
            if out.is_null() {
                return Err(invalid("null output"));
            }
            out.write(CValue::default());
            let (event, value) = vm.drive(Command::Resume(instructions))?;
            status = event;
            out.write(value);
            Ok(())
        })
    };
    if failure == 0 { status } else { failure }
}

/// # Safety
/// Exclusive live handle. All reply buffers must be readable and valid
/// through this call. NULL signifies an explicit host failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_complete(
    vm: *mut Tyle,
    token: usize,
    result: *const CValue,
    error: *mut CError,
) -> i32 {
    unsafe {
        boundary(error, || {
            let vm = vm.as_mut().ok_or_else(|| invalid("null handle"))?;
            let session = vm.active.as_ref().ok_or_else(|| invalid("no invocation"))?;
            let request = session.pending.take(token)?;
            let reply = (|| {
                let value = result.as_ref().ok_or(Trap::HostError)?;
                let types = vm.module.registry();
                let mut heap = Heap::new(vm.limits);
                let v = Arena::default().decode(
                    &vm.tags,
                    types,
                    &mut heap,
                    *value,
                    request.result,
                    0,
                )?;
                MessagePayload::capture(types, &heap, v, LIMITS)
            })();
            vm.drive(Command::Complete(request.id, reply))?;
            Ok(())
        })
    }
}

/// # Safety
/// Exclusive live handle on the invocation thread, callbacks still valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tyle_cancel(vm: *mut Tyle, error: *mut CError) -> i32 {
    unsafe {
        boundary(error, || {
            vm.as_mut()
                .ok_or_else(|| invalid("null handle"))?
                .drive(Command::Cancel)?;
            Ok(())
        })
    }
}
