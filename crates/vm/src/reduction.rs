//! Specialize side-effect-free counted reductions after verification. Bounds,
//! stride and accumulator may all be runtime inputs. Other loops use normal IR.
use super::*;
mod recurrence;
use bytecode::Word;
pub(crate) use recurrence::Recurrence;

#[derive(Debug)]
enum Operand {
    Bits(u64),
    Slot(usize),
}
impl Operand {
    fn read(&self, frame: &[Slot]) -> u64 {
        match *self {
            Self::Bits(x) => x,
            Self::Slot(i) => frame[i].0,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Reduction {
    pub first: Word,
    counter: usize,
    acc: usize,
    bound: Operand,
    stride: Operand,
    ty: Type,
    term: Option<Operand>,
    scale: Option<Operand>,
    alternate: Option<Bin>,
    cost: u64,
    filter: Option<(Bin, Operand, bool)>,
    project: Option<(Bin, Option<Operand>)>,
    skip_cost: u64,
}

impl Reduction {
    pub fn detect(
        f: &Function,
        l: &Layout,
        pinned: &[bool],
        start: usize,
        end: usize,
        first: Word,
    ) -> Option<Self> {
        use Op::*;
        let size = end.checked_sub(start)? + 1;
        if !(7..=18).contains(&size) {
            return None;
        }
        let mut ops = f.code[start..=end].iter().map(|i| &i.op).peekable();
        let mut temps = vec![];
        let mut invariants = vec![];
        let at = |r: usize| l.offsets[r];
        let mut input = |reg, constant: Option<(usize, Value)>| {
            if let Some((dst, v)) = constant {
                if reg != dst {
                    return None;
                }
                temps.push(at(dst));
                Some(Operand::Bits(Slot::encode(v).0))
            } else {
                invariants.push(at(reg));
                Some(Operand::Slot(at(reg)))
            }
        };
        let limit = if let Const(d, v) = **ops.peek()? {
            ops.next();
            Some((d, v))
        } else {
            None
        };
        let Binary(flag, Bin::Lt, i, rhs) = *ops.next()? else {
            return None;
        };
        let ty = f.regs[i];
        let bound = input(rhs, limit)?;
        let JumpIfFalse(cond, exit) = *ops.next()? else {
            return None;
        };
        if cond != flag || exit != end + 1 {
            return None;
        }
        // Optional filter and arithmetic projection. Only accept private
        // temporaries: a rejected element does not write the projection.
        let mut local = vec![];
        let mut filter = None;
        let mut skip_target = None;
        let mut project = None;
        let mut expr = i;
        if ty.is_integer() {
            for _ in 0..2 {
                let mut scan = ops.clone();
                let constant = if let Const(d, v) = **scan.peek()? {
                    scan.next();
                    Some((d, v))
                } else {
                    None
                };
                let Binary(out, op, x, y) = *scan.next()? else {
                    break;
                };
                if x != i && y != i {
                    break;
                }
                let other = if x == i { y } else { x };
                match op {
                    Bin::Lt | Bin::Eq | Bin::Ne if filter.is_none() => {
                        let JumpIfFalse(c, target) = *scan.next()? else {
                            return None;
                        };
                        if c != out {
                            return None;
                        }
                        filter = Some((op, input(other, constant)?, x != i));
                        skip_target = Some(target);
                    }
                    Bin::Mul | Bin::Add | Bin::Sub
                        if x == i && matches!(scan.peek(), Some(Binary(_, Bin::Add, ..))) =>
                    {
                        project = Some((
                            op,
                            if other == i && constant.is_none() {
                                None
                            } else {
                                Some(input(other, constant)?)
                            },
                        ));
                        expr = out;
                    }
                    _ => break,
                }
                if let Some((d, _)) = constant {
                    local.push(d);
                }
                local.push(out);
                ops = scan;
                if project.is_some() {
                    break;
                }
            }
        }
        let literal = if let Const(d, v) = **ops.peek()? {
            ops.next();
            Some((d, v))
        } else {
            None
        };
        // An optional accumulator multiplier is a separate checked operation,
        // never a fused multiply-add (which would change rounding).
        let multiply = if filter.is_none()
            && project.is_none()
            && matches!(ops.peek(), Some(Binary(_, Bin::Mul, ..)))
        {
            ops.next()
        } else {
            None
        };
        let Binary(tmp, Bin::Add, a, b) = *ops.next()? else {
            return None;
        };
        let Move(acc, src) = *ops.next()? else {
            return None;
        };
        if src != tmp || f.regs[acc] != ty {
            return None;
        }
        let (base, scale, literal) = if let Some(&Binary(dst, Bin::Mul, x, y)) = multiply {
            let factor = if x == acc {
                y
            } else if y == acc {
                x
            } else {
                return None;
            };
            local.push(dst);
            (dst, Some(input(factor, literal)?), None)
        } else {
            (acc, None, literal)
        };
        let addend = if a == base {
            b
        } else if b == base {
            a
        } else {
            return None;
        };
        let term = if addend == expr && literal.is_none() {
            None
        } else if filter.is_none() && project.is_none() {
            Some(input(addend, literal)?)
        } else {
            return None;
        };
        let mut alternate = None;
        if let Some(target) = skip_target {
            if let Some(&&Jump(join)) = ops.peek() {
                ops.next();
                if target != end + 1 - ops.len() || project.is_some() {
                    return None;
                }
                let Binary(temp, op, left, right) = *ops.next()? else {
                    return None;
                };
                if left != acc
                    || right != i
                    || !matches!(op, Bin::Add | Bin::Sub | Bin::Mul)
                    || !matches!(ops.next(),Some(Move(d,s)) if *d==acc && *s==temp)
                    || join != end + 1 - ops.len()
                {
                    return None;
                }
                local.push(temp);
                alternate = Some(op);
            } else if target != end + 1 - ops.len() {
                return None;
            }
        }
        if filter.is_some() || project.is_some() {
            local.push(tmp);
            if local.iter().any(|&r| pinned[r]) {
                return None;
            }
        }
        let cost = size - if alternate.is_some() { 2 } else { 0 };
        let skip_cost = size
            - usize::from(alternate.is_some())
            - 2
            - usize::from(project.is_some())
            - usize::from(
                project
                    .as_ref()
                    .is_some_and(|(_, v)| matches!(v, Some(Operand::Bits(_)))),
            );
        let step = if let Const(d, v) = **ops.peek()? {
            ops.next();
            Some((d, v))
        } else {
            None
        };
        let Binary(next, Bin::Add, x, y) = *ops.next()? else {
            return None;
        };
        let stride = input(
            if x == i {
                y
            } else if y == i {
                x
            } else {
                return None;
            },
            step,
        )?;
        let Move(dst, source) = *ops.next()? else {
            return None;
        };
        if dst != i
            || source != next
            || !matches!(ops.next(),Some(Jump(p)) if *p==start)
            || ops.next().is_some()
        {
            return None;
        }
        if (filter.is_some() || project.is_some())
            && (pinned[next] || step.is_some_and(|(r, _)| pinned[r]))
        {
            return None;
        }
        let (counter, acc) = (at(i), at(acc));
        temps.extend(local.into_iter().map(at));
        temps.extend([at(flag), at(tmp), at(next)]);
        if counter == acc
            || temps.iter().any(|r| *r == acc || *r == counter)
            || invariants
                .iter()
                .any(|r| *r == acc || *r == counter || temps.contains(r))
        {
            return None;
        }
        Some(Self {
            first,
            counter,
            acc,
            bound,
            stride,
            ty,
            term,
            scale,
            alternate,
            cost: cost as u64,
            filter,
            project,
            skip_cost: skip_cost as u64,
        })
    }

    // Commit only complete iterations. Replay the last successful iteration
    // through the normal dispatch to materialize every scratch write, even
    // for adversarial IR reading such a register after the loop. The regular
    // interpreter handles the first failing instruction at its original PC.
    pub fn advance(&self, frame: &mut [Slot], fuel: &mut u64) {
        let iterations = *fuel / self.cost;
        if iterations < 2 {
            return;
        }
        let bound = self.bound.read(frame);
        let step = self.stride.read(frame);
        let term = self.term.as_ref().map(|t| t.read(frame));
        // Dispatch once per loop, keeping the hot iteration monomorphic.
        macro_rules! run {
            ($t:ty) => {
                self.run::<$t>(frame, fuel, iterations, bound, step, term)
            };
        }
        match self.ty {
            Type::I8 => run!(i8),
            Type::I16 => run!(i16),
            Type::I32 => run!(i32),
            Type::I64 => run!(i64),
            Type::U8 => run!(u8),
            Type::U16 => run!(u16),
            Type::U32 => run!(u32),
            Type::U64 => run!(u64),
            Type::F32 => run!(f32),
            Type::F64 => run!(f64),
            _ => unreachable!(),
        }
    }
    fn run<T: Lane>(
        &self,
        frame: &mut [Slot],
        fuel: &mut u64,
        iterations: u64,
        bound: u64,
        step: u64,
        term: Option<u64>,
    ) {
        let mut i = T::read(frame[self.counter].0);
        let mut a = T::read(frame[self.acc].0);
        let bound = T::read(bound);
        let step = T::read(step);
        let term = term.map(T::read);
        let mut prev = (i, a);
        let mut remaining = iterations;
        if self.filter.is_some() || self.project.is_some() {
            let predicate = self
                .filter
                .as_ref()
                .map(|(op, r, swap)| (*op, T::read(r.read(frame)), *swap));
            let transform = self
                .project
                .as_ref()
                .map(|(op, r)| (*op, r.as_ref().map(|v| T::read(v.read(frame)))));
            let (mut x, mut sum) = (i, a);
            // Reserve one complete iteration for normal dispatch. All
            // conditionally written temporaries are confined to their block.
            let mut budget = *fuel;
            while budget >= 2 * self.cost && x < bound {
                let take = match predicate {
                    Some((Bin::Lt, b, false)) => x < b,
                    Some((Bin::Lt, b, true)) => x > b,
                    Some((Bin::Eq, b, _)) => x == b,
                    Some((Bin::Ne, b, _)) => x != b,
                    _ => true,
                };
                let Some(next) = x.checked_add(step) else {
                    break;
                };
                if take {
                    let v = match transform {
                        Some((Bin::Mul, r)) => x.checked_mul(r.unwrap_or(x)),
                        Some((Bin::Sub, r)) => x.checked_sub(r.unwrap_or(x)),
                        Some((Bin::Add, r)) => x.checked_add(r.unwrap_or(x)),
                        _ => Some(x),
                    };
                    let Some(result) = v.and_then(|n| sum.checked_add(n)) else {
                        break;
                    };
                    sum = result;
                    budget -= self.cost;
                } else {
                    if let Some(op) = self.alternate {
                        let Some(result) = (match op {
                            Bin::Add => sum.checked_add(x),
                            Bin::Sub => sum.checked_sub(x),
                            Bin::Mul => sum.checked_mul(x),
                            _ => unreachable!(),
                        }) else {
                            break;
                        };
                        sum = result;
                    }
                    budget -= self.skip_cost;
                }
                x = next;
            }
            *fuel = budget;
            frame[self.counter] = Slot(x.bits());
            frame[self.acc] = Slot(sum.bits());
            return;
        }
        let scale = self.scale.as_ref().map(|s| T::read(s.read(frame)));
        while remaining > 0 && i < bound {
            let base = if let Some(factor) = scale {
                let Some(product) = a.checked_mul(factor) else {
                    break;
                };
                product
            } else {
                a
            };
            let Some(sum) = base.checked_add(term.unwrap_or(i)) else {
                break;
            };
            let Some(next) = i.checked_add(step) else {
                break;
            };
            prev = (i, a);
            a = sum;
            i = next;
            remaining -= 1;
        }
        // Never canonicalize an untouched NaN payload. Only committed
        // arithmetic results are normalized when they leave the loop.
        let done = (iterations - remaining).saturating_sub(1);
        if done > 0 {
            *fuel -= done * self.cost;
            frame[self.counter] = Slot(prev.0.bits());
            frame[self.acc] = Slot(prev.1.bits());
        }
    }
}

trait Lane: Copy + PartialOrd {
    fn read(bits: u64) -> Self;
    fn bits(self) -> u64;
    fn checked_add(self, b: Self) -> Option<Self>;
    fn checked_sub(self, b: Self) -> Option<Self>;
    fn checked_mul(self, b: Self) -> Option<Self>;
}
macro_rules! integer {
    ($($t:ty),*)=>{$(
        impl Lane for $t {
            fn read(bits:u64)->Self {bits as Self}
            fn bits(self)->u64 {self as u64}
            fn checked_add(self,b:Self)->Option<Self>{self.checked_add(b)}
            fn checked_sub(self,b:Self)->Option<Self>{self.checked_sub(b)}
            fn checked_mul(self,b:Self)->Option<Self>{self.checked_mul(b)}
        }
    )*}
}
integer!(i8, i16, i32, i64, u8, u16, u32, u64);
macro_rules! float {
    ($t:ty) => {
        impl Lane for $t {
            fn read(bits: u64) -> Self {
                Self::from_bits(bits as _)
            }
            fn bits(self) -> u64 {
                if self.is_nan() { Self::NAN } else { self }.to_bits() as u64
            }
            fn checked_add(self, b: Self) -> Option<Self> {
                Some(self + b)
            }
            fn checked_sub(self, b: Self) -> Option<Self> {
                Some(self - b)
            }
            fn checked_mul(self, b: Self) -> Option<Self> {
                Some(self * b)
            }
        }
    };
}
float!(f32);
float!(f64);
