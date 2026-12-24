use super::*;
use std::task::Waker;
mod background;
pub use background::TaskTicket;
mod local;
mod scope;
mod select;

/// Raw bits. The verified instruction and layout determine the representation.
/// No tag bits are taken from integers, floats, or NaN payloads.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Slot(pub(crate) u64);
impl Slot {
    pub(crate) fn encode(v: Value) -> Self {
        Self(match v {
            Value::Bool(x) => x as u64,
            Value::Type(t) => Registry::encode_type(t) as u64,
            Value::Ref(h) => h.bits(),
            n => n.number_bits().unwrap(),
        })
    }
    fn decode(self, ty: Type, types: &Registry, owner: HandleOwner) -> Result<Value, Trap> {
        Ok(match ty {
            t if t.is_numeric() => t.number_from_bits(self.0).unwrap(),
            Type::Bool => Value::Bool(self.0 != 0),
            Type::Type => Value::Type(types.decode_type(self.0).ok_or(Trap::SignatureMismatch)?),
            _ => Value::Ref(Handle::from_bits(self.0, owner, ty).ok_or(Trap::InvalidHandle)?),
        })
    }
}
#[derive(Clone, Copy, Default)]
pub struct Frame {
    id: usize,
    pc: usize,
    base: usize,
    dest: usize,
}

/// A static instruction within one verified module. Stable across repeated executions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallSite {
    pub function: usize,
    pub instruction: usize,
}

/// The active call path, from the invocation root to a synchronous host call.
/// No stack allocation or source-name lookup is required to inspect it.
#[derive(Clone, Copy)]
pub struct CallPath<'a> {
    callers: &'a [Frame],
    current: CallSite,
}

impl<'a> CallPath<'a> {
    pub fn sites(self) -> impl Iterator<Item = CallSite> + 'a {
        self.callers
            .iter()
            .map(|frame| CallSite {
                function: frame.id,
                instruction: frame.pc.saturating_sub(1),
            })
            .chain(std::iter::once(self.current))
    }

    /// Deterministic identity within the same verified module, including callers.
    pub fn fingerprint(self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        for site in self.sites() {
            site.hash(&mut hash);
        }
        hash.finish()
    }

    pub fn current(self) -> CallSite {
        self.current
    }
}

/// One frame in a trap backtrace. Resolve the function index on the
/// same verified module. The span is the trap site or caller's call site.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceFrame {
    pub function: usize,
    pub span: Span,
}

/// A cooperative suspension, or the final function result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Yielded(Option<Value>),
    Pending(RequestId),
    Waiting,
    /// Host scheduling boundary. The current lane remains first to run.
    TimeSliceExpired,
    Returned(Value),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskBoundary {
    Start,
    Yield,
    Returned,
    Other,
}

/// Exclusive access keeps suspended registers and heap handles alive. Dropping
/// an unfinished task cancels it and rolls back its pending actions.
pub struct Task<'v, 'a, 'mem> {
    vm: &'v mut Vm<'a, 'mem>,
    entry: Entry<'v>,
    args: &'v [Value],
    fuel: u64,
    checkpoint: usize,
    used: Usage,
    done: bool,
    boundary: TaskBoundary,
}
impl<'mem> Task<'_, '_, 'mem> {
    /// Expected reply at a bidirectional yield. Named types belong to this module.
    pub fn input_type(&self) -> Option<Type> {
        self.used.reply.filter(|_| !self.done).map(|r| r.ty)
    }

    /// Supply one reply without advancing the task. A rejected reply can be retried.
    pub fn send(&mut self, value: Value) -> Result<(), Failure> {
        let Some(reply) = self.used.reply.filter(|_| !self.done) else {
            return Err(Failure {
                trap: Trap::InvalidHandle,
                span: Span::default(),
            });
        };
        let fail = |trap| Failure {
            trap,
            span: reply.span,
        };
        let types = self.vm.module.registry();
        let heap = &self.vm.runtime.heap;
        let tag = if value.ty() == reply.ty {
            None
        } else {
            let Some(Kind::Interface(cases)) = types.descriptor(reply.ty).map(|d| &d.kind) else {
                return Err(fail(Trap::SignatureMismatch));
            };
            Some(
                cases
                    .iter()
                    .position(|case| matches!(case.fields.as_slice(), [(_,ty)] if *ty==value.ty()))
                    .ok_or_else(|| fail(Trap::SignatureMismatch))?,
            )
        };
        heap.validate(types, value).map_err(fail)?;
        // Pack a registered concrete receiver directly into the inline interface.
        let slots = &mut self.vm.slots[reply.dest..][..types.width(reply.ty)];
        store_value(heap, types, slots, usize::from(tag.is_some()), value).map_err(fail)?;
        if let Some(tag) = tag {
            slots[0] = Slot(tag as u64);
            slots[1 + types.width(value.ty())..].fill(Slot::default());
        }
        self.used.reply = None;
        Ok(())
    }

