//! Backward may-liveness for verified code. A bounded analysis may give up,
//! in which case every reference slot remains a root at every PC.
use super::*;

#[derive(Debug)]
pub(crate) struct RootMap {
    regs: Box<[u16]>,
    // Cumulative end and payload scan charge for each instruction.
    rows: Box<[(u32, u32)]>,
    fallback_cost: usize,
}

impl RootMap {
    pub fn at(&self, pc: usize) -> (&[u16], usize) {
        if self.rows.is_empty() {
            return (&self.regs, self.fallback_cost);
        }
        let start = if pc == 0 { 0 } else { self.rows[pc - 1].0 };
        let (end, cost) = self.rows[pc];
        (&self.regs[start as usize..end as usize], cost as usize)
    }

    pub fn build(f: &Function, types: &Registry, roots: Vec<u16>) -> Self {
        let width = |r: u16| types.width(f.regs[r as usize]);
        let fallback = || Self {
            fallback_cost: roots.iter().copied().map(width).sum(),
            regs: roots.clone().into(),
            rows: Box::default(),
        };
        if roots.is_empty() {
            return fallback();
        }
        let mut live = vec![[0u64; MAX_REGS / 64]; f.code.len() + 1];
        // Bound both loop propagation and the final table independently.
        for _ in 0..16 {
            let mut changed = false;
            for (pc, ins) in f.code.iter().enumerate().rev() {
                use Op::*;
                let mut next = live[pc + 1];
                let union = |dst: &mut [u64; MAX_REGS / 64], target: usize| {
                    for (a, b) in dst.iter_mut().zip(&live[target]) {
                        *a |= *b;
                    }
                };
                match &ins.op {
                    Return(_) | InvalidVariant => next.fill(0),
                    Jump(p) => next = live[*p],
                    JumpIfFalse(_, p) => union(&mut next, *p),
                    Select(cases, other) => {
                        next.fill(0);
                        // Retaining overwritten destinations is conservative.
                        for c in cases {
                            union(&mut next, c.target);
                        }
                        if let Some(p) = other {
                            union(&mut next, *p);
                        }
                    }
                    Const(d, _)
                    | Move(d, _)
                    | Neg(d, _)
                    | TypeOf(d, _)
                    | Convert(d, _)
                    | Binary(d, ..)
                    | Is(d, ..)
                    | Read(d, ..)
                    | Pack(d, ..)
                    | Native(d, ..)
                    | Fork(d, ..)
                    | Exchange(d, _)
                    | Call(d, ..) => next[d / 64] &= !(1 << (d % 64)),
                    Yield(_) | Spawn(..) | SetField(..) => {}
                }
                let mut read = |r: Reg| {
                    if types.references(f.regs[r]) {
                        next[r / 64] |= 1 << (r % 64);
                    }
                };
                match &ins.op {
                    Return(r)
                    | Yield(Some(r))
                    | Exchange(_, Some(r))
                    | Move(_, r)
                    | Convert(_, r)
                    | Neg(_, r)
                    | TypeOf(_, r)
                    | Is(_, r, _)
                    | Read(_, r, ..)
                    | JumpIfFalse(r, _) => read(*r),
                    SetField(a, _, b) | Binary(_, _, a, b) => {
                        read(*a);
                        read(*b);
                    }
                    Pack(_, _, args)
                    | Native(_, _, args)
                    | Call(_, _, args)
                    | Spawn(_, args)
                    | Fork(_, _, args) => args.iter().copied().for_each(read),
                    Select(cases, _) => cases
                        .iter()
                        .flat_map(|c| c.args.iter().copied())
                        .for_each(read),
                    Const(..) | Yield(None) | Exchange(_, None) | Jump(_) | InvalidVariant => {}
                }
                changed |= next != live[pc];
                live[pc] = next;
            }
            if changed {
                continue;
            }
            let mut rows = Vec::with_capacity(f.code.len());
            let mut regs = Vec::new();
            for bits in &live[..f.code.len()] {
                let mut cost = 0;
                for (i, &word) in bits.iter().enumerate() {
                    let mut mask = word;
                    while mask != 0 {
                        if regs.len() >= 16 * f.code.len() {
                            return fallback();
                        }
                        let r = (64 * i + mask.trailing_zeros() as usize) as u16;
                        cost += width(r);
                        regs.push(r);
                        mask &= mask - 1;
                    }
                }
                rows.push((regs.len() as u32, cost as u32));
            }
            return Self {
                regs: regs.into(),
                rows: rows.into(),
                fallback_cost: 0,
            };
        }
        fallback()
    }
}
