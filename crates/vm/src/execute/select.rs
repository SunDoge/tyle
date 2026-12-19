use super::*;
use std::task::{Context, Poll, Waker};

#[derive(Clone, Copy)]
pub(super) struct Choice {
    pub target: usize,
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
enum Candidate {
    Temporary(Request),
    Bound(usize),
}

pub(super) enum Outcome {
    Selected(Choice),
    Default,
    Pending(RequestId),
}

pub(super) struct Selection<'a, 'mem> {
    pub runtime: &'a mut Runtime<'mem>,
    pub types: &'a Registry,
    pub slots: &'a mut [Slot],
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
            if let Native::Wait(ty) = case.import {
                *self.fuel = self
                    .fuel
                    .checked_sub(self.types.width(ty) as u64)
                    .ok_or(Failure {
                        trap: Trap::OutOfFuel,
                        span: case.span,
                    })?;
                let reg = case.args[0];
                let index = self
                    .group
                    .handles
                    .iter()
                    .position(|h| {
                        h.top == self.top && h.reg == reg && h.ty == ty && h.state.is_some()
                    })
                    .ok_or(Failure {
                        trap: Trap::InvalidHandle,
                        span: case.span,
                    })?;
                requests.push(Candidate::Bound(index));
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
            let ty = self.f.regs[case.dest];
            let (request, bound) = match candidate {
                Candidate::Temporary(request) => (request, None),
                Candidate::Bound(k) => {
                    let h = &mut self.group.handles[k];
                    (
                        h.state.take().ok_or_else(|| fail(Trap::InvalidHandle))?,
                        Some(h),
                    )
                }
            };
            let choice = Choice {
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
                                    dest,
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
            store_value(&self.runtime.heap, self.types, self.slots, dest, value).map_err(fail)?;
            self.group.cancel_race(self.group.current);
            return Ok(Outcome::Selected(choice));
        }
        Ok(if nonblocking {
            Outcome::Default
        } else {
            Outcome::Pending(self.group.parked[start].id)
        })
    }
}