    /// Complete a pending import or send the requested reply before continuing.
    pub fn is_waiting(&self) -> bool {
        !self.done && (self.used.group.waiting || self.used.reply.is_some())
    }
    pub fn pending(&self) -> impl Iterator<Item = RequestId> + '_ {
        self.used
            .group
            .parked
            .iter()
            .filter(|_| !self.done)
            .map(|p| p.id)
            .chain(self.used.group.handles.iter().filter_map(|h| h.pending()))
    }
    /// Keep a yielded value alive across later resumes with automatic GC.
    pub fn persist(&mut self, value: Value) -> Result<Persistent<Value>, Trap> {
        self.vm.persist(value)
    }
    /// Construct results without granting mutable access to the suspended heap.
    pub fn text(&mut self, s: &str) -> Result<Value, Trap> {
        self.vm.runtime.heap.text(s)
    }
    pub fn bytes(&mut self, b: &[u8]) -> Result<Value, Trap> {
        self.vm.runtime.heap.bytes(b)
    }
    pub fn import_inline(
        &mut self,
        t: Type,
        read: impl FnMut(usize, Type) -> Result<Value, Trap>,
    ) -> Result<Value, Trap> {
        self.vm
            .runtime
            .import_inline(self.vm.module.registry(), t, read)
    }
    /// Restore an owned reply from another heap without exposing suspended
    /// registers. Check liveness before allocating anything in the target.
    pub fn complete_message(
        &mut self,
        id: RequestId,
        reply: Result<MessagePayload, Trap>,
        limits: MessageLimits,
    ) -> Result<(), Failure> {
        if !self.pending().any(|p| p == id) {
            return Err(Failure {
                trap: Trap::InvalidHandle,
                span: Span::default(),
            });
        }
        let result = reply.and_then(|message| {
            message.restore(self.vm.module.registry(), &mut self.vm.runtime.heap, limits)
        });
        self.complete(id, result)
    }
    /// A stale ID cannot affect a live task. An error from a known request
    /// terminates the entire group at the original import location.
    pub fn complete(&mut self, id: RequestId, result: Result<Value, Trap>) -> Result<(), Failure> {
        let g = &mut self.used.group;
        if let Some(h) = g.handles.iter_mut().find(|h| h.pending() == Some(id)) {
            let checked = result.and_then(|value| {
                if value.ty() != h.ty {
                    return Err(Trap::SignatureMismatch);
                }
                self.vm
                    .runtime
                    .heap
                    .validate(self.vm.module.registry(), value)?;
                Ok(value)
            });
            match checked {
                Ok(value) => {
                    h.state = Some(Ok(value));
                    return Ok(());
                }
                Err(trap) => {
                    let span = h.span;
                    self.vm.capture(Some((h.lane * g.frames, h.top)), span);
                    self.vm.finish(&mut self.used, self.checkpoint, true);
                    self.done = true;
                    return Err(Failure { trap, span });
                }
            }
        }
        let Some(i) = g.parked.iter().position(|p| p.id == id && !self.done) else {
            return Err(Failure {
                trap: Trap::InvalidHandle,
                span: Span::default(),
            });
        };
        let p = g.parked.remove(i);
        let types = self.vm.module.registry();
        let heap = &mut self.vm.runtime.heap;
        let stored = result.and_then(|v| {
            if v.ty() != p.ty {
                return Err(Trap::SignatureMismatch);
            }
            heap.validate(types, v)?;
            let v = if let Some(out) = p.choice.and_then(|c| c.wrap) {
                heap.pack(types, out, 0, &[v])?
            } else {
                v
            };
            if let Some(dest) = p.dest {
                store_value(heap, types, self.vm.slots, dest, v)?;
            }
            Ok(())
        });
        if let Err(trap) = stored {
            self.vm.capture(Some((p.lane * g.frames, p.top)), p.span);
            self.vm.finish(&mut self.used, self.checkpoint, true);
            self.done = true;
            return Err(Failure { trap, span: p.span });
        }
        if let Some(choice) = p.choice {
            g.cancel_race(p.lane);
            let frame = &mut self.vm.frames[p.top];
            self.vm
                .select_cursors
                .insert((frame.id, frame.pc), choice.index + 1);
            frame.pc = choice.target;
        }
        if g.waiting {
            g.current = p.lane;
            g.waiting = false;
            self.used.paused.as_mut().unwrap().0 = p.top;
        } else {
            g.ready.push((p.lane, p.top));
        }
        Ok(())
    }
    /// Consume yields and await host futures without imposing an executor.
    /// Each poll runs at most 10,000 instructions and handles at most 64 events.
    /// Manual requests need the explicit next/complete protocol.
    pub async fn drive(self) -> Result<Value, Failure> {
        self.drive_with_slice(std::num::NonZeroU64::new(10_000).unwrap())
            .await
    }
    /// Drive host futures with a caller-selected instruction limit per poll.
    /// An expired slice wakes the executor and returns Pending.
    pub async fn drive_with_slice(
        mut self,
        instructions: std::num::NonZeroU64,
    ) -> Result<Value, Failure> {
        std::future::poll_fn(|cx| self.poll_slice(cx, instructions.get())).await
    }

    fn poll_slice(
        &mut self,
        cx: &mut std::task::Context<'_>,
        mut budget: u64,
    ) -> std::task::Poll<Result<Value, Failure>> {
        use std::task::Poll;
        for _ in 0..64 {
            let mut completed = None;
            for p in &mut self.used.group.parked {
                if let Some(future) = &mut p.future
                    && let Poll::Ready(resolve) = future.as_mut().poll(cx)
                {
                    completed = Some((p.id, resolve));
                    break;
                }
            }
            if let Some((id, resolve)) = completed {
                let heap = &mut self.vm.runtime.heap;
                let owner = heap.identity();
                let value = resolve(heap);
                self.complete(
                    id,
                    if owner == self.vm.runtime.heap.identity() {
                        value
                    } else {
                        Err(Trap::InvalidHandle)
                    },
                )?;
            }
            if let Some(reply) = self.used.reply {
                return Poll::Ready(Err(Failure {
                    trap: Trap::WouldBlock,
                    span: reply.span,
                }));
            }
            if self.is_waiting() {
                if self.used.group.parked.iter().any(|p| p.future.is_none()) {
                    return Poll::Ready(Err(Failure {
                        trap: Trap::WouldBlock,
                        span: Span::default(),
                    }));
                }
                return Poll::Pending;
            }
            match self.advance(&mut budget, cx.waker()) {
                Some(Ok(Step::TimeSliceExpired)) => break,
                Some(Ok(Step::Returned(v))) => return Poll::Ready(Ok(v)),
                Some(Err(e)) => return Poll::Ready(Err(e)),
                None => {
                    return Poll::Ready(Err(Failure {
                        trap: Trap::InvalidHandle,
                        span: Span::default(),
                    }));
                }
                _ => {}
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
    pub fn runtime(&self) -> &Runtime<'mem> {
        &self.vm.runtime
    }

    /// Begin a bounded host command batch at the start of a task or after a yield.
    pub fn begin_batch(&mut self, max_calls: usize, max_values: usize) -> Result<(), Trap> {
        if self.done || !matches!(self.boundary, TaskBoundary::Start | TaskBoundary::Yield) {
            return Err(Trap::HostError);
        }
        self.vm.runtime.begin_batch(max_calls, max_values)
    }

    /// Consume commands only at an explicit yield or final return. A time-slice
    /// expiration is not a transaction boundary, so a partial batch stays rooted.
    pub fn finish_batch<R>(
        &mut self,
        read: impl FnOnce(&Heap<'_>, &HostBatch) -> R,
    ) -> Result<R, Trap> {
        if !matches!(self.boundary, TaskBoundary::Yield | TaskBoundary::Returned) {
            return Err(Trap::HostError);
        }
        self.vm.runtime.finish_batch(read)
    }

    /// Supply a new bounded execution budget at an explicit cooperative yield.
    /// Hosts can use this to schedule long-lived tasks one frame at a time.
    pub fn reset_fuel_at_yield(&mut self, fuel: u64) -> Result<(), Trap> {
        if self.done || self.boundary != TaskBoundary::Yield {
            return Err(Trap::HostError);
        }
        self.used.paused.as_mut().ok_or(Trap::HostError)?.1 = fuel;
        Ok(())
    }

    /// Run at most `instructions` logical instructions across the whole task group.
    /// The slice never refills fuel. A zero slice runs no instructions. Native
    /// operations are atomic and can cost additional fuel or wall-clock time.
    /// Returns Waiting while blocked and None only after a terminal event.
    pub fn resume(&mut self, mut instructions: u64) -> Option<Result<Step, Failure>> {
        self.advance(&mut instructions, Waker::noop())
    }

    fn advance(&mut self, budget: &mut u64, waker: &Waker) -> Option<Result<Step, Failure>> {
        if self.done {
            return None;
        }
        if self.used.reply.is_some() {
            return Some(Ok(Step::Waiting));
        }
        if self.used.group.waiting {
            self.boundary = TaskBoundary::Other;
            return Some(Ok(Step::Waiting));
        }
        let started = self
            .vm
            .runtime
            .heap
            .profile
            .as_ref()
            .map(|_| std::time::Instant::now());
        // Grants cannot change while the task borrows the VM.
        let links = if self.used.paused.is_none() {
            self.vm.ensure_linked()
        } else {
            Ok(())
        };
        let result = links.and_then(|()| {
            self.vm.execute(
                self.entry,
                self.args,
                self.fuel,
                &mut self.used,
                budget,
                waker,
            )
        });
        self.boundary = match result {
            Ok(Step::Yielded(_)) => TaskBoundary::Yield,
            Ok(Step::Returned(_)) => TaskBoundary::Returned,
            _ => TaskBoundary::Other,
        };
        if matches!(result, Err(_) | Ok(Step::Returned(_))) {
            if let Err(e) = result {
                self.vm.capture(self.used.active, e.span);
            }
            self.vm
                .finish(&mut self.used, self.checkpoint, result.is_err());
            self.done = true;
        }
        if let (Some(started), Some(profile)) = (started, &mut self.vm.runtime.heap.profile) {
            profile.execution_time += started.elapsed();
            profile.calls += u64::from(self.done);
            profile.failed_calls += u64::from(result.is_err());
        }
        Some(result)
    }
}
impl Iterator for Task<'_, '_, '_> {
    type Item = Result<Step, Failure>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.is_waiting() {
            return None;
        }
        self.resume(u64::MAX)
    }
}
impl Drop for Task<'_, '_, '_> {
    fn drop(&mut self) {
        if !self.done {
            self.vm.finish(&mut self.used, self.checkpoint, true);
        }
    }
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Name(&'a str),
    Index(usize),
}
pub struct Vm<'a, 'mem> {
    pub runtime: Runtime<'mem>,
    module: &'a VerifiedModule,
    task_limit: usize,
    background: std::collections::VecDeque<Box<background::Job>>,
    select_cursors: std::collections::BTreeMap<(usize, usize), usize>,
    auto_gc: bool,
    linked_epoch: usize,
    forward: Option<forward::Forward<'a>>,
    snapshot: Option<ProviderSnapshot<'a>>,
    slots: &'a mut [Slot],
    frames: &'a mut [Frame],
    trace: &'a mut [TraceFrame],
    trace_len: usize,
    truncated: bool,
}
impl<'a, 'mem> Vm<'a, 'mem> {
    pub fn new(module: &'a VerifiedModule, slots: &'a mut [Slot], frames: &'a mut [Frame]) -> Self {
        Self::with_runtime(module, slots, frames, Runtime::default())
    }
    /// Attach host permissions and heap storage before the first invocation.
    pub fn with_runtime(
        module: &'a VerifiedModule,
        slots: &'a mut [Slot],
        frames: &'a mut [Frame],
        runtime: Runtime<'mem>,
    ) -> Self {
        Self {
            runtime,
            module,
            task_limit: 8,
            background: Default::default(),
            select_cursors: Default::default(),
            auto_gc: true,
            linked_epoch: 0,
            forward: None,
            snapshot: None,
            trace: &mut [],
            trace_len: 0,
            truncated: false,
            slots,
            frames,
        }
    }
    /// Automatic metered collection is on by default. Persist host references
    /// retained across calls. Disable this for manual safe points or short-lived VMs.
    /// Explicit Runtime::collect and collect_if_needed still work when disabled.
    pub fn set_auto_gc(&mut self, enabled: bool) {
        self.auto_gc = enabled;
    }
    /// Opt in to allocation-free backtraces. The innermost frames win
    /// when the provided slice is shorter than the failing lane's stack.
    pub fn set_trace_buffer(&mut self, buffer: &'a mut [TraceFrame]) {
        self.trace = buffer;
        self.clear_trace();
    }
    pub fn trace(&self) -> &[TraceFrame] {
        &self.trace[..self.trace_len]
    }
    pub fn trace_truncated(&self) -> bool {
        self.truncated
    }
    fn clear_trace(&mut self) {
        self.trace_len = 0;
        self.truncated = false;
    }
    fn capture(&mut self, stack: Option<(usize, usize)>, span: Span) {
        let Some((bottom, top)) = stack else { return };
        if self.trace.is_empty() {
            return;
        }
        let frames = &self.frames[bottom..=top];
        self.truncated = frames.len() > self.trace.len();
        self.trace_len = frames.len().min(self.trace.len());
        for (i, (dst, f)) in self.trace.iter_mut().zip(frames.iter().rev()).enumerate() {
            let span = if i == 0 {
                span
            } else {
                self.module
                    .source(f.id)
                    .span(&self.module.stored_functions()[f.id], f.pc - 1)
            };
            *dst = TraceFrame {
                function: f.id,
                span,
            };
        }
    }
    /// Start a fresh profile or disable collection. Profiling is off by default.
    pub fn set_profiling(&mut self, enabled: bool) {
        self.runtime.heap.profile = enabled.then(Profile::default);
    }

    /// Snapshot counters without resetting them. Execution time includes
    /// synchronous calls and active task slices. Task calls count on completion.
    pub fn profile(&self) -> Option<Profile> {
        self.runtime.heap.profile
    }

    pub fn call(&mut self, name: &str, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        self.profile_call(|vm| vm.call_named(name, args, fuel))
    }

    fn profile_call(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<Value, Failure>,
    ) -> Result<Value, Failure> {
        if self.runtime.heap.profile.is_none() {
            return run(self);
        }
        let start = std::time::Instant::now();
        let result = run(self);
        if let Some(profile) = &mut self.runtime.heap.profile {
            profile.calls += 1;
            profile.failed_calls += u64::from(result.is_err());
            profile.execution_time += start.elapsed();
        }
        result
    }

    #[inline]
    fn ensure_linked(&mut self) -> Result<(), Failure> {
        // The module is immutable for the VM lifetime. Grant mutations and
        // runtime replacement change the process-unique epoch. Zero never hits.
        let epoch = self.runtime.epoch();
        if epoch == 0 || self.linked_epoch != epoch {
            self.runtime.check_links(self.module)?;
            self.linked_epoch = epoch;
        }
        Ok(())
    }

