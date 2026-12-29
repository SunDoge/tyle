use super::*;
use crate::heap::View;
use std::{
    collections::BTreeMap,
    io::Write,
    sync::{Arc, Mutex},
};

/// Share one synchronous sink across print and println, including across
/// sessions. The lock covers the complete call and any trailing newline.
pub type OutputWriter = Arc<Mutex<dyn Write + Send>>;

/// Host policy for synchronous output. Manual flushing requires the host
/// to retain the writer and handle errors at its own flush boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFlush {
    Always,
    OnNewline,
    Manual,
}

/// Outcome of one host-scheduled incremental sweep between invocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GcStep {
    Idle,
    Disabled,
    FullRequired,
    Swept { reclaimed: usize },
}

fn container(types: &Registry, t: Type) -> Option<&Kind> {
    Some(&types.descriptor(t)?.kind)
}
/// Opaque, process-unique identity. Late completions cannot resume another task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(usize);
impl RequestId {
    /// Process-unique token for host event queues. Keep the original ID to
    /// complete a request, since arbitrary integers are not request handles.
    pub fn get(self) -> usize {
        self.0
    }
    fn fresh() -> Result<Self, Trap> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map(Self)
            .map_err(|_| Trap::HostError)
    }
}
/// Resolution runs only when the owning task resumes on its executor.
pub type Resolve = Box<dyn FnOnce(&mut Heap) -> Result<Value, Trap> + Send>;
pub(crate) type Request = Result<Value, (RequestId, Option<HostFuture>)>;
pub type HostFuture = std::pin::Pin<Box<dyn Future<Output = Resolve> + Send>>;
pub enum HostResult {
    Future(HostFuture),
    Ready(Value),
    Pending,
}
type SuspendCallback =
    Box<dyn FnMut(&mut Heap, &[Value], RequestId) -> Result<HostResult, Trap> + Send + Sync>;
