//! Counted scalar updates with an independent i64 induction variable.
//! Recognize one linear update or two arms selected by an accumulator bound.
//! Every scratch write must be block-local. Leave any incomplete iteration,
//! including an overflowing operation, to normal dispatch at the original PCs.
use super::*;

#[derive(Debug)]
struct Update {
    scale: Option<Operand>,
    bias: Operand,
    subtract: bool,
    cost: u64,
}

#[derive(Debug)]
pub(crate) struct Recurrence {
    pub first: Word,
    counter: usize,
    bound: usize,
    step: Operand,
    acc: usize,
    ty: Type,
    yes: Update,
    other: Option<(usize, Update)>,
}

struct Pattern<'a> {
    layout: &'a Layout,
    pinned: &'a [bool],
    i: Reg,
    x: Reg,
}
impl Pattern<'_> {
    fn invariant(&self, r: Reg) -> Option<usize> {
        (self.pinned[r] && r != self.i && r != self.x).then_some(self.layout.offsets[r])
    }
    // Each operand is a loop invariant or the immediately preceding constant.
    fn operand(&self, r: Reg, literal: &[Instruction]) -> Option<Operand> {
        match literal {
            [] => Some(Operand::Slot(self.invariant(r)?)),
            [
                Instruction {
                    op: Op::Const(d, v),
                    ..
                },
            ] if *d == r && !self.pinned[r] => Some(Operand::Bits(Slot::encode(*v).0)),
            _ => None,
        }
    }
    fn update(&self, body: &[Instruction], overhead: usize) -> Option<Update> {
        use Op::*;
        let [
            prefix @ ..,
            Instruction {
                op: Binary(out, op @ (Bin::Add | Bin::Sub), lhs, rhs),
                ..
            },
            Instruction {
                op: Move(dst, src), ..
            },
        ] = body
        else {
            return None;
        };
        if *dst != self.x || src != out || self.pinned[*out] {
            return None;
        }
        let split =
            prefix.len() - usize::from(matches!(prefix.last().map(|i| &i.op), Some(Const(..))));
        let (product, literal) = prefix.split_at(split);
        let bias = self.operand(*rhs, literal)?;
        let scale = match product {
            [] if *lhs == self.x => None,
            [
                factor @ ..,
                Instruction {
                    op: Binary(tmp, Bin::Mul, x, y),
                    ..
                },
            ] if *x == self.x && tmp == lhs && lhs != rhs && !self.pinned[*tmp] => {
                Some(self.operand(*y, factor)?)
            }
            _ => return None,
        };
        Some(Update {
            scale,
            bias,
            subtract: *op == Bin::Sub,
            cost: (overhead + body.len()) as u64,
        })
    }
}
impl Recurrence {
    pub fn detect(
        f: &Function,
        layout: &Layout,
        pinned: &[bool],
        start: usize,
        end: usize,
        first: Word,
    ) -> Option<Self> {
        use Op::*;
        if !(6..=22).contains(&end.checked_sub(start)?) {
            return None;
        }
        let code = &f.code[start..end];
        let Binary(flag, Bin::Lt, i, bound) = code[0].op else {
            return None;
        };
        if f.regs[i] != Type::I64
            || !pinned[i]
            || pinned[flag]
            || !matches!(code[1].op,JumpIfFalse(c,exit) if c==flag && exit==end+1)
        {
            return None;
        }
        let last = code.len() - 1;
        let Binary(tmp, Bin::Add, left, right) = code[last - 1].op else {
            return None;
        };
        if left != i || pinned[tmp] || !matches!(code[last].op,Move(d,s) if d==i && s==tmp) {
            return None;
        }
        let split = last - 1 - usize::from(matches!(code[last - 2].op, Const(..)));
        let Move(x, _) = code[split - 1].op else {
            return None;
        };
        let ty = f.regs[x];
        if !pinned[x] || x == i || !matches!(ty, Type::I64 | Type::F64 | Type::F32) {
            return None;
        }
        let pattern = Pattern {
            layout,
            pinned,
            i,
            x,
        };
        let bound = pattern.invariant(bound)?;
        let step = pattern.operand(right, &code[split..last - 1])?;
        let common = 2 + code.len() - split + 1;
        let (yes, other) = if let Binary(test, Bin::Lt, lhs, rhs) = code[2].op {
            let JumpIfFalse(c, target) = code[3].op else {
                return None;
            };
            let pos = target.checked_sub(start)?;
            if pinned[test]
                || c != test
                || lhs != x
                || pos < 5
                || pos >= split
                || !matches!(code[pos-1].op,Jump(t) if t==start+split)
            {
                return None;
            }
            (
                pattern.update(&code[4..pos - 1], common + 3)?,
                Some((
                    pattern.invariant(rhs)?,
                    pattern.update(&code[pos..split], common + 2)?,
                )),
            )
        } else {
            (pattern.update(&code[2..split], common)?, None)
        };
        Some(Self {
            first,
            counter: layout.offsets[i],
            bound,
            step,
            acc: layout.offsets[x],
            ty,
            yes,
            other,
        })
    }
    pub fn advance(&self, frame: &mut [Slot], fuel: &mut u64) {
        match self.ty {
            Type::I64 => self.run::<i64>(frame, fuel),
            Type::F64 => self.run::<f64>(frame, fuel),
            Type::F32 => self.run::<f32>(frame, fuel),
            _ => unreachable!(),
        }
    }
    fn run<T: Lane>(&self, frame: &mut [Slot], fuel: &mut u64) {
        let mut i = frame[self.counter].0 as i64;
        let mut x = T::read(frame[self.acc].0);
        let end = frame[self.bound].0 as i64;
        let step = self.step.read(frame) as i64;
        let resolve = |u: &Update| {
            (
                u.scale.as_ref().map(|v| T::read(v.read(frame))),
                T::read(u.bias.read(frame)),
                u.subtract,
                u.cost,
            )
        };
        let yes = resolve(&self.yes);
        let other = self
            .other
            .as_ref()
            .map(|(r, u)| (T::read(frame[*r].0), resolve(u)));
        let mut available = *fuel;
        while i < end {
            let (scale, bias, sub, cost) = match other {
                Some((cut, no)) => {
                    if x < cut {
                        yes
                    } else {
                        no
                    }
                }
                _ => yes,
            };
            // Keep the next PC executable by the ordinary dispatcher.
            if available <= cost {
                break;
            }
            let Some(next) = i.checked_add(step) else {
                break;
            };
            let base = if let Some(m) = scale {
                let Some(v) = x.checked_mul(m) else { break };
                v
            } else {
                x
            };
            let Some(value) = (if sub {
                base.checked_sub(bias)
            } else {
                base.checked_add(bias)
            }) else {
                break;
            };
            x = value;
            i = next;
            available -= cost;
        }
        if available != *fuel {
            frame[self.counter] = Slot(i as u64);
            frame[self.acc] = Slot(x.bits());
            *fuel = available;
        }
    }
}