    #[inline]
    fn call_named(&mut self, name: &str, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        self.clear_trace();
        if self.trace.is_empty()
            && let Some(plan) = &self.forward
            && let Some(v) = plan.call(&mut self.runtime, name, args, fuel)
        {
            return v;
        }
        if let Some(cache) = &self.snapshot
            && let Some(v) = cache.lookup(&self.runtime, name, args, fuel)
        {
            return Ok(v);
        }
        self.ensure_linked()?;
        // An immutable scalar returned directly needs no frame writes. Keep
        // workspace, capability and budget failures on the normal path.
        if fuel >= 2
            && !self.frames.is_empty()
            && let Some(entry) = self.module.stored_functions().first()
            && entry.params == args.len()
            && entry.name.as_ref() == name
            && self.slots.len() >= self.module.layouts[0].size
            && let [
                first,
                Instruction {
                    op: Op::Return(r), ..
                },
            ] = entry.code.as_ref()
        {
            match (&first.op, args) {
                (Op::Const(d, v), []) if d == r => return Ok(*v),
                (Op::Native(d, crate::Native::TextCases(table), _), [x])
                    if d == r && x.ty() == table.key_type() =>
                {
                    let data = self.runtime.heap.as_bytes(*x).map_err(|trap| Failure {
                        trap,
                        span: Span::default(),
                    })?;
                    if table.cost(data.len()).is_some_and(|cost| cost <= fuel - 2) {
                        return table.lookup(data).map_err(|trap| Failure {
                            trap,
                            span: first.span,
                        });
                    }
                }
                _ => {}
            }
        }
        self.run(Entry::Name(name), args, fuel)
    }
    /// Maximum concurrent tasks, including the entry task. One disables spawning.
    pub fn set_task_limit(&mut self, limit: usize) -> Result<(), Trap> {
        if !(1..=MAX_TASKS).contains(&limit) {
            return Err(Trap::TaskLimit);
        }
        self.task_limit = limit;
        Ok(())
    }
    /// Start with [Task::resume] for bounded slices or [Iterator::next] for cooperative steps.
    pub fn task<'v>(
        &'v mut self,
        name: &'v str,
        args: &'v [Value],
        fuel: u64,
    ) -> Task<'v, 'a, 'mem> {
        self.task_entry(Entry::Name(name), args, fuel)
    }
    pub fn task_index<'v>(
        &'v mut self,
        id: usize,
        args: &'v [Value],
        fuel: u64,
    ) -> Task<'v, 'a, 'mem> {
        self.task_entry(Entry::Index(id), args, fuel)
    }
    fn task_entry<'v>(
        &'v mut self,
        entry: Entry<'v>,
        args: &'v [Value],
        fuel: u64,
    ) -> Task<'v, 'a, 'mem> {
        self.clear_trace();
        Task {
            checkpoint: self.runtime.checkpoint(),
            vm: self,
            entry,
            args,
            fuel,
            used: Usage {
                observe: true,
                ..Usage::default()
            },
            done: false,
            boundary: TaskBoundary::Start,
        }
    }
    pub fn module(&self) -> &VerifiedModule {
        self.module
    }

    /// Cached entry index. Signatures, capability checks and fuel still apply.
    pub fn call_index(&mut self, id: usize, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        self.profile_call(|vm| {
            vm.clear_trace();
            vm.ensure_linked()?;
            vm.run(Entry::Index(id), args, fuel)
        })
    }
    fn run(&mut self, entry: Entry<'_>, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        let checkpoint = self.runtime.checkpoint();
        let mut used = Usage::default();
        let mut budget = u64::MAX;
        let result = self.execute(entry, args, fuel, &mut used, &mut budget, Waker::noop());
        if let Err(e) = result {
            self.capture(used.active, e.span);
        }
        self.finish(&mut used, checkpoint, result.is_err());
        result.map(|step| match step {
            Step::Returned(v) => v,
            _ => unreachable!(),
        })
    }
    fn finish(&mut self, used: &mut Usage, checkpoint: usize, failed: bool) {
        used.group.local.clear();
        used.group.scopes.clear();
        used.group.parked.clear();
        used.group.handles.clear();
        used.cleanups
            .unwind(&mut self.runtime, self.module.registry());
        if failed {
            self.runtime.rollback(checkpoint)
        }
        self.slots[..used.slots].fill(Slot::default());
        self.frames[..used.frames].fill(Frame::default());
    }
    fn execute(
        &mut self,
        entry: Entry<'_>,
        args: &[Value],
        mut fuel: u64,
        used: &mut Usage,
        budget: &mut u64,
        waker: &Waker,
    ) -> Result<Step, Failure> {
        use Trap::*;
        let initial_fuel = fuel;
        let functions = self.module.stored_functions();
        let types = self.module.registry();
        let layouts = &self.module.layouts;
        let mut top;
        if let Some((saved, remaining)) = used.paused.take() {
            top = saved;
            fuel = remaining;
        } else {
            let host = |trap| Failure {
                trap,
                span: Span::default(),
            };
            let id = match entry {
                Entry::Index(id) => id,
                Entry::Name(name) => functions
                    .iter()
                    .position(|f| &*f.name == name)
                    .ok_or(host(UnknownFunction))?,
            };
            let entry = functions.get(id).ok_or(host(UnknownFunction))?;
            if !self.module.imports.is_empty() {
                self.forward = forward::Forward::bind(
                    self.module,
                    &self.runtime,
                    id,
                    self.slots.len(),
                    self.frames.len(),
                );
            }
            if args.len() != entry.params
                || args
                    .iter()
                    .zip(&entry.regs)
                    .any(|(a, &t)| a.ty() != t || matches!(a,Value::Type(v) if !types.valid(*v)))
            {
                return Err(host(SignatureMismatch));
            }
            if self.frames.is_empty() {
                return Err(host(StackLimit));
            }
            let slots = &mut self.slots;
            if slots.len() < layouts[id].size {
                return Err(host(SlotLimit));
            }
            used.slots = layouts[id].size;
            used.frames = 1;
            for (i, &a) in args.iter().enumerate() {
                self.runtime.heap.validate(types, a).map_err(host)?;
                let dst = layouts[id].offsets[i];
                store_value(&self.runtime.heap, types, slots, dst, a).map_err(host)?;
            }
            top = 0;
            self.frames[0] = Frame {
                id,
                ..Frame::default()
            };
        }
        let slots = &mut self.slots;
        // Keep the hot instruction pointer and frame base in locals. Only calls
        // spill the continuation to the explicit stack.
        'frame: loop {
            let (bottom, frame_end, slot_end) = used.group.bounds(self.frames.len(), slots.len());
            let Frame {
                id,
                mut pc,
                mut base,
                mut dest,
            } = self.frames[top];
            let f = &functions[id];
            let stream = &self.module.streams[id];
            let source_map = self.module.source(id);
            let layout = &layouts[id];
            let width = |r: Reg| types.width(f.regs[r]);
            loop {
                use bytecode::{Code::*, Word};
                let at = |r: Reg| base + layout.offsets[r];
                used.active = Some((bottom, top));
                let here = pc;
                let fail = |trap| Failure {
                    trap,
                    span: source_map.span(f, here),
                };
                if fuel == 0 {
                    return Err(fail(OutOfFuel));
                }
                if *budget == 0 {
                    self.frames[top] = Frame { id, pc, base, dest };
                    used.paused = Some((top, fuel));
                    return Ok(Step::TimeSliceExpired);
                }
                // Multi-word fast paths must fit both limits. Extra payload
                // and native charges consume fuel only, never part of a slice.
                let debit = |fuel: &mut u64, budget: &mut u64, n: u64| {
                    *fuel -= n;
                    *budget -= n;
                };
                let mut word = stream.word(pc);
                if cfg!(feature = "loop-specialization")
                    && let Word(Reduce | Recurrence, k, ..) = word
                {
                    let available = fuel.min(*budget);
                    let mut left = available;
                    let frame = &mut slots[base..base + layout.size];
                    word = if word.0 == Reduce {
                        let reduction = &stream.reductions[k as usize];
                        reduction.advance(frame, &mut left);
                        reduction.first
                    } else {
                        let recurrence = &stream.recurrences[k as usize];
                        recurrence.advance(frame, &mut left);
                        recurrence.first
                    };
                    debit(&mut fuel, budget, available - left);
                }
                debit(&mut fuel, budget, 1);
                let Word(op, a, b, c) = word;
                pc += 1;
                let d = base + a as usize;
                let l = base + b as usize;
                let r = base + c as usize;
                let charge = |fuel: &mut u64, n: usize| -> Result<(), Failure> {
                    *fuel = fuel
                        .checked_sub((n - 1) as u64)
                        .ok_or_else(|| fail(OutOfFuel))?;
                    Ok(())
                };
                let collect_now = self.auto_gc
                    && matches!(
                        op,
                        Literal
                            | Concat
                            | Indexed
                            | MapGetI64
                            | BitAnd
                            | BitOr
                            | BitXor
                            | IntegerSlice
                            | ScalarArray
                            | SmallArray
                            | RefLoadField
                            | RefStoreField
                            | RefPlain
                            | RefGet
                            | RefSet
                            | ClosureIs
                            | Capture
                            | Select
                            | Native
                            | Yield
                            | Return
                    )
                    && self.runtime.heap.should_collect();
                if collect_now {
                    self.frames[top] = Frame {
                        id,
                        pc: here,
                        base,
                        dest,
                    };
                    self.runtime
                        .collect_stack(
                            StackRoots {
                                module: self.module,
                                frames: self.frames,
                                group: &used.group,
                                top,
                                slots: &slots[..used.slots],
                            },
                            args,
                            used.group.result,
                            &used.cleanups,
                            &mut fuel,
                        )
                        .map_err(fail)?;
                }
                match op {
                    Reduce | Recurrence => unreachable!(),
                    Imm => slots[d] = Slot(b as i16 as i64 as u64),
                    LoadBlock => {
                        let count =
                            usize::from(c).min(1 + fuel.min(*budget).min(u16::MAX as u64) as usize);
                        slots[d..d + count]
                            .copy_from_slice(&stream.constants[b as usize..b as usize + count]);
                        debit(&mut fuel, budget, (count - 1) as u64);
                        pc += count - 1;
                    }
                    ImmLtBranch => {
                        let value = b as i16 as i64;
                        slots[d] = Slot(value as u64);
                        if fuel.min(*budget) >= 2 {
                            let lt = (slots[r].0 as i64) < value;
                            slots[base + stream.word(pc).1 as usize] = Slot(lt as u64);
                            pc = if lt {
                                pc + 2
                            } else {
                                stream.word(pc + 1).2 as usize
                            };
                            debit(&mut fuel, budget, 2);
                            // A one-slot return can pop the caller immediately.
                            if fuel.min(*budget) > 0
                                && top > bottom
                                && let Word(Return, src, 1, _) = stream.word(pc)
                            {
                                debit(&mut fuel, budget, 1);
                                slots[dest] = slots[base + src as usize];
                                top -= 1;
                                let parent = self.frames[top];
                                if parent.id != id {
                                    continue 'frame;
                                }
                                pc = parent.pc;
                                base = parent.base;
                                dest = parent.dest;
                            }
                        }
                    }
                    ImmAddMove => {
                        let n = b as i16 as i64;
                        slots[d] = Slot(n as u64);
                        if fuel.min(*budget) >= 2
                            && let Some(v) = (slots[r].0 as i64).checked_add(n)
                        {
                            let tmp = stream.word(pc).1;
                            let dst = stream.word(pc + 1).1;
                            slots[base + tmp as usize] = Slot(v as u64);
                            slots[base + dst as usize] = Slot(v as u64);
                            pc += 2;
                            debit(&mut fuel, budget, 2);
                            if fuel.min(*budget) > 0
                                && let Word(Jump, target, ..) = stream.word(pc)
                            {
                                debit(&mut fuel, budget, 1);
                                pc = target as usize;
                            }
                        }
                    }
                    ImmSub => {
                        let value = b as i16 as i64;
                        slots[d] = Slot(value as u64);
                        if fuel.min(*budget) > 0
                            && let Some(result) = (slots[r].0 as i64).checked_sub(value)
                        {
                            slots[base + stream.word(pc).1 as usize] = Slot(result as u64);
                            pc += 1;
                            debit(&mut fuel, budget, 1);
                            // On any failed precondition resume at the call PC
                            // so the ordinary path preserves the precise trap.
                            if fuel.min(*budget) > 0
                                && let Word(CallOne, target, callee, arg) = stream.word(pc)
                                && callee as usize == id
                                && top + 1 < frame_end
                                && base + 2 * layout.size <= slot_end
                            {
                                let next = base + layout.size;
                                let argument = slots[base + arg as usize];
                                if fuel.min(*budget) >= 5
                                    && stream
                                        .return_below
                                        .is_some_and(|n| (argument.0 as i64) < i64::from(n))
                                {
                                    slots[base + target as usize] = argument;
                                    debit(&mut fuel, budget, 5);
                                    pc += 1;
                                    continue;
                                }
                                slots[next] = argument;
                                self.frames[top].pc = pc + 1;
                                top += 1;
                                debit(&mut fuel, budget, 1);
                                dest = base + target as usize;
                                base = next;
                                pc = 0;
                                self.frames[top] = Frame { id, base, pc, dest };
                                used.frames = used.frames.max(top + 1);
                                used.slots = used.slots.max(base + layout.size);
                            }
                        }
                    }
                    Constant => slots[d] = stream.constants[b as usize],
                    MoveTriple => {
                        slots[d] = slots[l];
                        if fuel.min(*budget) >= 2 {
                            for off in 0..2 {
                                let Word(_, dst, src, _) = stream.word(pc + off);
                                slots[base + dst as usize] = slots[base + src as usize];
                            }
                            pc += 2;
                            debit(&mut fuel, budget, 2);
                        }
                    }
                    MoveLtBranch => {
                        slots[d] = slots[l];
                        if fuel.min(*budget) >= 2 {
                            let lt = (slots[d].0 as i64) < slots[r].0 as i64;
                            slots[base + stream.word(pc).1 as usize] = Slot(lt as u64);
                            pc = if lt {
                                pc + 2
                            } else {
                                stream.word(pc + 1).2 as usize
                            };
                            debit(&mut fuel, budget, 2);
                        }
                    }
                    Move if c == 1 => slots[d] = slots[l],
                    Move => {
                        charge(&mut fuel, c as usize)?;
                        slots.copy_within(l..l + c as usize, d)
                    }
                    Add | Sub | Mul => {
                        // Straight-line scalar runs have no safe points. Settle
                        // both budgets once, keeping the faulting PC precise.
                        let end =
                            pc.saturating_add(fuel.min(*budget).min(u16::MAX as u64) as usize);
                        pc = here;
                        let mut current = word;
                        loop {
                            let Word(kind, dst, left, right) = current;
                            let x = base + left as usize;
                            let y = base + right as usize;
                            let result = match kind {
                                Add | AddMove => (slots[x].0 as i64).checked_add(slots[y].0 as i64),
                                Sub => (slots[x].0 as i64).checked_sub(slots[y].0 as i64),
                                Mul => (slots[x].0 as i64).checked_mul(slots[y].0 as i64),
                                Imm => Some(left as i16 as i64),
                                Move if right == 1 => Some(slots[x].0 as i64),
                                _ => break,
                            };
                            let Some(result) = result else {
                                return Err(Failure {
                                    trap: Overflow,
                                    span: source_map.span(f, pc),
                                });
                            };
                            slots[base + dst as usize] = Slot(result as u64);
                            pc += 1;
                            if pc == end {
                                break;
                            }
                            current = stream.word(pc);
                        }
                        debit(&mut fuel, budget, (pc - here - 1) as u64);
                    }
                    AddMove => {
                        let value = Slot(
                            (slots[l].0 as i64)
                                .checked_add(slots[r].0 as i64)
                                .ok_or_else(|| fail(Overflow))? as u64,
                        );
                        slots[d] = value;
                        if fuel.min(*budget) != 0 {
                            debit(&mut fuel, budget, 1);
                            slots[base + stream.word(pc).1 as usize] = value;
                            pc += 1;
                        }
                    }
                    Lt | LtBranch | UnsignedLt | UnsignedLtBranch => {
                        let lt = if matches!(op, UnsignedLt | UnsignedLtBranch) {
                            slots[l].0 < slots[r].0
                        } else {
                            (slots[l].0 as i64) < (slots[r].0 as i64)
                        };
                        slots[d] = Slot(lt as u64);
                        if matches!(op, LtBranch | UnsignedLtBranch) && fuel.min(*budget) != 0 {
                            debit(&mut fuel, budget, 1);
                            pc = if lt {
                                pc + 1
                            } else {
                                stream.word(pc).2 as usize
                            };
                        }
                    }
                    Eq | Ne => {
                        slots[d] = Slot(((slots[l].0 == slots[r].0) == matches!(op, Eq)) as u64)
                    }
                    Div => {
                        let (x, y) = (slots[l].0 as i64, slots[r].0 as i64);
                        if y == 0 {
                            return Err(fail(DivisionByZero));
                        }
                        let n = x.checked_div(y);
                        slots[d] = Slot(n.ok_or_else(|| fail(Overflow))? as u64)
                    }
                    Neg => {
                        slots[d] = Slot(
                            (slots[l].0 as i64)
                                .checked_neg()
                                .ok_or_else(|| fail(Overflow))? as u64,
                        )
                    }
                    Convert => {
                        let Op::Convert(dst, src) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        let input = f.regs[src].number_from_bits(slots[l].0).unwrap();
                        slots[d] =
                            Slot::encode(numeric::convert(input, f.regs[dst]).map_err(fail)?);
                    }
                    Single(bin) => slots[d] = Slot(numeric::single(bin, slots[l].0, slots[r].0)),
                    SingleNeg => slots[d] = Slot(slots[l].0 ^ (1 << 31)),
                    AddN(w) | AddMoveN(w) | SubN(w) | MulN(w) | DivN(w) | NegN(w) => {
                        let value = Slot(w.arithmetic(op, slots[l].0, slots[r].0).map_err(fail)?);
                        slots[d] = value;
                        if matches!(op, AddMoveN(_)) && fuel.min(*budget) != 0 {
                            debit(&mut fuel, budget, 1);
                            slots[base + stream.word(pc).1 as usize] = value;
                            pc += 1;
                        }
                    }
                    FNeg => slots[d] = Slot(slots[l].0 ^ (1 << 63)),
                    ToFloat => slots[d] = Slot((slots[l].0 as i64 as f64).to_bits()),
                    ToInt => {
                        let x = f64::from_bits(slots[l].0);
                        if !(-9223372036854775808.0..9223372036854775808.0).contains(&x) {
                            return Err(fail(Overflow));
                        }
                        slots[d] = Slot(x as i64 as u64)
                    }
                    FAdd | FSub | FMul | FDiv | FLt | FEq | FNe => {
                        let (x, y) = (f64::from_bits(slots[l].0), f64::from_bits(slots[r].0));
                        let v = match op {
                            FLt => Slot((x < y) as u64),
                            FEq => Slot((x == y) as u64),
                            FNe => Slot((x != y) as u64),
                            _ => {
                                let n = match op {
                                    FAdd => x + y,
                                    FSub => x - y,
                                    FMul => x * y,
                                    _ => x / y,
                                };
                                Slot(if n.is_nan() {
                                    f64::NAN.to_bits()
                                } else {
                                    n.to_bits()
                                })
                            }
                        };
                        slots[d] = v;
                    }
                    TextEq | TextNe => {
                        let Op::Binary(_, _, reg, _) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        let h = &self.runtime.heap;
                        let x = h.resolve(slots[l].0, f.regs[reg]).map_err(fail)?;
                        let y = h.resolve(slots[r].0, f.regs[reg]).map_err(fail)?;
                        let left = h.as_bytes(x).map_err(fail)?;
                        charge(&mut fuel, left.len().max(1))?;
                        slots[d] = Slot(
                            ((left == h.as_bytes(y).map_err(fail)?) == matches!(op, TextEq)) as u64,
                        )
                    }
                    Jump => pc = a as usize,
                    Branch => {
                        if slots[d].0 == 0 {
                            pc = b as usize
                        }
                    }
                    Literal => {
                        let Op::Native(_, crate::Native::Literal(t, ref bytes), _) =
                            *source_map.payload(f, here)
                        else {
                            unreachable!()
                        };
                        fuel = fuel
                            .checked_sub(bytes.len() as u64)
                            .ok_or_else(|| fail(OutOfFuel))?;
                        slots[d] = Slot::encode(
                            self.runtime
                                .heap
                                .bytecode_literal(
                                    heap::LiteralSite {
                                        module: types.identity(),
                                        function: id,
                                        instruction: here,
                                    },
                                    t,
                                    bytes,
                                )
                                .map_err(fail)?,
                        );
                    }
                    Concat | Indexed => {
                        let Op::Native(_, _, ref regs) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        let t = f.regs[regs[0]];
                        let h = &mut self.runtime.heap;
                        let from_bits = |bits| {
                            Value::Ref(
                                Handle::from_bits(bits, h.identity(), t)
                                    .expect("verified string operation"),
                            )
                        };
                        let left = from_bits(slots[l].0);
                        let result = if matches!(op, Concat) {
                            let right = from_bits(slots[r].0);
                            let len = h.as_bytes(left).map_err(fail)?.len()
                                + h.as_bytes(right).map_err(fail)?.len();
                            fuel = fuel
                                .checked_sub(1 + len as u64)
                                .ok_or_else(|| fail(OutOfFuel))?;
                            h.copy_bytes(t, &[left, right]).map_err(fail)?
                        } else {
                            fuel = fuel.checked_sub(1).ok_or_else(|| fail(OutOfFuel))?;
                            let index = usize::try_from(slots[r].0).map_err(|_| fail(Bounds))?;
                            h.byte_at(left, index).map_err(fail)?
                        };
                        slots[d] = Slot::encode(result);
                    }
                    FixedGet => {
                        let Op::Native(target, _, ref regs) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        let len = types.variant(f.regs[regs[0]], 0).unwrap().fields.len();
                        let i = usize::try_from(slots[r].0)
                            .ok()
                            .filter(|&i| i < len)
                            .ok_or_else(|| fail(Bounds))?;
                        let w = width(target);
                        charge(&mut fuel, w)?;
                        let start = l + 1 + i * w;
                        slots.copy_within(start..start + w, d);
                    }
                    BitAnd | BitOr | BitXor => {
                        fuel = fuel.checked_sub(1).ok_or_else(|| fail(OutOfFuel))?;
                        // No allocations or new roots between bit operations.
                        // Following a collection retain each subsequent GC poll.
                        let mut current = word;
                        loop {
                            let Word(kind, dst, left, right) = current;
                            let x = slots[base + left as usize].0;
                            let y = slots[base + right as usize].0;
                            slots[base + dst as usize] = Slot(match kind {
                                BitAnd => x & y,
                                BitOr => x | y,
                                _ => x ^ y,
                            });
                            if *budget == 0 || fuel == 0 {
                                break;
                            }
                            match stream.word(pc) {
                                next @ Word(BitAnd | BitOr | BitXor, ..)
                                    if !collect_now && fuel >= 2 =>
                                {
                                    current = next;
                                    fuel -= 2;
                                    *budget -= 1;
                                    pc += 1;
                                }
                                Word(Move, to, from, 1) => {
                                    slots[base + to as usize] = slots[base + from as usize];
                                    debit(&mut fuel, budget, 1);
                                    pc += 1;
                                    break;
                                }
                                _ => break,
                            }
                        }
                    }
                    MapGetI64 => {
                        if !cfg!(feature = "collections") {
                            return Err(fail(PermissionDenied));
                        }
                        let v = self
                            .runtime
                            .heap
                            .get_i64_key(slots[l].0, slots[r].0 as i64, &mut fuel)
                            .map_err(fail)?;
                        slots[d] = Slot::encode(v);
                    }
                    ArrayGet => {
                        fuel = fuel.checked_sub(1).ok_or_else(|| fail(OutOfFuel))?;
                        let index = usize::try_from(slots[r].0).map_err(|_| fail(Bounds))?;
                        let v = self
                            .runtime
                            .heap
                            .array_get(slots[l].0, index)
                            .map_err(fail)?;
                        // A scalar read returned immediately is already a
                        // tagged host value. Avoid the encode/decode round trip.
                        if top == 0
                            && used.group.count == 0
                            && fuel.min(*budget) > 0
                            && matches!(stream.word(pc),Word(Return,src,1,_) if src==a)
                            && v.ty() == f.result
                            && (f.result.is_numeric() || f.result == Type::Bool)
                        {
                            return Ok(Step::Returned(v));
                        }
                        slots[d] = Slot::encode(v);
                    }
                    IntegerSlice => {
                        let Op::Native(_, crate::Native::Array(ty), _) =
                            *source_map.payload(f, here)
                        else {
                            unreachable!()
                        };
                        fuel = fuel.checked_sub(1).ok_or_else(|| fail(OutOfFuel))?;
                        let items = slots[l..l + c as usize]
                            .iter()
                            .map(|v| Value::I64(v.0 as i64));
                        slots[d] =
                            Slot::encode(self.runtime.heap.scalar_array(ty, items).map_err(fail)?);
                        if fuel.min(*budget) > 0
                            && let Word(Move, target, src, 1) = stream.word(pc)
                            && src == a
                        {
                            slots[base + target as usize] = slots[d];
                            pc += 1;
                            debit(&mut fuel, budget, 1);
                        }
                    }
                    ScalarArray => {
                        let Op::Native(_, crate::Native::Array(ty), ref regs) =
                            *source_map.payload(f, here)
                        else {
                            unreachable!()
                        };
                        fuel = fuel.checked_sub(1).ok_or_else(|| fail(OutOfFuel))?;
                        let elem = f.regs[regs[0]];
                        let items = regs.iter().map(|&r| {
                            let bits = slots[at(r)].0;
                            if elem == Type::Bool {
                                Value::Bool(bits != 0)
                            } else {
                                elem.number_from_bits(bits).unwrap()
                            }
                        });
                        slots[d] =
                            Slot::encode(self.runtime.heap.scalar_array(ty, items).map_err(fail)?);
                    }
                    SmallArray => {
                        let Op::Native(_, crate::Native::Array(ty), ref regs) =
                            *source_map.payload(f, here)
                        else {
                            unreachable!()
                        };
                        for &reg in regs {
                            charge(&mut fuel, width(reg))?;
                        }
                        let mut items = arrayvec::ArrayVec::<_, 4>::new();
                        for &reg in regs {
                            items.push(
                                load_value(&mut self.runtime, types, slots, at(reg), f.regs[reg])
                                    .map_err(fail)?,
                            );
                        }
                        // Word selection already checked the array's signature.
                        // Charge the same argument payloads as generic dispatch.
                        let cost = items
                            .iter()
                            .try_fold(1u64, |total, &item| {
                                total
                                    .checked_add(native::argument_cost(&self.runtime.heap, item)?)
                                    .ok_or(OutOfFuel)
                            })
                            .map_err(fail)?;
                        fuel = fuel.checked_sub(cost).ok_or_else(|| fail(OutOfFuel))?;
                        let array = self.runtime.heap.insert_values(ty, &items).map_err(fail)?;
                        slots[d] = Slot::encode(array);
                    }
                    // Verification fixes these signatures. Preserve the native
                    // payload charges, GC safe points and one PC per operation.
                    RefPlain => {
                        let ty = types.decode_type(c as u64).unwrap();
                        let width = types.width(ty);
                        fuel = fuel
                            .checked_sub(width as u64 + 1)
                            .ok_or_else(|| fail(OutOfFuel))?;
                        let heap = &mut self.runtime.heap;
                        if let Ok(data) = heap.plain_fields(slots[l].0, ty) {
                            store_fields(slots, d, width, data).map_err(fail)?;
                        } else {
                            let value = heap
                                .path_value(types, slots[l].0, None, &mut fuel)
                                .map_err(fail)?;
                            store_value(heap, types, slots, d, value).map_err(fail)?;
                        }
                    }
                    SetField => {
                        charge(&mut fuel, c as usize)?;
                        slots.copy_within(l..l + c as usize, d);
                    }
                    RefLoadField | RefStoreField | RefGet | RefSet | ClosureIs | Capture => {
                        let Op::Native(target, ref n, ref regs) = *source_map.payload(f, here)
                        else {
                            unreachable!()
                        };
                        let v = slots[l]
                            .decode(f.regs[regs[0]], types, self.runtime.heap.identity())
                            .map_err(fail)?;
                        let value = match op {
                            RefLoadField | RefStoreField => {
                                fuel = fuel.checked_sub(2).ok_or_else(|| fail(OutOfFuel))?;
                                let write = if op == RefStoreField {
                                    Some(
                                        slots[at(regs[1])]
                                            .decode(
                                                f.regs[regs[1]],
                                                types,
                                                self.runtime.heap.identity(),
                                            )
                                            .map_err(fail)?,
                                    )
                                } else {
                                    None
                                };
                                self.runtime
                                    .heap
                                    .scalar_field(types, v, c as usize, write, &mut fuel)
                                    .map_err(fail)?
                            }
                            RefGet => {
                                charge(&mut fuel, c as usize)?;
                                fuel = fuel.checked_sub(2).ok_or_else(|| fail(OutOfFuel))?;
                                self.runtime
                                    .heap
                                    .read_reference(types, v, &mut fuel)
                                    .map_err(fail)?
                            }
                            RefSet => {
                                let ty = f.regs[regs[1]];
                                charge(&mut fuel, width(regs[1]))?;
                                if types.inline(ty) {
                                    fuel = fuel
                                        .checked_sub(2 + width(regs[1]) as u64)
                                        .ok_or_else(|| fail(OutOfFuel))?;
                                    let owner = self.runtime.heap.identity();
                                    self.runtime
                                        .with_inline(
                                            types,
                                            ty,
                                            |i, t| slots[r + i].decode(t, types, owner),
                                            |h, data| {
                                                if h.values(v)?.len() == 1 {
                                                    return h.set_inline(v, ty, data);
                                                }
                                                let value = h.insert_values(ty, data)?;
                                                h.write_reference(types, v, value, &mut fuel)
                                            },
                                        )
                                        .map_err(fail)?;
                                } else {
                                    let x = load_value(&mut self.runtime, types, slots, r, ty)
                                        .map_err(fail)?;
                                    let cost = crate::native::argument_cost(&self.runtime.heap, x)
                                        .map_err(fail)?;
                                    fuel = fuel
                                        .checked_sub(2 + cost)
                                        .ok_or_else(|| fail(OutOfFuel))?;
                                    self.runtime
                                        .heap
                                        .write_reference(types, v, x, &mut fuel)
                                        .map_err(fail)?;
                                }
                                Value::Bool(true)
                            }
                            ClosureIs => {
                                fuel = fuel.checked_sub(2).ok_or_else(|| fail(OutOfFuel))?;
                                Value::Bool(
                                    self.runtime.heap.closure_is(v, c as usize).map_err(fail)?,
                                )
                            }
                            Capture => {
                                let crate::Native::Capture(site, _) = n else {
                                    unreachable!()
                                };
                                charge(&mut fuel, width(target))?;
                                fuel = fuel.checked_sub(2).ok_or_else(|| fail(OutOfFuel))?;
                                self.runtime
                                    .heap
                                    .capture(v, *site, c as usize)
                                    .map_err(fail)?
                            }
                            _ => unreachable!(),
                        };
                        if value.ty() != f.regs[target] {
                            return Err(fail(SignatureMismatch));
                        }
                        self.runtime.heap.validate(types, value).map_err(fail)?;
                        store_value(&self.runtime.heap, types, slots, d, value).map_err(fail)?;
                    }
                    Select | Spawn | Yield if !cfg!(feature = "tasks") => {
                        return Err(fail(PermissionDenied));
                    }
                    Select => {
                        let Op::Select(ref cases, fallback) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        if !used.observe
                            && cases
                                .iter()
                                .any(|c| matches!(c.import, crate::Native::Suspend(..)))
                        {
                            return Err(fail(WouldBlock));
                        }
                        let site = (id, here);
                        let cursor = self.select_cursors.get(&site).copied().unwrap_or(0);
                        let mut selection = select::Selection {
                            runtime: &mut self.runtime,
                            types,
                            slots,
                            base,
                            layout,
                            f,
                            top,
                            group: &mut used.group,
                            frames: self.frames,
                            cursors: &mut self.select_cursors,
                            fuel: &mut fuel,
                        };
                        match selection.start(cases, cursor, fallback.is_some(), waker)? {
                            select::Outcome::Selected(choice) => {
                                self.select_cursors.insert(site, choice.index + 1);
                                pc = choice.target;
                            }
                            select::Outcome::Default => pc = fallback.unwrap(),
                            select::Outcome::Blocked => {
                                self.frames[top] = Frame {
                                    id,
                                    pc: here,
                                    base,
                                    dest,
                                };
                                if let Some(step) = used.schedule(&mut top, fuel).map_err(fail)? {
                                    return Ok(step);
                                }
                                continue 'frame;
                            }
                            select::Outcome::Cancelled => {
                                used.cancel_lane(
                                    used.group.current,
                                    &mut self.runtime,
                                    types,
                                    self.frames,
                                    slots,
                                    &mut self.select_cursors,
                                )
                                .map_err(fail)?;
                                if let Some(step) = used.schedule(&mut top, fuel).map_err(fail)? {
                                    return Ok(step);
                                }
                                continue 'frame;
                            }
                            select::Outcome::Pending(request) => {
                                self.frames[top] = Frame {
                                    id,
                                    pc: here,
                                    base,
                                    dest,
                                };
                                return Ok(used.pending(request, top, fuel));
                            }
                        }
                    }
                    Native => {
                        let Op::Native(target, ref n, ref regs) = *source_map.payload(f, here)
                        else {
                            unreachable!()
                        };
                        for &s in regs {
                            charge(&mut fuel, width(s))?
                        }
                        charge(&mut fuel, width(target))?;
                        if matches!(
                            n,
                            crate::Native::ScopeBegin
                                | crate::Native::ScopeEnd
                                | crate::Native::CancelTask
                        ) && !cfg!(feature = "tasks")
                        {
                            return Err(fail(PermissionDenied));
                        }
                        if matches!(n, crate::Native::ScopeBegin | crate::Native::ScopeEnd) {
                            if matches!(n, crate::Native::ScopeBegin) {
                                used.group.enter_scope(top).map_err(fail)?;
                            } else if !used.group.leave_scope(top).map_err(fail)? {
                                self.frames[top] = Frame {
                                    id,
                                    pc: here,
                                    base,
                                    dest,
                                };
                                if let Some(step) = used.schedule(&mut top, fuel).map_err(fail)? {
                                    return Ok(step);
                                }
                                continue 'frame;
                            }
                            slots[at(target)] = Slot::encode(Value::Bool(true));
                            continue;
                        }
                        if matches!(n, crate::Native::CancelTask) {
                            let h = used
                                .group
                                .handles
                                .iter_mut()
                                .find(|h| h.top == top && h.reg == regs[0])
                                .ok_or_else(|| fail(InvalidHandle))?;
                            if let Some(lane) = h.child {
                                used.cancel_lane(
                                    lane,
                                    &mut self.runtime,
                                    types,
                                    self.frames,
                                    slots,
                                    &mut self.select_cursors,
                                )
                                .map_err(fail)?;
                            } else if matches!(h.state, Some(Err(_))) {
                                h.state = None;
                                h.cancelled = true;
                            } else if !h.cancelled && h.state.is_none() {
                                return Err(fail(InvalidHandle));
                            }
                            let value = self
                                .runtime
                                .heap
                                .pack(types, f.regs[target], 0, &[])
                                .map_err(fail)?;
                            store_value(&self.runtime.heap, types, slots, at(target), value)
                                .map_err(fail)?;
                            continue;
                        }
                        // A pending host task in a structured scope must finish
                        // even if the script leaves without consuming its result.
                        if cfg!(feature = "tasks") && matches!(n, crate::Native::Cancel) {
                            let g = &mut used.group;
                            slots[at(target)] = Slot::encode(Value::Bool(false));
                            if let Some(i) = g
                                .handles
                                .iter()
                                .position(|h| h.top == top && h.reg == regs[0])
                            {
                                let h = g.handles.remove(i);
                                if let Some(Err((request, future))) = h.state
                                    && g.scopes.iter().any(|s| {
                                        s.lane == g.current || s.children & (1 << g.current) != 0
                                    })
                                {
                                    charge(&mut fuel, types.width(h.ty))?;
                                    self.frames[top] = Frame { id, pc, base, dest };
                                    g.parked
                                        .try_push(Parked {
                                            id: request,
                                            choice: None,
                                            future,
                                            lane: g.current,
                                            top,
                                            dest: None,
                                            ty: h.ty,
                                            span: h.span,
                                        })
                                        .map_err(|_| fail(TaskLimit))?;
                                    return Ok(used.pending(request, top, fuel));
                                }
                            }
                            continue;
                        }
                        let invoke = |args: &mut [Value]| {
                            for (v, &s) in args.iter_mut().zip(regs) {
                                *v = load_value(&mut self.runtime, types, slots, at(s), f.regs[s])?;
                            }
                            if let crate::Native::Channel(ty) = n {
                                if !cfg!(feature = "tasks") {
                                    return Err(PermissionDenied);
                                }
                                let Value::I64(capacity) = args[0] else {
                                    return Err(SignatureMismatch);
                                };
                                let capacity = usize::try_from(capacity).map_err(|_| Bounds)?;
                                fuel = fuel.checked_sub(capacity as u64).ok_or(OutOfFuel)?;
                                return self.runtime.heap.channel(*ty, capacity).map(Ok);
                            }
                            if matches!(n, crate::Native::ChannelClose) {
                                if !cfg!(feature = "tasks") {
                                    return Err(PermissionDenied);
                                }
                                let mut scheduler = local::Scheduler {
                                    group: &mut used.group,
                                    frames: self.frames,
                                    slots,
                                    heap: &mut self.runtime.heap,
                                    types,
                                    cursors: &mut self.select_cursors,
                                };
                                scheduler.close(args[0])?;
                                return self
                                    .runtime
                                    .heap
                                    .pack(types, f.regs[target], 0, &[])
                                    .map(Ok);
                            }
                            if cfg!(feature = "tasks")
                                && let crate::Native::Start(name, _, ty) = n
                            {
                                if !used.observe {
                                    return Err(WouldBlock);
                                }
                                let g = &mut used.group;
                                if g.handles.len() >= MAX_TASKS {
                                    return Err(TaskLimit);
                                }
                                if g.handles.iter().any(|h| h.top == top && h.reg == target) {
                                    return Err(InvalidHandle);
                                }
                                let state =
                                    Some(self.runtime.start_request(types, name, args, &mut fuel)?);
                                g.handles.push(select::Bound {
                                    cancelled: false,
                                    top,
                                    reg: target,
                                    ty: *ty,
                                    state,
                                    child: None,
                                    lane: g.current,
                                    span: source_map.span(f, here),
                                });
                                return Ok(Ok(Value::Bool(true)));
                            }
                            if cfg!(feature = "tasks")
                                && let crate::Native::Suspend(name, ..) = n
                            {
                                if !used.observe {
                                    return Err(WouldBlock);
                                }
                                self.runtime.start_request(types, name, args, &mut fuel)
                            } else {
                                self.runtime
                                    .invoke_scoped_at(
                                        types,
                                        n,
                                        args,
                                        &mut fuel,
                                        (&mut used.cleanups, top),
                                        CallPath {
                                            callers: &self.frames[bottom..top],
                                            current: CallSite {
                                                function: id,
                                                instruction: here,
                                            },
                                        },
                                    )
                                    .map(Ok)
                            }
                        };
                        let v = with_args(regs.len(), invoke).map_err(fail)?;
                        match v {
                            Ok(value) => store_value(&self.runtime.heap, types, slots, d, value)
                                .map_err(fail)?,
                            Err((request, future)) => {
                                self.frames[top] = Frame { id, pc, base, dest };
                                let g = &mut used.group;
                                g.parked
                                    .try_push(Parked {
                                        id: request,
                                        choice: None,
                                        future,
                                        lane: g.current,
                                        top,
                                        dest: Some(d),
                                        ty: f.regs[target],
                                        span: source_map.span(f, here),
                                    })
                                    .map_err(|_| fail(TaskLimit))?;
                                return Ok(used.pending(request, top, fuel));
                            }
                        }
                    }
                    Pack => {
                        let Op::Pack(_, _, ref regs) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        charge(&mut fuel, c as usize)?;
                        slots[d..d + c as usize].fill(Slot::default());
                        slots[d] = Slot(b as u64);
                        let mut to = d + 1;
                        for &s in regs {
                            slots.copy_within(at(s)..at(s) + width(s), to);
                            to += width(s);
                        }
                    }
                    InterfaceDispatch => {
                        let tag = slots[l].0;
                        let table = &stream.dispatch[c as usize..];
                        // Already paid for the first Is. If either budget runs
                        // out mid-chain, take that one step normally so pause
                        // and failure locations remain exact.
                        if tag < u64::from(table[0]) && 2 * tag < fuel.min(*budget) {
                            debit(&mut fuel, budget, 2 * tag + 1);
                            slots[d] = Slot(1);
                            pc = usize::from(table[1 + tag as usize]);
                        } else {
                            slots[d] = Slot(u64::from(tag == 0));
                        }
                    }
                    Is => slots[d] = Slot((slots[l].0 == c as u64) as u64),
                    ReadSlot => {
                        if slots[l].0 != u64::from(c >> 8) {
                            return Err(fail(InvalidVariant));
                        }
                        slots[d] = slots[l + usize::from(c & 255)];
                    }
                    Read => {
                        if slots[l].0 != c as u64 {
                            return Err(fail(InvalidVariant));
                        }
                        let Op::Read(target, s, tag, k) = *source_map.payload(f, here) else {
                            unreachable!()
                        };
                        let start = l + types.field(f.regs[s], tag, k).unwrap().0;
                        charge(&mut fuel, width(target))?;
                        slots.copy_within(start..start + width(target), d);
                    }
                    Invalid => return Err(fail(InvalidVariant)),
                    CallOne | Call => {
                        let (callee, args) = if op == CallOne {
                            (b as usize, None)
                        } else {
                            let Op::Call(_, callee, ref regs) = *source_map.payload(f, here) else {
                                unreachable!()
                            };
                            (callee, Some(regs))
                        };
                        if top + 1 >= frame_end {
                            return Err(fail(StackLimit));
                        }
                        let next = base + layout.size;
                        let end = next
                            .checked_add(layouts[callee].size)
                            .filter(|&n| n <= slot_end)
                            .ok_or_else(|| fail(SlotLimit))?;
                        if let Some(regs) = args {
                            // An arithmetic leaf returns after two instructions.
                            // Fall through on overflow to keep the callee span.
                            if let Some(op) = self.module.streams[callee].pair
                                && fuel.min(*budget) >= 2
                                && !(self.auto_gc && self.runtime.heap.should_collect())
                            {
                                let x = slots[at(regs[0])].0 as i64;
                                let y = slots[at(regs[1])].0 as i64;
                                if let Some(z) = match op {
                                    Bin::Add => x.checked_add(y),
                                    Bin::Mul => x.checked_mul(y),
                                    Bin::Sub => x.checked_sub(y),
                                    _ => unreachable!(),
                                } {
                                    slots[d] = Slot(z as u64);
                                    debit(&mut fuel, budget, 2);
                                    continue;
                                }
                            }
                            for &s in regs {
                                charge(&mut fuel, width(s))?
                            }
                            for (i, &s) in regs.iter().enumerate() {
                                slots.copy_within(
                                    at(s)..at(s) + width(s),
                                    next + layouts[callee].offsets[i],
                                );
                            }
                        } else {
                            // Parameters are pinned in declaration order, so the
                            // single one-slot parameter always starts at offset 0.
                            if fuel.min(*budget) >= 4
                                && self.module.streams[callee]
                                    .return_below
                                    .is_some_and(|n| (slots[r].0 as i64) < i64::from(n))
                            {
                                slots[d] = slots[r];
                                debit(&mut fuel, budget, 4);
                                continue;
                            }
                            // Keep frame/slot checks, instruction budgets and GC safe points.
                            // Overflow takes the original path for the exact source span.
                            if let Some(leaf) = self.module.streams[callee].leaf
                                && !(self.auto_gc && self.runtime.heap.should_collect())
                            {
                                use bytecode::Leaf;
                                let x = slots[r].0 as i64;
                                let (cost, value) = match leaf {
                                    Leaf::Identity => (1, Some(x)),
                                    Leaf::Square => (2, x.checked_mul(x)),
                                    Leaf::Offset(k) => (3, x.checked_add(k)),
                                };
                                if let Some(v) = value
                                    && fuel.min(*budget) >= cost
                                {
                                    slots[d] = Slot(v as u64);
                                    debit(&mut fuel, budget, cost);
                                    continue;
                                }
                            }
                            slots[next] = slots[r];
                        }
                        self.frames[top].pc = pc;
                        top += 1;
                        self.frames[top] = Frame {
                            id: callee,
                            pc: 0,
                            base: next,
                            dest: d,
                        };
                        used.frames = used.frames.max(top + 1);
                        used.slots = used.slots.max(end);
                        if id != callee {
                            continue 'frame;
                        }
                        base = next;
                        dest = d;
                        pc = 0;
                    }
                    Spawn => {
                        let (child, args, marker) = match *source_map.payload(f, here) {
                            Op::Spawn(child, ref args) => (child, args, None),
                            Op::Fork(r, child, ref args) => (child, args, Some(r)),
                            _ => unreachable!(),
                        };
                        let group = &mut used.group;
                        if group.count == 0 {
                            // Partition lazily so ordinary calls retain their full workspace.
                            let max_width = layouts.iter().map(|l| l.size).max().unwrap().max(1);
                            group.count = self
                                .task_limit
                                .min(self.frames.len() / (top + 1))
                                .min(slots.len() / (base + layout.size).max(max_width));
                            if self.task_limit == 1 {
                                return Err(fail(TaskLimit));
                            }
                            if self.frames.len() / (top + 1) < 2 {
                                return Err(fail(StackLimit));
                            }
                            if group.count < 2 {
                                return Err(fail(SlotLimit));
                            }
                            group.frames = self.frames.len() / group.count;
                            group.slots = slots.len() / group.count;
                        }
                        let lane = group.free_lane().ok_or_else(|| fail(TaskLimit))?;
                        let start = lane * group.slots;
                        let first = lane * group.frames;
                        for &arg in args {
                            fuel = fuel
                                .checked_sub(width(arg) as u64)
                                .ok_or_else(|| fail(OutOfFuel))?;
                        }
                        for (i, &arg) in args.iter().enumerate() {
                            slots.copy_within(
                                at(arg)..at(arg) + width(arg),
                                start + layouts[child].offsets[i],
                            );
                        }
                        if let Some(reg) = marker {
                            if group.handles.len() >= MAX_TASKS {
                                return Err(fail(TaskLimit));
                            }
                            if group.handles.iter().any(|h| h.top == top && h.reg == reg) {
                                return Err(fail(InvalidHandle));
                            }
                            group
                                .handles
                                .try_reserve(1)
                                .map_err(|_| fail(OutOfMemory))?;
                            group.handles.push(select::Bound {
                                cancelled: false,
                                lane: group.current,
                                top,
                                reg,
                                span: source_map.span(f, here),
                                ty: functions[child].result,
                                state: None,
                                child: Some(lane),
                            });
                            slots[at(reg)] = Slot::encode(Value::Bool(true));
                        }
                        self.frames[first] = Frame {
                            id: child,
                            pc: 0,
                            base: start,
                            dest: 0,
                        };
                        used.frames = used.frames.max(first + 1);
                        used.slots = used.slots.max(start + layouts[child].size);
                        group.spawned(lane);
                        group.ready.push((lane, first));
                        self.frames[top] = Frame { id, pc, base, dest };
                        continue 'frame;
                    }
                    Yield => {
                        let source = match *source_map.payload(f, here) {
                            Op::Yield(source) => source,
                            Op::Exchange(d, source) => {
                                if !used.observe {
                                    return Err(fail(Trap::WouldBlock));
                                }
                                charge(&mut fuel, width(d))?;
                                // Save the absolute destination before rotating runnable lanes.
                                used.reply = Some(YieldInput {
                                    dest: at(d),
                                    ty: f.regs[d],
                                    span: source_map.span(f, here),
                                });
                                source
                            }
                            _ => unreachable!(),
                        };
                        if let Some(r) = source {
                            charge(&mut fuel, width(r))?;
                        }
                        if used.observe || !used.group.ready.is_empty() {
                            let value = if used.observe {
                                source
                                    .map(|r| {
                                        load_value(
                                            &mut self.runtime,
                                            types,
                                            slots,
                                            at(r),
                                            f.regs[r],
                                        )
                                    })
                                    .transpose()
                                    .map_err(fail)?
                            } else {
                                None
                            };
                            self.frames[top] = Frame { id, pc, base, dest };
                            if !used.group.ready.is_empty() {
                                used.group.ready.push((used.group.current, top));
                                top = used.group.next();
                            }
                            if used.observe {
                                used.paused = Some((top, fuel));
                                return Ok(Step::Yielded(value));
                            }
                            continue 'frame;
                        }
                    }
                    Return => {
                        if used.group.scopes.iter().any(|s| s.top == top)
                            || used.cleanups.has_frame(top)
                            || used.group.handles.iter().any(|h| h.top == top)
                        {
                            return Err(fail(Trap::InvalidHandle));
                        }
                        charge(&mut fuel, b as usize)?;
                        if top == bottom {
                            if let Some(index) = used
                                .group
                                .handles
                                .iter()
                                .position(|h| h.child == Some(used.group.current))
                            {
                                let value =
                                    load_value(&mut self.runtime, types, slots, d, f.result)
                                        .map_err(fail)?;
                                let mut scheduler = local::Scheduler {
                                    group: &mut used.group,
                                    frames: self.frames,
                                    slots,
                                    heap: &mut self.runtime.heap,
                                    types,
                                    cursors: &mut self.select_cursors,
                                };
                                scheduler.complete_child(index, value).map_err(fail)?;
                            }
                            used.group.finished(1 << used.group.current).map_err(fail)?;
                            if used.group.current == 0 && used.group.result.is_none() {
                                let v = load_value(&mut self.runtime, types, slots, d, f.result)
                                    .map_err(fail)?;
                                if stream.read_only_provider {
                                    self.snapshot = ProviderSnapshot::capture(
                                        self.module,
                                        &self.runtime,
                                        id,
                                        initial_fuel,
                                        v,
                                    );
                                }
                                if used.group.ready.is_empty()
                                    && used.group.parked.is_empty()
                                    && used.group.local.is_empty()
                                {
                                    return Ok(Step::Returned(v));
                                }
                                used.group.result = Some(v);
                            }
                            if let Some(step) = used.schedule(&mut top, fuel).map_err(fail)? {
                                return Ok(step);
                            }
                            continue 'frame;
                        }
                        top -= 1;
                        if b == 1 {
                            slots[dest] = slots[d]
                        } else {
                            slots.copy_within(d..d + b as usize, dest)
                        }
                        let parent = self.frames[top];
                        if parent.id != id {
                            continue 'frame;
                        }
                        pc = parent.pc;
                        base = parent.base;
                        dest = parent.dest;
                    }
                }
            }
        }
    }
}

