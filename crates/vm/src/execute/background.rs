//! Host-scheduled invocations. Only the currently polled invocation occupies
//! the VM workspace. All other stacks are owned by their invocation.
use super::*;
use std::{
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll, Wake},
};

fn fail(trap: Trap) -> Failure {
    Failure {
        trap,
        span: Span::default(),
    }
}

/// Completion is independent of queue position. A successful result stays
/// rooted until the host releases the ticket.
#[derive(Clone)]
pub struct TaskTicket {
    owner: HandleOwner,
    result: Arc<OnceLock<Result<Persistent<Value>, Failure>>>,
}
impl TaskTicket {
    pub fn is_finished(&self) -> bool {
        self.result.get().is_some()
    }
    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result, &other.result)
    }
}

// Future wakers outlive a single poll. Keep a stable task-local waker
// and forward notifications to the most recent host context.
struct Notification(Mutex<WakeState>);
struct WakeState {
    ready: bool,
    parent: Option<Waker>,
}
impl Notification {
    fn register(&self, parent: &Waker) -> bool {
        let mut state = self.0.lock().unwrap();
        match &mut state.parent {
            Some(w) => w.clone_from(parent),
            None => state.parent = Some(parent.clone()),
        }
        state.ready
    }
}
impl Wake for Notification {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        let parent = {
            let mut state = self.0.lock().unwrap();
            state.ready = true;
            state.parent.take()
        };
        if let Some(w) = parent {
            w.wake();
        }
    }
}

pub(super) struct Job {
    ticket: TaskTicket,
    entry: usize,
    notify: Arc<Notification>,
    ready: bool,
    fuel: u64,
    epoch: usize,
    used: Usage,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
    roots: Arc<[Value]>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.notify.0.lock().unwrap().parent = None;
        let _ = self.ticket.result.set(Err(fail(Trap::Cancelled)));
    }
}
impl Job {
    fn save(&mut self, task: &mut Task) -> Result<(), Failure> {
        let used = &task.used;
        let vm = &mut *task.vm;
        let (top, _) = used.paused.ok_or_else(|| fail(Trap::InvalidHandle))?;
        let stack = StackRoots {
            module: vm.module,
            frames: vm.frames,
            slots: vm.slots,
            group: &used.group,
            top,
        };
        let mut pending = arrayvec::ArrayVec::new();
        self.roots = stack
            .values(self.ticket.owner, &mut pending)
            .chain(used.group.result)
            .chain(used.cleanups.roots())
            .filter(|v| matches!(v, Value::Ref(_)))
            .collect();
        vm.runtime.register_stack(&self.roots).map_err(fail)?;
        self.slots.clear();
        self.frames.clear();
        self.slots
            .try_reserve(used.slots)
            .map_err(|_| fail(Trap::OutOfMemory))?;
        self.frames
            .try_reserve(used.frames)
            .map_err(|_| fail(Trap::OutOfMemory))?;
        self.slots.extend_from_slice(&vm.slots[..used.slots]);
        self.frames.extend_from_slice(&vm.frames[..used.frames]);
        vm.slots[..used.slots].fill(Slot::default());
        vm.frames[..used.frames].fill(Frame::default());
        self.used = std::mem::take(&mut task.used);
        // The saved invocation now owns cleanup and cancellation.
        task.done = true;
        Ok(())
    }
    fn poll(
        &mut self,
        vm: &mut Vm,
        cx: &mut Context<'_>,
        budget: u64,
    ) -> Poll<Result<Value, Failure>> {
        if self.ticket.owner != vm.runtime.heap.identity()
            || self.epoch != vm.runtime.epoch()
            || !vm.runtime.supports_interleaving()
        {
            return Poll::Ready(Err(fail(Trap::InvalidHandle)));
        }
        vm.runtime.activate_stack(&self.roots);
        vm.frames[..self.frames.len()].copy_from_slice(&self.frames);
        vm.slots[..self.slots.len()].copy_from_slice(&self.slots);
        // Before the first poll roots contains the arguments. Afterwards
        // the stack map, rather than the original argument list, owns liveness.
        let args = if self.used.paused.is_none() {
            Some(self.roots.clone())
        } else {
            None
        };
        let mut task = vm.task_index(self.entry, args.as_deref().unwrap_or_default(), self.fuel);
        task.used = std::mem::take(&mut self.used);
        let result = task.poll_slice(cx, budget);
        if result.is_pending() {
            self.save(&mut task)?;
        }
        result
    }
    fn cancel(&mut self, vm: &mut Vm) {
        if self.ticket.owner == vm.runtime.heap.identity() {
            // No build log is open for a parked invocation. Do not discard
            // a foreground batch opened since its last poll.
            vm.finish(&mut self.used, vm.runtime.checkpoint(), false);
        }
    }
}

