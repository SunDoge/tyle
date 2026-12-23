//! A VM call needs real reference handles. Expose small, non-retaining
//! helpers to the existing local pass instead of introducing stack pointers.
use super::*;
use escape::Summary;
use fixedbitset::FixedBitSet;

struct Expansion<'a> {
    fs: &'a [Function],
    summaries: &'a [Summary],
    regs: Vec<Type>,
    code: Vec<Instruction>,
    budget: &'a mut usize,
}

impl Expansion<'_> {
    fn emit(&mut self, id: usize, args: &[Reg], dst: Reg, depth: usize) -> Option<()> {
        let f = &self.fs[id];
        if depth == 0
            || f.code.len() > 16
            || f.regs.len() > 32
            || !self.summaries[id].retained.is_clear()
        {
            return None;
        }
        let (last, body) = f.code.split_last()?;
        let Op::Return(r) = last.op else { return None };
        *self.budget = self.budget.checked_sub(f.code.len() + f.regs.len())?;
        if self.regs.len() + f.regs.len() - f.params > MAX_REGS {
            return None;
        }
        let base = self.regs.len();
        self.regs.extend_from_slice(&f.regs[f.params..]);
        let map = |r: Reg| {
            if r < f.params {
                args[r]
            } else {
                base + (r - f.params)
            }
        };
        for inst in body {
            // No jumps, suspension points, host operations, new handles,
            // parameter writes or implicit exits across the removed frame.
            match &inst.op {
                Op::Move(..)
                | Op::Const(..)
                | Op::Read(..)
                | Op::Binary(..)
                | Op::Neg(..)
                | Op::Convert(..)
                | Op::Native(
                    _,
                    Native::RefGet
                    | Native::RefSet
                    | Native::RefLoadField(_)
                    | Native::RefStoreField(_),
                    _,
                ) => {}
                Op::Pack(_, _, args) if args.is_empty() => {}
                Op::Call(_, _, args) if args.len() <= 16 => {}
                _ => return None,
            }
            let mut copy = inst.clone();
            let d = operands(&mut copy.op, |s| *s = map(*s))?;
            if *d < f.params {
                return None;
            }
            *d = map(*d);
            if let Op::Call(to, callee, inputs) = &copy.op {
                self.emit(*callee, inputs, *to, depth - 1)?;
            } else {
                self.code.push(copy);
            }
        }
        self.code.push(Instruction {
            op: Op::Move(dst, map(r)),
            span: last.span,
        });
        Some(())
    }
}

pub(super) fn expand(
    f: &Function,
    fs: &[Function],
    summaries: &[Summary],
    budget: &mut usize,
) -> Option<Function> {
    if *budget == 0 || !f.code.iter().any(|i| matches!(i.op, Op::Call(..))) {
        return None;
    }
    let mut out = Expansion {
        fs,
        summaries,
        regs: f.regs.to_vec(),
        code: Vec::with_capacity(f.code.len()),
        budget,
    };
    let mut offsets = Vec::with_capacity(f.code.len());
    let mut candidates = FixedBitSet::with_capacity(f.regs.len());
    let mut changed = false;
    for i in &f.code {
        let pc = out.code.len();
        offsets.push(pc);
        match &i.op {
            Op::Native(d, Native::RefNew(_), _) => candidates.insert(*d),
            Op::Move(d, s) if candidates.contains(*s) => candidates.insert(*d),
            Op::Native(d, Native::RefProject(..), args) if candidates.contains(args[0]) => {
                candidates.insert(*d)
            }
            Op::Call(dst, id, args) if args.iter().any(|&r| candidates.contains(r)) => {
                let checkpoint = out.regs.len();
                if out.emit(*id, args, *dst, 4).is_some() && out.code.len() - pc <= 32 {
                    changed = true;
                    if summaries[*id]
                        .returned
                        .ones()
                        .any(|n| candidates.contains(args[n]))
                    {
                        candidates.insert(*dst);
                    }
                    continue;
                }
                out.regs.truncate(checkpoint);
                out.code.truncate(pc);
            }
            _ => {}
        }
        out.code.push(i.clone());
    }
    if !changed || out.code.len() > MAX_CODE {
        return None;
    }
    for inst in &mut out.code {
        if let Op::Jump(t) | Op::JumpIfFalse(_, t) = &mut inst.op {
            *t = offsets[*t];
        }
    }
    Some(Function {
        name: f.name.clone(),
        params: f.params,
        result: f.result,
        regs: out.regs.into(),
        code: out.code.into(),
    })
}