fn with_args<T>(
    count: usize,
    invoke: impl FnOnce(&mut [Value]) -> Result<T, Trap>,
) -> Result<T, Trap> {
    if count <= 4 {
        invoke(&mut [Value::Bool(false); 4][..count])
    } else {
        wide_call(count, invoke)
    }
}

// Keep large scratch arrays out of the dispatcher's native stack frame.
#[inline(never)]
fn wide_call<T>(
    count: usize,
    invoke: impl FnOnce(&mut [Value]) -> Result<T, Trap>,
) -> Result<T, Trap> {
    let mut spill = arrayvec::ArrayVec::<_, MAX_REGS>::new();
    spill.extend(std::iter::repeat_n(Value::Bool(false), count));
    invoke(&mut spill)
}

struct Parked {
    choice: Option<select::Choice>,
    future: Option<HostFuture>,
    id: RequestId,
    lane: usize,
    top: usize,
    dest: Option<usize>,
    ty: Type,
    span: Span,
}
#[derive(Default)]
struct Group {
    scopes: Vec<scope::Scope>,
    descendants: [u32; MAX_TASKS],
    local: Vec<local::Wait>,
    handles: Vec<select::Bound>,
    parked: arrayvec::ArrayVec<Parked, MAX_TASKS>,
    waiting: bool,
    count: usize,
    current: usize,
    frames: usize,
    slots: usize,
    ready: arrayvec::ArrayVec<(usize, usize), MAX_TASKS>,
    result: Option<Value>,
}
impl Group {
    fn bounds(&self, frames: usize, slots: usize) -> (usize, usize, usize) {
        if self.count == 0 {
            return (0, frames, slots);
        }
        (
            self.current * self.frames,
            (self.current + 1) * self.frames,
            (self.current + 1) * self.slots,
        )
    }
    fn free_lane(&self) -> Option<usize> {
        let mut live = 1u32 << self.current;
        for &(lane, _) in &self.ready {
            live |= 1u32 << lane;
        }
        for s in &self.scopes {
            live |= 1 << s.lane;
        }
        for w in &self.local {
            live |= 1u32 << w.lane;
        }
        for p in &self.parked {
            live |= 1u32 << p.lane;
        }
        let lane = live.trailing_ones() as usize;
        (lane < self.count).then_some(lane)
    }
    fn next(&mut self) -> usize {
        let (lane, top) = self.ready.remove(0);
        self.current = lane;
        top
    }
}
/// Only frames belonging to live lanes participate. A returned frame or
/// a vacant task lane may still contain bits from an earlier allocation.
pub(crate) struct StackRoots<'a> {
    module: &'a VerifiedModule,
    frames: &'a [Frame],
    group: &'a Group,
    top: usize,
    slots: &'a [Slot],
}

