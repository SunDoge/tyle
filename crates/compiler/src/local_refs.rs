//! Eliminate private cells only when every use is a known load or store.
//! A reference that reaches a call, closure, aggregate or return stays traced.
mod escape;
mod inline;
use super::*;
use constructors::{compact, loop_ends, operands};

#[derive(Clone, Copy)]
struct Place {
    root: Reg,
    field: Option<usize>,
}

pub(super) fn optimize(module: VerifiedIr) -> VerifiedIr {
    let summaries = escape::analyze(&module);
    let mut budget = MAX_CODE;
    let patches = module
        .functions()
        .iter()
        .map(|f| {
            if !f
                .code
                .iter()
                .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _)))
                || f.code.iter().any(|i| matches!(i.op, Op::Select(..)))
            {
                return None;
            }
            let expanded = summaries
                .as_ref()
                .and_then(|s| inline::expand(f, module.functions(), s, &mut budget));
            rewrite(
                module.registry(),
                expanded.unwrap_or_else(|| Function {
                    name: f.name.clone(),
                    params: f.params,
                    result: f.result,
                    regs: f.regs.clone(),
                    code: f.code.clone(),
                }),
            )
        })
        .collect();
    apply_patches(module, patches)
}

fn rewrite(types: &Registry, mut out: Function) -> Option<Function> {
    let mut defs = vec![0usize; out.regs.len()];
    defs[..out.params].fill(1);
    let mut used = vec![false; out.regs.len()];
    for i in &mut out.code {
        if let Some(d) = operands(&mut i.op, |r| used[*r] = true) {
            defs[*d] += 1;
        }
    }
    // One allocation per activation. A loop-local handle could retain a
    // previous iteration's identity, so leave those cells alone.
    let mut alias = vec![None::<Place>; out.regs.len()];
    let mut end = 0;
    for (pc, (inst, last)) in out.code.iter().zip(loop_ends(&out)).enumerate() {
        end = end.max(last);
        // A loop can copy a stable outer handle, but must not merge
        // distinct allocations made on different iterations.
        match &inst.op {
            Op::Native(d, Native::RefNew(_), a) if defs[*d] == 1 && (pc > end || end == 0) => {
                let t = out.regs[a[0]];
                if t.is_numeric()
                    || t == Type::Bool
                    || matches!(types.descriptor(t).map(|d| &d.kind), Some(Kind::Struct(_)))
                {
                    alias[*d] = Some(Place {
                        root: *d,
                        field: None,
                    });
                }
            }
            Op::Move(d, s) if defs[*d] == 1 => alias[*d] = alias[*s],
            Op::Native(d, Native::RefProject(_, k), a) if defs[*d] == 1 && a.len() == 1 => {
                if let Some(mut place) = alias[a[0]] {
                    if k.is_some() && place.field.is_some() {
                        continue;
                    }
                    place.field = k.or(place.field);
                    alias[*d] = Some(place);
                }
            }
            _ => {}
        }
    }
    let mut escapes = vec![false; out.regs.len()];
    for inst in &mut out.code {
        match &inst.op {
            Op::Move(d, _) | Op::Native(d, Native::RefProject(..), _) if alias[*d].is_some() => {
                continue;
            }
            Op::Native(d, n, a)
                if matches!(
                    n,
                    Native::RefGet
                        | Native::RefSet
                        | Native::RefLoadField(_)
                        | Native::RefStoreField(_)
                ) =>
            {
                // A store whose boolean result is observed cannot turn into
                // a result-less instruction. Only collapse one projection.
                if let Some(place) = alias[a[0]]
                    && ((matches!(n, Native::RefLoadField(_) | Native::RefStoreField(_))
                        && place.field.is_some())
                        || (a.len() == 2 && used[*d]))
                {
                    escapes[place.root] = true;
                }
                if a.len() == 2
                    && let Some(place) = alias[a[1]]
                {
                    escapes[place.root] = true;
                }
            }
            _ => {
                operands(&mut inst.op, |r| {
                    if let Some(place) = alias[*r] {
                        escapes[place.root] = true;
                    }
                });
            }
        }
    }
    let local = |r: Reg| alias[r].filter(|p| !escapes[p.root]);
    let mut keep = vec![true; out.code.len()];
    let mut changed = false;
    for (pc, inst) in out.code.iter_mut().enumerate() {
        match &inst.op {
            Op::Native(d, Native::RefNew(_), a) if local(*d).is_some() => {
                changed = true;
                out.regs[*d] = out.regs[a[0]];
                inst.op = Op::Move(*d, a[0]);
            }
            Op::Move(d, _) | Op::Native(d, Native::RefProject(..), _) if local(*d).is_some() => {
                keep[pc] = false
            }
            Op::Native(d, n, a) if !a.is_empty() => {
                let Some(Place { root, field }) = local(a[0]) else {
                    continue;
                };
                inst.op = match n {
                    Native::RefGet => {
                        field.map_or(Op::Move(*d, root), |k| Op::Read(*d, root, 0, k))
                    }
                    Native::RefSet => {
                        field.map_or(Op::Move(root, a[1]), |k| Op::SetField(root, k, a[1]))
                    }
                    Native::RefLoadField(k) => Op::Read(*d, root, 0, *k),
                    Native::RefStoreField(k) => Op::SetField(root, *k, a[1]),
                    _ => continue,
                };
            }
            _ => {}
        }
    }
    if !changed {
        return None;
    }
    compact(&mut out, keep, vec![]);
    Some(out)
}