struct SuspendImport {
    params: Box<[Type]>,
    out: Type,
    cost: u64,
    callback: SuspendCallback,
}
type Callback =
    Box<dyn FnMut(&mut Heap, &[Value], Option<CallPath<'_>>) -> Result<Value, Trap> + Send + Sync>;
enum ImportHandler {
    Immediate {
        callback: Callback,
        requires_site: bool,
    },
    Output {
        writer: OutputWriter,
        newline: bool,
        flush: OutputFlush,
    },
    Batch(u32),
}
impl ImportHandler {
    fn requires_site(&self) -> bool {
        match self {
            Self::Immediate { requires_site, .. } => *requires_site,
            Self::Batch(_) | Self::Output { .. } => true,
        }
    }

    fn immediate(
        &mut self,
        heap: &mut Heap,
        args: &[Value],
        site: Option<CallPath<'_>>,
    ) -> Result<Value, Trap> {
        match self {
            Self::Immediate { callback, .. } => callback(heap, args, site),
            Self::Batch(_) | Self::Output { .. } => Err(Trap::HostError),
        }
    }
}
struct Import {
    params: Box<[Type]>,
    out: Type,
    handler: ImportHandler,
    cost: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub name: String,
    pub input: String,
}
#[derive(Default)]
pub struct Runtime<'a> {
    pub heap: Heap<'a>,
    bound_registry: Option<u32>,
    providers: BTreeMap<Type, Option<Value>>,
    imports: BTreeMap<String, usize>,
    grants: Vec<Import>,
    suspend: BTreeMap<String, SuspendImport>,
    epoch: usize,
    allow_actions: bool,
    suspended: Vec<std::sync::Weak<[Value]>>,
    record: bool,
    batch: Option<HostBatch>,
}
impl<'a> Runtime<'a> {
    fn with_heap(heap: Heap<'a>) -> Self {
        Self {
            heap,
            bound_registry: None,
            providers: BTreeMap::new(),
            imports: BTreeMap::new(),
            grants: Vec::new(),
            suspend: BTreeMap::new(),
            epoch: 0,
            allow_actions: false,
            suspended: Vec::new(),
            record: false,
            batch: None,
        }
    }
    pub fn new(limits: Limits) -> Self {
        Self::with_heap(Heap::new(limits))
    }
    /// Borrow the allocator for the VM payloads, metadata, logs and GC.
    /// A denied allocation returns Trap::OutOfMemory. No fallback is installed.
    pub fn new_in(limits: Limits, allocator: HostAllocator<'a>) -> Self {
        Self::with_heap(Heap::new_in(limits, allocator))
    }
    /// Reserve all fixed partitions up front. The allocator implemented by
    /// stack-allocator is a reference to a FixedBuffer, itself borrowed here.
    pub fn from_buffer<const N: usize>(
        limits: Limits,
        buffer: &'a &'a FixedBuffer<N>,
    ) -> Result<Self, Trap> {
        Ok(Self::with_heap(Heap::from_buffer(limits, buffer)?))
    }
    /// Call between invocations with all surviving host roots. Returns true
    /// when object or payload growth warranted an actual collection.
    #[inline]
    pub fn collect_if_needed(&mut self, roots: &[Value]) -> bool {
        if !self.heap.should_collect() {
            return false;
        }
        self.collect_with_roots(roots.iter().copied(), true);
        true
    }
    /// Run one bounded sweep between calls, even below the automatic
    /// threshold. Never falls back to a full trace. Supply all transient
    /// host roots. The cell cap does not bound root scanning or wall time.
    pub fn gc_step(&mut self, roots: &[Value], cells: usize) -> GcStep {
        let before = self.heap.live();
        if cells == 0 || before == 0 {
            return GcStep::Idle;
        }
        if !self.heap.incremental_enabled() {
            return GcStep::Disabled;
        }
        if !self.heap.can_step() {
            return GcStep::FullRequired;
        }
        self.collect_with_limit(roots.iter().copied(), Some(cells));
        GcStep::Swept {
            reclaimed: before - self.heap.live(),
        }
    }
    pub(crate) fn collect_stack(
        &mut self,
        stack: StackRoots<'_>,
        args: &[Value],
        result: Option<Value>,
        cleanups: &Cleanups,
        fuel: &mut u64,
    ) -> Result<(), Trap> {
        let scan = stack.cost();
        let cost = self
            .heap
            .collection_cost()
            .saturating_add(scan)
            .saturating_add(
                self.suspended
                    .iter()
                    .filter_map(std::sync::Weak::upgrade)
                    .map(|s| s.len())
                    .sum::<usize>(),
            )
            .saturating_add(args.len())
            .saturating_add(
                cleanups
                    .entries
                    .iter()
                    .map(|c| 1 + c.args.len())
                    .sum::<usize>(),
            )
            .saturating_add(usize::from(result.is_some()))
            .saturating_add(self.providers.len())
            .saturating_add(self.batch.as_ref().map_or(0, |batch| batch.values.len()));
        *fuel = fuel.checked_sub(cost as u64).ok_or(Trap::OutOfFuel)?;
        if let Some(p) = &mut self.heap.profile {
            p.stack_scan_units = p.stack_scan_units.saturating_add(scan as u64);
            p.gc_fuel = p.gc_fuel.saturating_add(cost as u64);
        }
        let owner = self.heap.identity();
        let mut pending = arrayvec::ArrayVec::new();
        let candidates = stack.values(owner, &mut pending);
        self.collect_with_roots(
            args.iter()
                .copied()
                .chain(result)
                .chain(candidates)
                .chain(cleanups.entries.iter().flat_map(|c| c.args.iter().copied())),
            true,
        );
        Ok(())
    }
    pub fn collect(&mut self, roots: &[Value]) {
        self.collect_roots(roots.iter().copied())
    }
    /// Include long-lived state and transient host roots without a temporary list.
    pub fn collect_roots(&mut self, roots: impl Iterator<Item = Value>) {
        self.collect_with_roots(roots, false)
    }
    fn collect_with_roots(&mut self, roots: impl Iterator<Item = Value>, scheduled: bool) {
        self.collect_with_limit(
            roots,
            (scheduled && self.heap.can_step()).then_some(usize::MAX),
        );
    }
    fn collect_with_limit(&mut self, roots: impl Iterator<Item = Value>, window: Option<usize>) {
        let tasks: arrayvec::ArrayVec<_, MAX_TASKS> = self
            .suspended
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect();
        self.heap.collect(
            roots
                .chain(tasks.iter().flat_map(|s| s.iter().copied()))
                .chain(self.providers.values().flatten().copied())
                .chain(
                    self.batch
                        .iter()
                        .flat_map(|batch| batch.values.iter().copied()),
                ),
            window,
        )
    }
    // Handles must also invalidate when an embedder replaces the entire
    // Runtime. Exhaustion disables specialization instead of wrapping.
    fn changed(&mut self) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        self.epoch = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .unwrap_or(0);
    }
    // Once a task is active, collect_stack scans its registers and arguments.
    // Remove the queued root set before installing a replacement at suspension.
    pub(crate) fn activate_stack(&mut self, roots: &Arc<[Value]>) {
        self.suspended
            .retain(|s| !std::ptr::eq(s.as_ptr(), Arc::as_ptr(roots)));
    }
    pub(crate) fn register_stack(&mut self, roots: &Arc<[Value]>) -> Result<(), Trap> {
        self.suspended.retain(|s| s.strong_count() != 0);
        if self.suspended.len() >= MAX_TASKS {
            return Err(Trap::TaskLimit);
        }
        self.suspended.push(Arc::downgrade(roots));
        Ok(())
    }
    pub(crate) fn supports_interleaving(&self) -> bool {
        !self.allow_actions && self.batch.is_none()
    }
    pub(crate) fn epoch(&self) -> usize {
        if self.record { 0 } else { self.epoch }
    }
    pub(crate) fn binding(&self, key: &str) -> Option<(usize, u64)> {
        let id = *self.imports.get(key)?;
        (!self.grants[id].handler.requires_site()).then_some((id, self.grants[id].cost))
    }
    #[inline(always)]
    pub(crate) fn call_scalar(
        &mut self,
        types: &Registry,
        id: usize,
        args: &[Value],
    ) -> Result<Value, Trap> {
        let grant = &mut self.grants[id];
        let owner = self.heap.identity();
        let value = grant.handler.immediate(&mut self.heap, args, None)?;
        if owner != self.heap.identity() {
            return Err(Trap::InvalidHandle);
        }
        if value.ty() == grant.out {
            Ok(value)
        } else {
            self.bad_scalar(types, value)
        }
    }
    #[cold]
    fn bad_scalar(&self, types: &Registry, value: Value) -> Result<Value, Trap> {
        self.heap.validate(types, value)?;
        Err(Trap::SignatureMismatch)
    }
    pub fn enable_recording(&mut self) {
        self.record = true
    }
    /// Borrow recorded inputs without materializing host-owned Strings.
    pub fn record_iter(&self) -> impl Iterator<Item = &str> {
        self.heap.record_iter()
    }
    /// Borrow (name, input) pairs without allocating.
    pub fn action_iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.heap.action_iter()
    }
    pub fn records(&self) -> &[String] {
        self.heap.records()
    }
    pub fn allow_actions(&mut self) {
        self.changed();
        self.allow_actions = true
    }
    pub fn actions(&self) -> &[Action] {
        self.heap.actions()
    }
    pub fn provide(&mut self, types: &Registry, value: Value) -> Result<(), Trap> {
        self.heap.validate(types, value)?;
        self.changed();
        self.providers.insert(value.ty(), Some(value));
        Ok(())
    }
    /// Grant a lookup without providing an instance. Missing values use Result.Err.
    pub fn allow_missing(&mut self, types: &Registry, t: Type) -> Result<(), Trap> {
        if !types.valid(t) {
            return Err(Trap::SignatureMismatch);
        }
        self.changed();
        self.providers.insert(t, None);
        Ok(())
    }
    /// Grant only the chosen output stream. No grant is needed when the
    /// module doesn't even mention void. Host IO failures trap synchronously.
    pub fn grant_output(&mut self, types: &Registry, stream: OutputStream, writer: OutputWriter) {
        self.grant_output_with_flush(types, stream, writer, OutputFlush::Always);
    }

    pub fn grant_output_with_flush(
        &mut self,
        types: &Registry,
        stream: OutputStream,
        writer: OutputWriter,
        flush: OutputFlush,
    ) {
        let Some(unit) = types.lookup("void") else {
            return;
        };
        for f in OUTPUT_FUNCTIONS.iter().filter(|f| f.stream == stream) {
            self.grant_inner(
                f.import,
                &[Type::Str],
                unit,
                1,
                ImportHandler::Output {
                    writer: writer.clone(),
                    newline: f.newline,
                    flush,
                },
            );
        }
    }

    pub fn grant(
        &mut self,
        name: &str,
        params: &[Type],
        out: Type,
        cost: u64,
        mut callback: impl FnMut(&mut Heap, &[Value]) -> Result<Value, Trap> + Send + Sync + 'static,
    ) {
        self.grant_inner(
            name,
            params,
            out,
            cost,
            ImportHandler::Immediate {
                requires_site: false,
                callback: Box::new(move |heap, args, _| callback(heap, args)),
            },
        );
    }

    /// Authorize a synchronous import that also observes its bytecode call path.
    /// Direct runtime calls and deferred cleanup have no executing call path.
    pub fn grant_with_site(
        &mut self,
        name: &str,
        params: &[Type],
        out: Type,
        cost: u64,
        mut callback: impl FnMut(&mut Heap, &[Value], CallPath<'_>) -> Result<Value, Trap>
        + Send
        + Sync
        + 'static,
    ) {
        self.grant_inner(
            name,
            params,
            out,
            cost,
            ImportHandler::Immediate {
                requires_site: true,
                callback: Box::new(move |heap, args, site| {
                    callback(heap, args, site.ok_or(Trap::HostError)?)
                }),
            },
        );
    }

    fn grant_inner(
        &mut self,
        name: &str,
        params: &[Type],
        out: Type,
        cost: u64,
        handler: ImportHandler,
    ) {
        self.changed();
        let grant = Import {
            params: params.into(),
            out,
            cost,
            handler,
        };
        if let Some(&i) = self.imports.get(name) {
            self.grants[i] = grant;
        } else {
            self.imports.insert(name.into(), self.grants.len());
            self.grants.push(grant);
        }
    }
    /// Register an ordered command import returning void. Commands are held
    /// until the host consumes a successful batch, with no per-command callback.
    pub fn grant_batched(
        &mut self,
        types: &Registry,
        name: &str,
        params: &[Type],
        cost: u64,
        tag: u32,
    ) -> Result<(), Trap> {
        let out = types.lookup("void").ok_or(Trap::SignatureMismatch)?;
        self.bind_registry(types)?;
        self.grant_inner(name, params, out, cost, ImportHandler::Batch(tag));
        Ok(())
    }

    /// Begin one bounded command batch. A trap discards pending commands.
    pub fn begin_batch(&mut self, max_calls: usize, max_values: usize) -> Result<(), Trap> {
        if self.batch.is_some() {
            return Err(Trap::HostError);
        }
        self.batch = Some(HostBatch::new(max_calls, max_values));
        Ok(())
    }

    /// Consume a batch while its values and heap are borrowed together.
    pub fn finish_batch<R>(
        &mut self,
        read: impl FnOnce(&Heap<'_>, &HostBatch) -> R,
    ) -> Result<R, Trap> {
        let batch = self.batch.take().ok_or(Trap::HostError)?;
        Ok(read(&self.heap, &batch))
    }

    /// Register an explicitly suspending capability. The callback must copy
    /// any request data it needs after returning and must not block the VM.
    pub fn grant_suspend(
        &mut self,
        name: &str,
        params: &[Type],
        out: Type,
        cost: u64,
        callback: impl FnMut(&mut Heap, &[Value], RequestId) -> Result<HostResult, Trap>
        + Send
        + Sync
        + 'static,
    ) {
        self.changed();
        self.suspend.insert(
            name.into(),
            SuspendImport {
                params: params.into(),
                out,
                cost,
                callback: Box::new(callback),
            },
        );
    }
    pub(crate) fn start_request(
        &mut self,
        types: &Registry,
        name: &str,
        args: &[Value],
        fuel: &mut u64,
    ) -> Result<Request, Trap> {
        let grant = self.suspend.get_mut(name).ok_or(Trap::PermissionDenied)?;
        *fuel = fuel.checked_sub(grant.cost).ok_or(Trap::OutOfFuel)?;
        let owner = self.heap.identity();
        let id = RequestId::fresh()?;
        let response = (grant.callback)(&mut self.heap, args, id)?;
        if owner != self.heap.identity() {
            return Err(Trap::InvalidHandle);
        }
        match response {
            HostResult::Pending => Ok(Err((id, None))),
            HostResult::Future(f) => Ok(Err((id, Some(f)))),
            HostResult::Ready(value) => {
                self.heap.validate(types, value)?;
                if value.ty() != grant.out {
                    return Err(Trap::SignatureMismatch);
                }
                Ok(Ok(value))
            }
        }
    }
    /// Generated adapters may retain code for named callbacks. Do not let the
    /// same grants be reused by another module with identical scalar imports.
    pub fn bind_registry(&mut self, types: &Registry) -> Result<(), Trap> {
        self.check_registry(types)?;
        if types.identity() == 0 {
            return Err(Trap::InvalidHandle);
        }
        if self.bound_registry.is_none() {
            self.bound_registry = Some(types.identity());
            self.changed();
        }
        Ok(())
    }
    fn check_registry(&self, types: &Registry) -> Result<(), Trap> {
        if self
            .bound_registry
            .is_some_and(|owner| owner != types.identity())
        {
            return Err(Trap::InvalidHandle);
        }
        Ok(())
    }
    pub fn link(&self, module: &VerifiedModule) -> Result<(), Trap> {
        self.check_links(module).map_err(|e| e.trap)
    }
    pub fn check_links(&self, module: &VerifiedModule) -> Result<(), Failure> {
        if let Some((_, span)) = module.missing_feature() {
            return Err(Failure {
                trap: Trap::PermissionDenied,
                span,
            });
        }
        self.check_registry(module.registry())
            .map_err(|trap| Failure {
                trap,
                span: Span::default(),
            })?;
        for &(id, pc) in &module.imports {
            let f = &module.stored_functions()[id];
            let op = module.source(id).payload(f, pc);
            if let Op::Select(ref cases, _) = *op {
                for c in cases {
                    self.authorize(&c.import)
                        .map_err(|trap| Failure { trap, span: c.span })?;
                }
            }
            if let Op::Native(_, ref n, _) = *op {
                self.authorize(n).map_err(|trap| Failure {
                    trap,
                    span: module.source(id).span(f, pc),
                })?;
            }
        }
        Ok(())
    }
    fn authorize(&self, n: &Native) -> Result<(), Trap> {
        match n {
            Native::Provider(t, _) if !self.providers.contains_key(t) => {
                Err(Trap::PermissionDenied)
            }
            Native::Action if !self.allow_actions => Err(Trap::PermissionDenied),
            Native::Start(name, params, out) | Native::Suspend(name, params, out) => {
                let grant = self.suspend.get(name).ok_or(Trap::PermissionDenied)?;
                if grant.params != *params || grant.out != *out {
                    return Err(Trap::SignatureMismatch);
                }
                if self.record {
                    return Err(Trap::PermissionDenied);
                }
                Ok(())
            }
            Native::Defer(..) if self.record => Err(Trap::PermissionDenied),
            Native::Host(name, params, out) | Native::Defer(name, params, out) => {
                let imp = &self.grants[*self.imports.get(name).ok_or(Trap::PermissionDenied)?];
                if matches!(n, Native::Defer(..)) && imp.handler.requires_site() {
                    return Err(Trap::PermissionDenied);
                }
                if imp.params != *params || imp.out != *out {
                    return Err(Trap::SignatureMismatch);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    pub fn checkpoint(&self) -> usize {
        self.heap.checkpoint()
    }
    pub fn rollback(&mut self, checkpoint: usize) {
        self.batch = None;
        self.heap.rollback(checkpoint)
    }
    /// Import a flat value from another backend. Only active fields are read.
    /// Validate each tag and handle before publishing an immutable aggregate.
    pub fn import_inline(
        &mut self,
        types: &Registry,
        t: Type,
        read: impl FnMut(usize, Type) -> Result<Value, Trap>,
    ) -> Result<Value, Trap> {
        self.with_inline(types, t, read, |h, data| h.insert_values(t, data))
    }

    pub(crate) fn with_inline<R>(
        &mut self,
        types: &Registry,
        t: Type,
        mut read: impl FnMut(usize, Type) -> Result<Value, Trap>,
        publish: impl FnOnce(&mut Heap<'a>, &[Value]) -> Result<R, Trap>,
    ) -> Result<R, Trap> {
        let width = types.width(t);
        if !types.inline(t) || !(1..=MAX_WIDTH).contains(&width) {
            return Err(Trap::SignatureMismatch);
        }
        // Inactive fields still occupy slots, but the unused capacity of the
        // scratch buffer never leaves this function.
        const PADDING: [Value; MAX_WIDTH] = [Value::Bool(false); MAX_WIDTH];
        let mut data = arrayvec::ArrayVec::<_, MAX_WIDTH>::new();
        data.try_extend_from_slice(&PADDING[..width])
            .map_err(|_| Trap::SignatureMismatch)?;
        let mut pending = arrayvec::ArrayVec::<_, MAX_WIDTH>::new();
        pending.push((0, t));
        while let Some((at, ty)) = pending.pop() {
            if let Some(d) = types.descriptor(ty).filter(|d| d.inline()) {
                let Value::I64(tag) = read(at, Type::I64)? else {
                    return Err(Trap::InvalidVariant);
                };
                let v = d
                    .variants()
                    .get(usize::try_from(tag).map_err(|_| Trap::InvalidVariant)?)
                    .ok_or(Trap::InvalidVariant)?;
                data[at] = Value::I64(tag);
                let mut off = at + 1;
                for &(_, field) in &v.fields {
                    pending.push((off, field));
                    off += types.width(field);
                }
            } else {
                let value = read(at, ty)?;
                self.heap.validate(types, value)?;
                if value.ty() != ty {
                    return Err(Trap::SignatureMismatch);
                }
                data[at] = value;
            }
        }
        publish(&mut self.heap, &data)
    }
    pub fn pack(
        &mut self,
        types: &Registry,
        t: Type,
        tag: usize,
        fields: &[Value],
    ) -> Result<Value, Trap> {
        self.heap.pack(types, t, tag, fields)
    }
    // Pointer records use local handle identity only. Never record host addresses.
    fn snapshot(
        &self,
        types: &Registry,
        value: Value,
        out: &mut arrayvec::ArrayString<16384>,
        depth: usize,
    ) -> Result<(), Trap> {
        use std::fmt::Write;
        if depth > 48 || out.len() > 16384 {
            return Err(Trap::HeapLimit);
        }
        match value {
            Value::Bool(b) => write!(out, " {b}").map_err(|_| Trap::HeapLimit)?,
            Value::F64(x) => {
                write!(out, " f64({:016x})", x.to_bits()).map_err(|_| Trap::HeapLimit)?
            }
            Value::I64(n) => write!(out, " {n}").map_err(|_| Trap::HeapLimit)?,
            Value::F32(x) => {
                write!(out, " f32({:08x})", x.to_bits()).map_err(|_| Trap::HeapLimit)?
            }
            n if n.ty().is_integer() => write!(
                out,
                " {}({})",
                n.ty().name(),
                n.as_integer().ok_or(Trap::SignatureMismatch)?
            )
            .map_err(|_| Trap::HeapLimit)?,
            Value::Type(t) => {
                write!(out, " type({:?})", types.record_name(t)?).map_err(|_| Trap::HeapLimit)?
            }
            Value::Ref(handle) => {
                write!(out, " {:?}[", types.record_name(value.ty())?)
                    .map_err(|_| Trap::HeapLimit)?;
                match self.heap.get(value)? {
                    View::Bytes(bytes) => {
                        if bytes.len() > 8192 {
                            return Err(Trap::HeapLimit);
                        }
                        for b in bytes {
                            write!(out, "{b:02x}").map_err(|_| Trap::HeapLimit)?
                        }
                    }
                    View::EmptyClosure(site) => {
                        write!(out, "site:{site}").map_err(|_| Trap::HeapLimit)?
                    }
                    View::Pointer => {
                        write!(out, "handle:{}", handle.bits()).map_err(|_| Trap::HeapLimit)?
                    }
                    View::External(key) => write!(out, "{key}").map_err(|_| Trap::HeapLimit)?,
                    View::Values(fields) => {
                        for &v in fields {
                            self.snapshot(types, v, out, depth + 1)?
                        }
                    }
                }
                out.try_push(']').map_err(|_| Trap::HeapLimit)?;
            }
            _ => return Err(Trap::SignatureMismatch),
        }
        Ok(())
    }
    pub fn invoke(
        &mut self,
        types: &Registry,
        n: &Native,
        args: &[Value],
        fuel: &mut u64,
    ) -> Result<Value, Trap> {
        self.invoke_inner(types, n, args, fuel, None, None)
    }
    /// Keep one stack per invocation group, including all suspended lanes.
    pub fn invoke_scoped(
        &mut self,
        types: &Registry,
        n: &Native,
        args: &[Value],
        fuel: &mut u64,
        scope: (&mut Cleanups, usize),
    ) -> Result<Value, Trap> {
        self.invoke_inner(types, n, args, fuel, Some(scope), None)
    }
    pub(crate) fn invoke_scoped_at(
        &mut self,
        types: &Registry,
        n: &Native,
        args: &[Value],
        fuel: &mut u64,
        scope: (&mut Cleanups, usize),
        site: CallPath<'_>,
    ) -> Result<Value, Trap> {
        self.invoke_inner(types, n, args, fuel, Some(scope), Some(site))
    }
    fn invoke_inner(
        &mut self,
        types: &Registry,
        n: &Native,
        args: &[Value],
        fuel: &mut u64,
        scope: Option<(&mut Cleanups, usize)>,
        site: Option<CallPath<'_>>,
    ) -> Result<Value, Trap> {
        use Native::*;
        self.check_registry(types)?;
        if crate::verify::missing_native(n, types, args.first().map(|v| v.ty())).is_some() {
            return Err(Trap::PermissionDenied);
        }
        self.authorize(n)?;
        let mut cost = match n {
            Literal(_, b) => b.len() as u64,
            Host(name, ..) | Defer(name, ..) => self.grants[self.imports[name]].cost,
            Intern => self.heap.intern_cost(),
            Methods => match args.first() {
                Some(Value::Type(t)) => types
                    .methods(*t)
                    .map(|m| (m.signature.len() + m.name.len() + 64) as u64)
                    .sum(),
                _ => 1,
            },
            Fields | Variants => match args.first() {
                Some(Value::Type(t)) => types.descriptor(*t).map_or(1, |d| {
                    d.variants().iter().map(|v| v.fields.len() as u64 + 1).sum()
                }),
                _ => 1,
            },
            _ => 1,
        };
        for (index, &a) in args.iter().enumerate() {
            self.heap.validate(types, a)?;
            if index == 0 && matches!(n, CollectPush | CollectFinish) {
                continue;
            }
            // Field access pays for one handle. Projected paths charge
            // their own traversal inside scalar_field.
            if matches!(n, Close(..) | ClosureIs(_) | Capture(..))
                || (index == 0 && matches!(n, RefLoadField(_) | RefStoreField(_)))
            {
                cost = cost.checked_add(1).ok_or(Trap::OutOfFuel)?;
                continue;
            }
            // Direct reads never copy the container. Map probes and
            // index construction are charged inside the shared lookup.
            if index == 0
                && matches!(
                    n,
                    Length
                        | KeyAt
                        | ValueAt
                        | Utf8
                        | ScalarAt { .. }
                        | Get
                        | Library(
                            crate::Library::End(..)
                                | crate::Library::ContainsKey
                                | crate::Library::Entry(_)
                        )
                )
            {
                continue;
            }
            cost = cost
                .checked_add(argument_cost(&self.heap, a)?)
                .ok_or(Trap::OutOfFuel)?;
        }
        if let (CollectFinish, [chain]) = (n, args) {
            cost = cost
                .checked_add(self.heap.collect_len(*chain)? as u64)
                .ok_or(Trap::OutOfFuel)?;
        }
        if let (TextCases(table), [v]) = (n, args) {
            cost = table
                .cost(self.heap.as_bytes(*v)?.len())
                .ok_or(Trap::OutOfFuel)?;
        }
        *fuel = fuel.checked_sub(cost).ok_or(Trap::OutOfFuel)?;
        let out = if args.len() <= 4 {
            let mut small = [Type::Bool; 4];
            for (t, v) in small.iter_mut().zip(args) {
                *t = v.ty();
            }
            n.signature(types, &small[..args.len()])
        } else {
            wide_signature(n, types, args)
        }
        .ok_or(Trap::SignatureMismatch)?;
        let h = &mut self.heap;
        // Keep constant feature guards at the dispatch sites too, so
        // disabled implementations can be eliminated by the linker.
        let value = match n {
            Defer(name, ..) => {
                let (stack, frame) = scope.ok_or(Trap::InvalidHandle)?;
                let mut copy = arrayvec::ArrayVec::new();
                copy.try_extend_from_slice(args)
                    .map_err(|_| Trap::SignatureMismatch)?;
                stack
                    .entries
                    .try_push(Cleanup {
                        frame,
                        epoch: self.epoch,
                        grant: self.imports[name],
                        args: copy,
                    })
                    .map_err(|_| Trap::DeferLimit)?;
                Value::Bool(true)
            }
            Drain(count) => {
                let (stack, frame) = scope.ok_or(Trap::InvalidHandle)?;
                for _ in 0..*count {
                    let i = stack
                        .entries
                        .iter()
                        .rposition(|c| c.frame == frame)
                        .ok_or(Trap::InvalidHandle)?;
                    stack.entries.remove(i).run(self, types)?;
                }
                Value::Bool(true)
            }
            Library(op) => {
                if !cfg!(feature = "stdlib") {
                    return Err(Trap::PermissionDenied);
                }
                h.library(types, *op, args, out, fuel)?
            }
            Narrow(t) => {
                if args[0] != Value::Type(*t) {
                    return Err(Trap::SignatureMismatch);
                }
                args[0]
            }
            TextCases(c) => c.lookup(h.as_bytes(args[0])?)?,
            Literal(t, b) => h.bytes_value(*t, b)?,
            Close(_, site) => h.close(out, *site, args)?,
            ClosureIs(site) => Value::Bool(h.closure_is(args[0], *site)?),
            Capture(site, index) => h.capture(args[0], *site, *index)?,
            Concat => h.copy_bytes(out, args)?,
            Utf8 => h.byte_view(args[0], Type::Bytes)?,
            FromUtf8(_) => match h.byte_view(args[0], Type::Str) {
                Ok(text) => self.pack(types, out, 0, &[text])?,
                Err(Trap::Decode) => {
                    let error = h.text("invalid UTF-8")?;
                    self.pack(types, out, 1, &[error])?
                }
                Err(e) => return Err(e),
            },
            ScalarAt { reverse } => {
                let Value::I64(index) = args[1] else {
                    return Err(Trap::SignatureMismatch);
                };
                let offset = usize::try_from(index).map_err(|_| Trap::Bounds)?;
                Value::U32(scalar_at(h.as_bytes(args[0])?, offset, *reverse)? as u32)
            }
            ScalarWidth => {
                let Value::U32(code) = args[0] else {
                    return Err(Trap::SignatureMismatch);
                };
                Value::I64(char::from_u32(code).ok_or(Trap::Bounds)?.len_utf8() as i64)
            }
            Intern => h.intern(args[0])?,
            Length => Value::I64(match h.get(args[0])? {
                View::Bytes(b) => b.len(),
                View::Values(v)
                    if matches!(container(types, args[0].ty()), Some(Kind::Map(..))) =>
                {
                    v.len() / 2
                }
                View::Values(v) => v.len(),
                _ => return Err(Trap::InvalidHandle),
            } as i64),
            RefPush | RefInsertUnique | RefRemoveValue | Push | CollectPush | CollectFinish
            | Put | Keys(_) | KeyAt | ValueAt
                if !cfg!(feature = "collections") =>
            {
                return Err(Trap::PermissionDenied);
            }
            Map(_) if !args.is_empty() => h.map_literal(out, args, fuel)?,
            RefNew(_) | Array(_) | Map(_) => h.insert_values(out, args)?,
            RefProject(_, field) => h.project(types, out, args, *field, fuel)?,
            RefLoadField(k) | RefStoreField(k) => {
                let Some(Kind::Ref(inner) | Kind::MutRef(inner)) =
                    types.descriptor(args[0].ty()).map(|d| &d.kind)
                else {
                    return Err(Trap::SignatureMismatch);
                };
                let off = types.field(*inner, 0, *k).ok_or(Trap::SignatureMismatch)?.0;
                h.scalar_field(types, args[0], off, args.get(1).copied(), fuel)?
            }
            RefGet => h.read_reference(types, args[0], fuel)?,
            RefPush | RefInsertUnique | RefRemoveValue => {
                Value::Bool(h.edit_array(types, args[0], args[1], n, fuel)?)
            }
            RefSet => {
                h.write_reference(types, args[0], args[1], fuel)?;
                Value::Bool(true)
            }
            Push => h.update(out, args[0], &args[1..], None)?,
            CollectPush => h.collect_push(out, args[0], args[1])?,
            CollectFinish => h.collect_finish(out, args[0])?,
            Put => {
                let replace = h.map_find(args[0], args[1], fuel)?;
                h.update(out, args[0], &args[1..], replace)?
            }
            Keys(_) => h.keys(out, args[0])?,
            KeyAt | ValueAt => {
                let Value::I64(i) = args[1] else {
                    return Err(Trap::SignatureMismatch);
                };
                let at = usize::try_from(i)
                    .ok()
                    .and_then(|j| j.checked_mul(2))
                    .ok_or(Trap::Bounds)?;
                *h.values(args[0])?
                    .get(at + usize::from(matches!(n, ValueAt)))
                    .ok_or(Trap::Bounds)?
            }
            Get => {
                if matches!(container(types, args[0].ty()), Some(Kind::Map(..))) {
                    if !cfg!(feature = "collections") {
                        return Err(Trap::PermissionDenied);
                    }
                    let i = h.map_find(args[0], args[1], fuel)?.ok_or(Trap::Bounds)?;
                    h.values(args[0])?[i + 1]
                } else {
                    let Value::I64(i) = args[1] else {
                        return Err(Trap::SignatureMismatch);
                    };
                    let index = usize::try_from(i).map_err(|_| Trap::Bounds)?;
                    if args[0].ty() == Type::Bytes {
                        h.byte_at(args[0], index)?
                    } else {
                        *h.values(args[0])?.get(index).ok_or(Trap::Bounds)?
                    }
                }
            }
            Methods => {
                if !cfg!(feature = "reflection") {
                    return Err(Trap::PermissionDenied);
                }
                let Value::Type(t) = args[0] else {
                    return Err(Trap::SignatureMismatch);
                };
                h.reflect_methods(types, t)?
            }
            Name | Fields | Variants => {
                if !cfg!(feature = "reflection") {
                    return Err(Trap::PermissionDenied);
                }
                let Value::Type(t) = args[0] else {
                    return Err(Trap::SignatureMismatch);
                };
                if matches!(n, Name) {
                    h.text(types.name(t))?
                } else {
                    let desc = types.descriptor(t).ok_or(Trap::SignatureMismatch)?;
                    h.reflect(desc, types, matches!(n, Variants))?
                }
            }
            Encode(_) | Decode(..) if !cfg!(feature = "json") => {
                return Err(Trap::PermissionDenied);
            }
            Encode(_) => match h.encode_json(types, args[0], fuel) {
                Ok(v) => self.pack(types, out, 0, &[v])?,
                Err(Trap::Decode) => {
                    let error = h.text("unsupported JSON value")?;
                    self.pack(types, out, 1, &[error])?
                }
                Err(e) => return Err(e),
            },
            Decode(t, _) => {
                if args[0] != Value::Type(*t) {
                    return Err(Trap::SignatureMismatch);
                }
                match h.decode(types, *t, args[1], fuel) {
                    Ok(value) => self.pack(types, out, 0, &[value])?,
                    Err(Trap::Decode) => {
                        let e = self.heap.text("invalid JSON or schema mismatch")?;
                        self.pack(types, out, 1, &[e])?
                    }
                    Err(e) => return Err(e),
                }
            }
            Provider(t, _) => {
                if args[0] != Value::Type(*t) {
                    return Err(Trap::SignatureMismatch);
                }
                if let Some(v) = self.providers[t] {
                    self.pack(types, out, 0, &[v])?
                } else {
                    let reason = self.heap.text("provider absent")?;
                    self.pack(types, out, 1, &[reason])?
                }
            }
            Action => {
                h.action(args[0], args[1])?;
                Value::Bool(true)
            }
            Channel(_) | ChannelClose | CancelTask | ScopeBegin | ScopeEnd | TryWait(_)
            | ChannelSend | Recv(_) | Start(..) | Cancel | Wait(_) | Suspend(..) => {
                return Err(Trap::WouldBlock);
            }
            Host(name, ..) => {
                let owner = h.identity();
                let handler = &mut self.grants[self.imports[name]].handler;
                let v = match handler {
                    ImportHandler::Output {
                        writer,
                        newline,
                        flush,
                    } => {
                        let unit = h.pack(types, out, 0, &[])?;
                        let text = h.as_str(args[0])?;
                        let mut sink = writer.lock().map_err(|_| Trap::HostError)?;
                        sink.write_all(text.as_bytes())
                            .map_err(|_| Trap::HostError)?;
                        if *newline {
                            sink.write_all(b"\n").map_err(|_| Trap::HostError)?;
                        }
                        if *flush == OutputFlush::Always
                            || (*flush == OutputFlush::OnNewline
                                && (*newline || text.contains('\n')))
                        {
                            sink.flush().map_err(|_| Trap::HostError)?;
                        }
                        unit
                    }
                    ImportHandler::Batch(tag) => {
                        let batch = self.batch.as_mut().ok_or(Trap::HostError)?;
                        batch.push(*tag, site.ok_or(Trap::HostError)?, args)?;
                        h.pack(types, out, 0, &[])?
                    }
                    ImportHandler::Immediate { .. } => handler.immediate(h, args, site)?,
                };
                if h.identity() != owner {
                    return Err(Trap::InvalidHandle);
                }
                v
            }
        };
        self.heap.validate(types, value)?;
        if value.ty() != out {
            return Err(Trap::SignatureMismatch);
        }
        if self.record && matches!(n, Host(..) | Provider(..)) {
            self.log_input(types, n, args, value)?;
        }
        Ok(value)
    }
    #[inline(never)]
    fn log_input(
        &mut self,
        types: &Registry,
        n: &Native,
        args: &[Value],
        value: Value,
    ) -> Result<(), Trap> {
        use std::fmt::Write;
        let name = match n {
            Native::Host(name, ..) => name.as_str(),
            _ => "dep.get",
        };
        let mut row = arrayvec::ArrayString::new();
        write!(&mut row, "{name:?}").map_err(|_| Trap::HeapLimit)?;
        for &v in args.iter().chain([&value]) {
            self.snapshot(types, v, &mut row, 0)?;
        }
        self.heap.record(&row)
    }
}

pub(crate) fn argument_cost(heap: &Heap, value: Value) -> Result<u64, Trap> {
    if !matches!(value, Value::Ref(_)) {
        return Ok(0);
    }
    Ok(match heap.get(value)? {
        View::Bytes(bytes) => bytes.len(),
        View::Values(values) => values.len(),
        _ => 1,
    } as u64)
}

#[inline(never)]
fn wide_signature(n: &Native, types: &Registry, args: &[Value]) -> Option<Type> {
    if args.len() > MAX_REGS {
        return None;
    }
    let mut large = arrayvec::ArrayVec::<_, MAX_REGS>::new();
    large.extend(args.iter().map(|v| v.ty()));
    n.signature(types, &large)
}
// Inspect at most four bytes, even for a forged offset in verified IR.
// Forward cursors point to a scalar start, reverse cursors just past its end.
pub(crate) fn scalar_at(bytes: &[u8], offset: usize, reverse: bool) -> Result<char, Trap> {
    let slice = if reverse {
        let tail = bytes
            .get(offset.saturating_sub(4)..offset)
            .ok_or(Trap::Bounds)?;
        let start = tail
            .iter()
            .rposition(|b| b & 0xc0 != 0x80)
            .ok_or(Trap::Bounds)?;
        &tail[start..]
    } else {
        let width = match bytes.get(offset).ok_or(Trap::Bounds)? {
            0..=127 => 1,
            194..=223 => 2,
            224..=239 => 3,
            240..=244 => 4,
            _ => return Err(Trap::Bounds),
        };
        bytes.get(offset..offset + width).ok_or(Trap::Bounds)?
    };
    str::from_utf8(slice)
        .ok()
        .and_then(|s| s.chars().next())
        .ok_or(Trap::Bounds)
}

#[derive(Default)]
pub struct Cleanups {
    entries: arrayvec::ArrayVec<Cleanup, MAX_DEFERRED>,
}
struct Cleanup {
    frame: usize,
    epoch: usize,
    grant: usize,
    args: arrayvec::ArrayVec<Value, MAX_DEFER_ARGS>,
}
impl Cleanup {
    fn run(self, rt: &mut Runtime, types: &Registry) -> Result<(), Trap> {
        if self.epoch == 0 || rt.epoch != self.epoch {
            return Err(Trap::InvalidHandle);
        }
        let grant = rt
            .grants
            .get_mut(self.grant)
            .ok_or(Trap::PermissionDenied)?;
        let heap = &mut rt.heap;
        let owner = heap.identity();
        for &arg in &self.args {
            heap.validate(types, arg)?;
        }
        let v = grant.handler.immediate(heap, &self.args, None)?;
        if owner != heap.identity() {
            return Err(Trap::InvalidHandle);
        }
        heap.validate(types, v)?;
        if grant.out != v.ty() {
            return Err(Trap::SignatureMismatch);
        }
        Ok(())
    }
}
impl Cleanups {
    pub(crate) fn roots(&self) -> impl Iterator<Item = Value> + '_ {
        self.entries.iter().flat_map(|e| e.args.iter().copied())
    }
    pub(crate) fn cancel_lanes(
        &mut self,
        mask: u32,
        frames: usize,
        rt: &mut Runtime,
        types: &Registry,
    ) -> Result<(), Trap> {
        for i in (0..self.entries.len()).rev() {
            if mask & (1 << (self.entries[i].frame / frames)) != 0 {
                self.entries.remove(i).run(rt, types)?;
            }
        }
        Ok(())
    }
    pub(crate) fn has_frame(&self, frame: usize) -> bool {
        self.entries.iter().any(|entry| entry.frame == frame)
    }
    /// Always attempt all outstanding callbacks before rollback. Preserve the
    /// original failure even if cleanup itself reports an error.
    pub fn unwind(&mut self, rt: &mut Runtime, types: &Registry) -> bool {
        let pending = !self.entries.is_empty();
        while let Some(entry) = self.entries.pop() {
            let _ = entry.run(rt, types);
        }
        pending
    }
}