impl StackRoots<'_> {
    fn active(&self) -> impl Iterator<Item = &Frame> {
        let g = self.group;
        let mut seen = 0u32;
        std::iter::once((g.current, self.top))
            .chain(g.ready.iter().copied())
            .chain(
                g.scopes
                    .iter()
                    .filter(|s| s.waiting)
                    .map(|s| (s.lane, s.top)),
            )
            .chain(g.local.iter().map(|w| (w.lane, w.top)))
            .chain(g.parked.iter().map(|p| (p.lane, p.top)))
            .filter(move |&(lane, _)| {
                let mask = 1u32 << lane;
                let fresh = seen & mask == 0;
                seen |= mask;
                fresh
            })
            .flat_map(|(lane, top)| &self.frames[lane * g.frames..=top])
    }
    pub(crate) fn cost(&self) -> usize {
        self.active().fold(
            self.group.parked.len() + self.group.handles.len() + 2 * self.group.local.len(),
            |cost, frame| {
                cost.saturating_add(1 + self.module.layouts[frame.id].roots.at(frame.pc).1)
            },
        )
    }

    pub(crate) fn values<'b>(
        &'b self,
        owner: HandleOwner,
        pending: &'b mut arrayvec::ArrayVec<(usize, Type), MAX_WIDTH>,
    ) -> impl Iterator<Item = Value> + 'b {
        let types = self.module.registry();
        let mut roots = self.active().flat_map(|frame| {
            let f = &self.module.stored_functions()[frame.id];
            let layout = &self.module.layouts[frame.id];
            layout.roots.at(frame.pc).0.iter().map(move |&r| {
                let r = usize::from(r);
                (frame.base + layout.offsets[r], f.regs[r])
            })
        });
        // Inline payloads overlap between variants. Follow only the active
        // tag, including nested records. Each pending field owns >= one slot.
        std::iter::from_fn(move || {
            loop {
                let (at, ty) = pending.pop().or_else(|| roots.next())?;
                let bits = self.slots[at].0;
                if !types.inline(ty) {
                    if bits >> 32 != 0 {
                        return Handle::from_bits(bits, owner, ty).map(Value::Ref);
                    }
                    continue;
                }
                // Uninitialized registers may still contain unrelated bits.
                if let Ok(tag) = usize::try_from(bits)
                    && let Some(variant) = types.variant(ty, tag)
                {
                    let mut pos = at + 1;
                    for &(_, field) in &variant.fields {
                        if types.references(field) {
                            pending.push((pos, field));
                        }
                        pos += types.width(field);
                    }
                }
            }
        })
        .chain(self.group.handles.iter().filter_map(|h| h.ready()))
        .chain(self.group.local.iter().flat_map(local::Wait::roots))
    }
}

