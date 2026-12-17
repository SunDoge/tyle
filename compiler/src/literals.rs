//! Partial evaluation of straight-line immutable text and table expressions.
//! Keep dynamic lookups checked, and abandon the transform at any effect,
//! possible lost trap, unknown instruction or staging limit.
use super::*;
use std::rc::Rc;

#[derive(Clone)]
enum Fact {
    Value(Value),
    Text(Vec<u8>),
    Hole(Reg, Vec<u8>, Vec<u8>),
    Map(Vec<(Box<[u8]>, Value)>),
    Query(Reg, Box<TextCases>),
}
fn account(work: &mut usize, len: usize) -> Option<()> {
    *work = work.checked_sub(len)?;
    Some(())
}
fn concat(a: &Fact, b: &Fact, work: &mut usize) -> Option<Fact> {
    use Fact::*;
    let join = |a: &[u8], b: &[u8], work: &mut usize| {
        account(work, a.len() + b.len())?;
        Some([a, b].concat())
    };
    match (a, b) {
        (Text(a), Text(b)) => Some(Text(join(a, b, work)?)),
        (Text(l), Hole(r, a, b)) => {
            account(work, b.len())?;
            Some(Hole(*r, join(l, a, work)?, b.clone()))
        }
        (Hole(r, a, b), Text(h)) => {
            account(work, a.len())?;
            Some(Hole(*r, a.clone(), join(b, h, work)?))
        }
        _ => None,
    }
}
fn candidate(f: &Function, work: &mut usize) -> Option<Box<[Instruction]>> {
    use Fact::*;
    use tyle_vm::Value as V;
    if f.code.len() > 128 || f.params > 1 || !(f.result.is_numeric() || f.result == Type::Bool) {
        return None;
    }
    let (last, body) = f.code.split_last()?;
    let Op::Return(out) = last.op else {
        return None;
    };
    if !body
        .iter()
        .any(|i| matches!(i.op, Op::Native(_, Native::Literal(..), _)))
    {
        return None;
    }
    let mut facts = vec![None; f.regs.len()];
    if f.params == 1 {
        if !matches!(f.regs[0], Type::Str | Type::Bytes) {
            return None;
        }
        facts[0] = Some(Rc::new(Hole(0, vec![], vec![])));
    }
    let mut span = last.span;
    let mut must_return = None;
    for ins in body {
        account(work, 1)?;
        let get = |r: Reg| facts[r].as_deref();
        let (d, fact) = match &ins.op {
            Op::Const(d, v) => (*d, Value(*v)),
            Op::Move(d, r) => {
                facts[*d] = Some(facts[*r].clone()?);
                continue;
            }
            Op::Native(d, n, args) => {
                let v = match (n, &**args) {
                    (Native::Literal(_, b), []) => {
                        account(work, b.len())?;
                        Text(b.to_vec())
                    }
                    (Native::Concat, [a, b]) => concat(get(*a)?, get(*b)?, work)?,
                    (Native::Map(_), []) => Map(vec![]),
                    (Native::Put, [m, k, v]) => {
                        let (Map(map), Text(key), Value(val)) = (get(*m)?, get(*k)?, get(*v)?)
                        else {
                            return None;
                        };
                        if map.len() >= 32 {
                            return None;
                        }
                        account(
                            work,
                            map.iter().map(|(k, _)| k.len() + 1).sum::<usize>() + key.len(),
                        )?;
                        let mut entries = map.clone();
                        if let Some((_, old)) = entries.iter_mut().find(|(k, _)| **k == **key) {
                            *old = *val;
                        } else {
                            entries.push((key.clone().into(), *val));
                        }
                        Map(entries)
                    }
                    (Native::Get, [m, k]) => {
                        let Map(map) = get(*m)? else { return None };
                        span = ins.span;
                        match get(*k)? {
                            Text(key) => Value(map.iter().find(|(k, _)| **k == **key)?.1),
                            Hole(r, a, b)
                                if a.is_empty() && b.is_empty() && must_return.is_none() =>
                            {
                                // A miss is observable even when its result isn't used.
                                account(
                                    work,
                                    map.iter().map(|(k, _)| k.len() + size_of::<V>()).sum(),
                                )?;
                                let q = TextCases::new(f.regs[*r], f.regs[*d], map.clone(), None)?;
                                let value = Rc::new(Query(*r, Box::new(q)));
                                must_return = Some((value.clone(), span));
                                facts[*d] = Some(value);
                                continue;
                            }
                            _ => return None,
                        }
                    }
                    _ => return None,
                };
                (*d, v)
            }
            Op::Binary(d, op @ (Bin::Eq | Bin::Ne), a, b) => {
                let eq = matches!(op, Bin::Eq);
                span = ins.span;
                let v = match (get(*a)?, get(*b)?) {
                    (Text(x), Text(y)) => Value(V::Bool((x == y) == eq)),
                    (Text(x), Hole(r, p, s)) | (Hole(r, p, s), Text(x)) => {
                        let pattern = x.strip_prefix(p.as_slice())?.strip_suffix(s.as_slice())?;
                        account(work, pattern.len() + size_of::<V>())?;
                        let q = TextCases::new(
                            f.regs[*r],
                            Type::Bool,
                            vec![(pattern.into(), V::Bool(eq))],
                            Some(V::Bool(!eq)),
                        )?;
                        Query(*r, Box::new(q))
                    }
                    _ => return None,
                };
                (*d, v)
            }
            _ => return None,
        };
        facts[d] = Some(Rc::new(fact));
    }
    let fact = facts[out].as_ref()?;
    if let Some((q, location)) = must_return {
        if !Rc::ptr_eq(&q, fact) {
            return None;
        }
        span = location;
    }
    let op = match &**fact {
        Value(v) => Op::Const(out, *v),
        Query(r, t) => Op::Native(out, Native::TextCases(t.clone()), Box::new([*r])),
        _ => return None,
    };
    Some(Box::new([Instruction { op, span }, last.clone()]))
}

