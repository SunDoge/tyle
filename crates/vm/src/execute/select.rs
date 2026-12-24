use super::*;
use std::task::{Context, Poll, Waker};

#[derive(Clone, Copy)]
pub(super) struct Choice {
    pub target: usize,
    pub wrap: Option<Type>,
    handle: Option<Reg>,
    pub index: usize,
}
// Handles belong to a frame, never to a copied Value. None means the
// request moved into the current race or was consumed by its winning arm.
pub(super) struct Bound {
    pub lane: usize,
    pub top: usize,
    pub reg: Reg,
    pub span: Span,
    pub ty: Type,
    pub state: Option<Request>,
    pub child: Option<usize>,
    pub cancelled: bool,
}
impl Bound {
    pub fn ready(&self) -> Option<Value> {
        self.state.as_ref()?.as_ref().ok().copied()
    }
    pub fn pending(&self) -> Option<RequestId> {
        Some(self.state.as_ref()?.as_ref().err()?.0)
    }
}

impl Group {
    pub(super) fn cancel_race(&mut self, lane: usize) {
        self.local.retain(|w| w.lane != lane);
        // Keep losing bound requests alive; dropping temporary futures cancels them.
        self.parked.retain(|p| {
            if p.lane != lane {
                return true;
            }
            if let Some(reg) = p.choice.and_then(|c| c.handle)
                && let Some(h) = self
                    .handles
                    .iter_mut()
                    .find(|h| h.top == p.top && h.reg == reg)
            {
                h.state = Some(Err((p.id, p.future.take())));
            }
            false
        });
    }
}
pub(super) fn cancelled(heap: &mut Heap, types: &Registry, out: Type) -> Result<Value, Trap> {
    let (_, err) = types.result_parts(out).ok_or(Trap::SignatureMismatch)?;
    let reason = heap.pack(types, err, 0, &[])?;
    heap.pack(types, out, 1, &[reason])
}
enum Candidate {
    Temporary(Request),
    Bound(usize),
    Local(local::Operation),
}

pub(super) enum Outcome {
    Selected(Choice),
    Default,
    Pending(RequestId),
    Blocked,
    Cancelled,
}

pub(super) struct Selection<'a, 'mem> {
    pub runtime: &'a mut Runtime<'mem>,
    pub types: &'a Registry,
    pub slots: &'a mut [Slot],
    pub frames: &'a mut [Frame],
    pub cursors: &'a mut std::collections::BTreeMap<(usize, usize), usize>,
    pub base: usize,
    pub layout: &'a Layout,
    pub f: &'a Function,
    pub top: usize,
    pub group: &'a mut Group,
    pub fuel: &'a mut u64,
}

impl Selection<'_, '_> {
    fn register(&mut self, case: &SelectCase) -> Result<Request, Trap> {
        let Native::Suspend(name, ..) = &case.import else {
            unreachable!()
        };
        let mut cost = self.types.width(self.f.regs[case.dest]);
        for &r in &case.args {
            cost += self.types.width(self.f.regs[r]);
        }
        *self.fuel = self.fuel.checked_sub(cost as u64).ok_or(Trap::OutOfFuel)?;
        with_args(case.args.len(), |args| {
            for (value, &r) in args.iter_mut().zip(&case.args) {
                *value = load_value(
                    self.runtime,
                    self.types,
                    self.slots,
                    self.base + self.layout.offsets[r],
                    self.f.regs[r],
                )?;
            }
            self.runtime
                .start_request(self.types, name, args, self.fuel)
        })
    }