#[derive(Clone, Copy)]
struct YieldInput {
    dest: usize,
    ty: Type,
    span: Span,
}

#[derive(Default)]
struct Usage {
    reply: Option<YieldInput>,
    cleanups: Cleanups,
    group: Group,
    active: Option<(usize, usize)>,
    observe: bool,
    paused: Option<(usize, u64)>,
    frames: usize,
    slots: usize,
}

impl Usage {
    fn schedule(&mut self, top: &mut usize, fuel: u64) -> Result<Option<Step>, Trap> {
        if !self.group.ready.is_empty() {
            *top = self.group.next();
            return Ok(None);
        }
        if !self.group.parked.is_empty() {
            self.group.waiting = true;
            self.paused = Some((*top, fuel));
            return Ok(Some(Step::Waiting));
        }
        if !self.group.local.is_empty() || self.group.scopes.iter().any(|s| s.waiting) {
            return Err(Trap::Deadlock);
        }
        self.group
            .result
            .map(|v| Some(Step::Returned(v)))
            .ok_or(Trap::Deadlock)
    }

    // Both select and a suspended import leave the current lane parked.
    fn pending(&mut self, request: RequestId, top: usize, fuel: u64) -> Step {
        let resume = if self.group.ready.is_empty() {
            self.group.waiting = true;
            top
        } else {
            self.group.next()
        };
        self.paused = Some((resume, fuel));
        Step::Pending(request)
    }
}