pub(super) fn fold(module: VerifiedModule) -> Result<VerifiedModule> {
    let mut work = 1 << 20;
    let patches: Vec<_> = module
        .functions()
        .iter()
        .enumerate()
        .filter_map(|(id, f)| {
            scalar_arrays(f)
                .or_else(|| candidate(f, &mut work))
                .map(|code| (id, code))
        })
        .collect();
    if patches.is_empty() {
        return Ok(module);
    }
    let (types, mut functions) = module.into_ir();
    for (id, code) in patches {
        functions[id].code = code;
    }
    verify_with(types, functions).map_err(Into::into)
}

// Scalar replacement for straight-line, write-once registers. Keep all
// producers that could trap. Bail out if any array escapes, an element might
// change after capture, or a bounds check cannot be proven at compile time.
fn scalar_arrays(f: &Function) -> Option<Box<[Instruction]>> {
    if !f
        .code
        .iter()
        .any(|i| matches!(i.op, Op::Native(_, Native::Array(_), _)))
    {
        return None;
    }
    let mut written = vec![false; f.regs.len()];
    written[..f.params].fill(true);
    let mut aliases = vec![None; f.regs.len()];
    let mut constants = vec![None; f.regs.len()];
    let mut used = vec![false; f.regs.len()];
    let mut code = Vec::with_capacity(f.code.len());
    let scalar = |r: Reg| f.regs[r].is_numeric() || f.regs[r] == Type::Bool;
    let (last, body) = f.code.split_last()?;
    let Op::Return(r) = last.op else { return None };
    if !scalar(r) {
        return None;
    }
    used[r] = true;
    for inst in body {
        let (dst, op) = match &inst.op {
            Op::Const(d, v) => {
                if let Value::I64(n) = v {
                    constants[*d] = usize::try_from(*n).ok();
                }
                (*d, Some(inst.op.clone()))
            }
            Op::Move(d, s) if aliases[*s].is_some() => {
                aliases[*d] = aliases[*s];
                (*d, None)
            }
            Op::Native(d, Native::Array(_), items) if items.iter().all(|&r| scalar(r)) => {
                aliases[*d] = Some(&items[..]);
                (*d, None)
            }
            Op::Native(d, Native::Get, args) => {
                let source = *aliases[args[0]]?.get(constants[args[1]]?)?;
                used[source] = true;
                (*d, Some(Op::Move(*d, source)))
            }
            Op::Native(d, Native::Length, args) => {
                let len = aliases[args[0]]?.len();
                constants[*d] = Some(len);
                (*d, Some(Op::Const(*d, Value::I64(len as i64))))
            }
            Op::Move(d, s) | Op::Neg(d, s) | Op::Convert(d, s) if scalar(*s) => {
                used[*s] = true;
                constants[*d] = if matches!(inst.op, Op::Move(..)) {
                    constants[*s]
                } else {
                    None
                };
                (*d, Some(inst.op.clone()))
            }
            Op::Binary(d, _, a, b) if scalar(*a) && scalar(*b) => {
                used[*a] = true;
                used[*b] = true;
                (*d, Some(inst.op.clone()))
            }
            _ => return None,
        };
        if std::mem::replace(&mut written[dst], true) {
            return None;
        }
        if let Some(op) = op {
            code.push(Instruction {
                op,
                span: inst.span,
            });
        }
    }
    code.retain(|inst| !matches!(inst.op,Op::Const(dst,_) if !used[dst]));
    code.push(last.clone());
    Some(code.into())
}