    pub(super) fn start(
        &mut self,
        cases: &[SelectCase],
        cursor: usize,
        nonblocking: bool,
        waker: &Waker,
    ) -> Result<Outcome, Failure> {
        // Register in source order. Poll only up to the first winner: polling a
        // second ready receive could consume a message that nobody observes.
        let mut requests = arrayvec::ArrayVec::<_, MAX_TASKS>::new();
        for case in cases {
            if let Native::Wait(ty) | Native::TryWait(ty) = case.import {
                *self.fuel = self
                    .fuel
                    .checked_sub(self.types.width(ty) as u64)
                    .ok_or(Failure {
                        trap: Trap::OutOfFuel,
                        span: case.span,
                    })?;
                let ty = match case.import {
                    Native::TryWait(out) => self.types.result_parts(out).unwrap().0,
                    _ => ty,
                };
                let reg = case.args[0];
                let index = self
                    .group
                    .handles
                    .iter()
                    .position(|h| {
                        h.top == self.top
                            && h.reg == reg
                            && h.ty == ty
                            && (h.cancelled || h.state.is_some() || h.child.is_some())
                    })
                    .ok_or(Failure {
                        trap: Trap::InvalidHandle,
                        span: case.span,
                    })?;
                if self.group.handles[index].child.is_some() {
                    requests.push(Candidate::Local(local::Operation::Join(reg)));
                } else {
                    requests.push(Candidate::Bound(index));
                }
            } else if matches!(case.import, Native::ChannelSend | Native::Recv(_)) {
                let fail = |trap| Failure {
                    trap,
                    span: case.span,
                };
                let cost = self.types.width(self.f.regs[case.dest])
                    + case
                        .args
                        .iter()
                        .map(|r| self.types.width(self.f.regs[*r]))
                        .sum::<usize>();
                *self.fuel = self
                    .fuel
                    .checked_sub(cost as u64)
                    .ok_or_else(|| fail(Trap::OutOfFuel))?;
                let mut arg = |r: Reg| {
                    load_value(
                        self.runtime,
                        self.types,
                        self.slots,
                        self.base + self.layout.offsets[r],
                        self.f.regs[r],
                    )
                    .map_err(fail)
                };
                let ch = arg(case.args[0])?;
                let op = if case.args.len() == 2 {
                    local::Operation::Send(ch, arg(case.args[1])?)
                } else {
                    local::Operation::Receive(ch)
                };
                requests.push(Candidate::Local(op));
            } else {
                let request = self.register(case).map_err(|trap| Failure {
                    trap,
                    span: case.span,
                })?;
                requests.push(Candidate::Temporary(request));
            }
        }
        requests.rotate_left(cursor % cases.len());
        let start = self.group.parked.len();
        for (offset, candidate) in requests.into_iter().enumerate() {
            let index = (cursor + offset) % cases.len();
            let case = &cases[index];
            let span = case.span;
            let fail = |trap| Failure { trap, span };
            let dest = self.base + self.layout.offsets[case.dest];
            let result_ty = self.f.regs[case.dest];
            let wrap = matches!(case.import, Native::TryWait(_)).then_some(result_ty);
            let ty = wrap.map_or(result_ty, |out| self.types.result_parts(out).unwrap().0);
            let (request, bound) = match candidate {
                Candidate::Local(op) => {
                    let choice = Choice {
                        wrap,
                        index,
                        target: case.target,
                        handle: None,
                    };
                    let mut scheduler = local::Scheduler {
                        group: self.group,
                        frames: self.frames,
                        slots: self.slots,
                        heap: &mut self.runtime.heap,
                        types: self.types,
                        cursors: self.cursors,
                    };
                    if let Some(value) = scheduler.attempt(op, ty).map_err(fail)? {
                        (Ok(value), None)
                    } else {
                        if !nonblocking {
                            if self.group.local.len() >= MAX_TASKS * MAX_TASKS {
                                return Err(fail(Trap::TaskLimit));
                            }
                            self.group
                                .local
                                .try_reserve(1)
                                .map_err(|_| fail(Trap::OutOfMemory))?;
                            self.group.local.push(local::Wait {
                                lane: self.group.current,
                                top: self.top,
                                dest,
                                ty: result_ty,
                                choice,
                                op,
                            });
                        }
                        continue;
                    }
                }
                Candidate::Temporary(request) => (request, None),
                Candidate::Bound(k) => {
                    let h = &mut self.group.handles[k];
                    if h.cancelled {
                        h.cancelled = false;
                        let Some(out) = wrap else {
                            return Ok(Outcome::Cancelled);
                        };
                        let value =
                            cancelled(&mut self.runtime.heap, self.types, out).map_err(fail)?;
                        store_value(&self.runtime.heap, self.types, self.slots, dest, value)
                            .map_err(fail)?;
                        self.group.cancel_race(self.group.current);
                        return Ok(Outcome::Selected(Choice {
                            wrap,
                            index,
                            target: case.target,
                            handle: None,
                        }));
                    }
                    (
                        h.state.take().ok_or_else(|| fail(Trap::InvalidHandle))?,
                        Some(h),
                    )
                }
            };
            let choice = Choice {
                wrap,
                index,
                target: case.target,
                handle: bound.as_ref().map(|h| h.reg),
            };
            let value = match request {
                Ok(v) => v,
                Err((id, mut future)) => {
                    if let Some(f) = &mut future
                        && let Poll::Ready(resolve) =
                            f.as_mut().poll(&mut Context::from_waker(waker))
                    {
                        let heap = &mut self.runtime.heap;
                        let owner = heap.identity();
                        let value = resolve(heap).map_err(fail)?;
                        if owner != heap.identity() {
                            return Err(fail(Trap::InvalidHandle));
                        }
                        value
                    } else {
                        if nonblocking {
                            if let Some(h) = bound {
                                h.state = Some(Err((id, future)));
                            }
                        } else {
                            self.group
                                .parked
                                .try_push(Parked {
                                    choice: Some(choice),
                                    future,
                                    id,
                                    lane: self.group.current,
                                    top: self.top,
                                    dest: Some(dest),
                                    ty,
                                    span,
                                })
                                .map_err(|_| fail(Trap::TaskLimit))?;
                        }
                        continue;
                    }
                }
            };
            if value.ty() != ty {
                return Err(fail(Trap::SignatureMismatch));
            }
            self.runtime
                .heap
                .validate(self.types, value)
                .map_err(fail)?;
            let value = if let Some(out) = wrap {
                self.runtime
                    .heap
                    .pack(self.types, out, 0, &[value])
                    .map_err(fail)?
            } else {
                value
            };
            store_value(&self.runtime.heap, self.types, self.slots, dest, value).map_err(fail)?;
            self.group.cancel_race(self.group.current);
            return Ok(Outcome::Selected(choice));
        }
        Ok(if nonblocking {
            Outcome::Default
        } else if let Some(request) = self.group.parked.get(start) {
            Outcome::Pending(request.id)
        } else {
            Outcome::Blocked
        })
    }
}