fn load_value(
    rt: &mut Runtime,
    types: &Registry,
    slots: &[Slot],
    offset: usize,
    t: Type,
) -> Result<Value, Trap> {
    let owner = rt.heap.identity();
    let decode = |i: usize, ty| slots[offset + i].decode(ty, types, owner);
    if types.inline(t) {
        return rt.import_inline(types, t, decode);
    }
    let v = decode(0, t)?;
    rt.heap.validate(types, v)?;
    Ok(v)
}

#[inline]
fn store_fields(
    slots: &mut [Slot],
    offset: usize,
    width: usize,
    vals: &[Value],
) -> Result<(), Trap> {
    if vals.len() != width {
        return Err(Trap::SignatureMismatch);
    }
    for (s, &x) in slots[offset..].iter_mut().zip(vals) {
        *s = Slot::encode(x)
    }
    Ok(())
}

fn store_value(
    heap: &Heap,
    types: &Registry,
    slots: &mut [Slot],
    offset: usize,
    v: Value,
) -> Result<(), Trap> {
    if types.inline(v.ty()) {
        store_fields(slots, offset, types.width(v.ty()), heap.values(v)?)?;
    } else {
        slots[offset] = Slot::encode(v)
    }
    Ok(())
}
/// Evaluate with no capabilities. Unused imports in unrelated functions
/// need no grants; every executed native operation still checks authority.
pub fn evaluate_closed(
    module: &VerifiedModule,
    name: &str,
    args: &[Value],
    fuel: u64,
) -> Result<Value, Failure> {
    let mut slots = [Slot::default(); 1024];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(module, &mut slots, &mut frames);
    vm.runtime = Runtime::new(Limits {
        objects: 0,
        bytes: 0,
        ..Limits::default()
    });
    vm.run(Entry::Name(name), args, fuel)
}