impl Vm<'_, '_> {
    /// Queue an independent invocation. Build action logs and host batches
    /// require exclusive rollback boundaries, so they cannot be interleaved.
    pub fn spawn_index(
        &mut self,
        id: usize,
        args: &[Value],
        fuel: u64,
    ) -> Result<TaskTicket, Failure> {
        if self.background.len() >= self.task_limit {
            return Err(fail(Trap::TaskLimit));
        }
        if !self.runtime.supports_interleaving() {
            return Err(fail(Trap::PermissionDenied));
        }
        let (_, params, _) = self
            .module
            .signature(id)
            .ok_or_else(|| fail(Trap::UnknownFunction))?;
        if args.len() != params.len() {
            return Err(fail(Trap::SignatureMismatch));
        }
        for (&v, &t) in args.iter().zip(params) {
            if v.ty() != t {
                return Err(fail(Trap::SignatureMismatch));
            }
            self.runtime
                .heap
                .validate(self.module.registry(), v)
                .map_err(fail)?;
        }
        let ticket = TaskTicket {
            owner: self.runtime.heap.identity(),
            result: Arc::default(),
        };
        let roots = Arc::from(args);
        self.runtime.register_stack(&roots).map_err(fail)?;
        self.background.push_back(Box::new(Job {
            ticket: ticket.clone(),
            entry: id,
            notify: Arc::new(Notification(Mutex::new(WakeState {
                ready: true,
                parent: None,
            }))),
            ready: true,
            fuel,
            epoch: self.runtime.epoch(),
            used: Usage {
                observe: true,
                ..Default::default()
            },
            slots: vec![],
            frames: vec![],
            roots,
        }));
        Ok(ticket)
    }
    pub fn task_result(&self, ticket: &TaskTicket) -> Poll<Result<Value, Failure>> {
        if ticket.owner != self.runtime.heap.identity() {
            return Poll::Ready(Err(fail(Trap::InvalidHandle)));
        }
        match ticket.result.get() {
            Some(Ok(value)) => Poll::Ready(Ok(**value)),
            Some(Err(error)) => Poll::Ready(Err(*error)),
            None => Poll::Pending,
        }
    }
    fn poll_job(&mut self, mut job: Box<Job>, parent: &Waker, budget: u64) -> bool {
        {
            let mut state = job.notify.0.lock().unwrap();
            state.ready = false;
            state.parent = Some(parent.clone());
        }
        let waker = Waker::from(job.notify.clone());
        match job.poll(self, &mut Context::from_waker(&waker), budget) {
            Poll::Pending => {
                self.background.push_back(job);
                false
            }
            Poll::Ready(result) => {
                let value = result.and_then(|v| self.persist(v).map_err(fail));
                let _ = job.ticket.result.set(value);
                true
            }
        }
    }
    /// Poll at most once per invocation, dividing a single instruction budget
    /// fairly. Unvisited invocations are first on the next turn.
    pub fn poll_tasks(&mut self, cx: &mut Context<'_>, mut budget: u64) -> usize {
        if budget == 0 {
            return 0;
        }
        let mut finished = 0;
        let mut remaining = 0u64;
        for job in &mut self.background {
            job.ready = job.notify.register(cx.waker());
            remaining += u64::from(job.ready);
        }
        for _ in 0..self.background.len() {
            if remaining == 0 {
                break;
            }
            if budget == 0 {
                cx.waker().wake_by_ref();
                break;
            }
            let job = self.background.pop_front().unwrap();
            if !job.ready {
                self.background.push_back(job);
                continue;
            }
            let slice = (budget / remaining).max(1);
            budget -= slice;
            remaining -= 1;
            finished += usize::from(self.poll_job(job, cx.waker(), slice));
        }
        finished
    }
    pub fn poll_task(
        &mut self,
        ticket: &TaskTicket,
        cx: &mut Context<'_>,
        budget: u64,
    ) -> Poll<Result<Value, Failure>> {
        if budget != 0
            && let Some(i) = self
                .background
                .iter()
                .position(|j| j.ticket.matches(ticket))
            && self.background[i].notify.register(cx.waker())
        {
            let job = self.background.remove(i).unwrap();
            self.poll_job(job, cx.waker(), budget);
        }
        self.task_result(ticket)
    }
    pub fn cancel_task(&mut self, ticket: &TaskTicket) -> bool {
        if let Some(i) = self
            .background
            .iter()
            .position(|j| j.ticket.matches(ticket))
        {
            self.background.remove(i).unwrap().cancel(self);
            return true;
        }
        false
    }
    pub fn cancel_tasks(&mut self) {
        while let Some(mut job) = self.background.pop_front() {
            job.cancel(self);
        }
    }
}