/// Evaluate a closed initializer without linking unrelated host imports.
/// No capabilities are granted. The result's handles belong to the returned heap.
#[inline(never)]
pub fn evaluate_constant(
    module: &VerifiedModule,
    id: usize,
    fuel: u64,
) -> Result<(Value, Heap<'static>), Failure> {
    let mut slots = [Slot::default(); 1024];
    let mut frames = [Frame::default(); 16];
    let runtime = Runtime::new(Limits {
        objects: 128,
        bytes: 65536,
        ..Limits::default()
    });
    let mut vm = Vm::with_runtime(module, &mut slots, &mut frames, runtime);
    let value = vm.run(Entry::Index(id), &[], fuel)?;
    Ok((value, vm.runtime.heap))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_roots_follow_variant_tags_and_exclude_dead_lanes_and_numeric_aliases() {
        let mut registry = Registry::new("roots", 1);
        let choice = registry.declare("Choice").unwrap();
        let outer = registry.declare("Outer").unwrap();
        let variant = |name: &str, ty| Variant {
            name: name.into(),
            shape: Shape::Tuple,
            fields: vec![("0".into(), ty)],
        };
        registry
            .define(
                choice,
                Kind::Enum(vec![
                    variant("Number", Type::I64),
                    variant("Text", Type::Str),
                ]),
            )
            .unwrap();
        registry
            .define(outer, Kind::Struct(variant("Outer", choice)))
            .unwrap();
        let module = verify_with(
            registry,
            Box::new([Function {
                name: "f".into(),
                params: 3,
                result: outer,
                regs: Box::new([Type::I64, Type::F64, outer]),
                code: Box::new([Instruction {
                    op: Op::Return(2),
                    span: Span::default(),
                }]),
            }]),
        )
        .unwrap();
        let mut rt = Runtime::default();
        let alias = rt.heap.text("not a root").unwrap();
        let kept = rt.heap.text("ready lane").unwrap();
        let stale = rt.heap.text("dead lane").unwrap();
        let mut group = Group {
            count: 3,
            frames: 1,
            slots: 5,
            ..Group::default()
        };
        group.ready.push((1, 1));
        let frames = [0, 5, 10].map(|base| Frame {
            base,
            ..Frame::default()
        });
        let mut slots = [Slot::default(); 15];
        for (lane, (payload, tag)) in [(alias, 0), (kept, 1), (stale, 1)].into_iter().enumerate() {
            let base = lane * 5;
            slots[base] = Slot::encode(alias);
            slots[base + 1] = Slot::encode(alias);
            slots[base + 3] = Slot(tag);
            slots[base + 4] = Slot::encode(payload);
        }
        let scan = StackRoots {
            module: &module,
            frames: &frames,
            group: &group,
            top: 0,
            slots: &slots,
        };
        rt.collect_roots(scan.values(rt.heap.identity(), &mut arrayvec::ArrayVec::new()));
        assert_eq!(rt.heap.live(), 1);
        assert_eq!(rt.heap.as_str(kept), Ok("ready lane"));
        assert_eq!(rt.heap.as_str(alias), Err(Trap::InvalidHandle));
        assert_eq!(rt.heap.as_str(stale), Err(Trap::InvalidHandle));
    }
    #[test]
    fn clear_high_water_mark_on_success_and_trap() {
        let f = Function {
            name: "count".into(),
            params: 1,
            result: Type::I64,
            regs: Box::new([Type::I64, Type::I64, Type::Bool]),
            code: [
                Op::Const(1, Value::I64(1)),
                Op::Binary(2, Bin::Lt, 0, 1),
                Op::JumpIfFalse(2, 4),
                Op::Return(0),
                Op::Binary(0, Bin::Sub, 0, 1),
                Op::Call(0, 0, Box::new([0])),
                Op::Return(0),
            ]
            .into_iter()
            .map(|op| Instruction {
                op,
                span: Span::default(),
            })
            .collect(),
        };
        let m = verify(Box::new([f])).unwrap();
        let mut frames = [Frame::default(); 4];
        let mut slots = [Slot::default(); 12];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        for (n, expected) in [(4, Err(Trap::StackLimit)), (3, Ok(Value::I64(0)))] {
            assert_eq!(
                vm.call("count", &[Value::I64(n)], 100).map_err(|e| e.trap),
                expected
            );
            assert!(vm.slots.iter().all(|slot| slot.0 == Slot::default().0));
            assert!(
                vm.frames
                    .iter()
                    .all(|f| (f.id, f.pc, f.base, f.dest) == (0, 0, 0, 0))
            );
        }
    }
}
