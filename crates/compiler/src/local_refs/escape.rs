//! Parameter summaries over verified register IR. Passing a reference back
//! to the caller propagates its origins; retaining it is a separate effect.
use super::*;
use fixedbitset::FixedBitSet;
use petgraph::{
    algo::kosaraju_scc,
    graph::{DiGraph, NodeIndex},
};

#[derive(Default, PartialEq)]
pub(super) struct Summary {
    pub(super) retained: FixedBitSet,
    pub(super) returned: FixedBitSet,
}

fn reference(types: &Registry, t: Type) -> bool {
    matches!(
        types.descriptor(t).map(|d| &d.kind),
        Some(Kind::Ref(_) | Kind::MutRef(_))
    )
}

pub(super) fn analyze(module: &VerifiedIr) -> Option<Vec<Summary>> {
    let fs = module.functions();
    let types = module.registry();
    let candidate = |f: &Function| {
        f.code
            .iter()
            .any(|i| matches!(i.op, Op::Native(_, Native::RefNew(_), _)))
            && f.code.iter().any(|i| match &i.op {
                Op::Call(_, _, args) => args.iter().any(|&a| reference(types, f.regs[a])),
                _ => false,
            })
    };
    if !fs.iter().any(candidate) {
        return None;
    }
    solve(types, fs, 2_000_000)
}

fn solve(types: &Registry, fs: &[Function], mut budget: usize) -> Option<Vec<Summary>> {
    let mut graph = DiGraph::<(), ()>::with_capacity(fs.len(), 0);
    let mut summaries: Vec<_> = fs
        .iter()
        .map(|_| {
            graph.add_node(());
            Summary::default()
        })
        .collect();
    for (id, f) in fs.iter().enumerate() {
        for i in &f.code {
            if let Op::Call(_, target, _) = i.op {
                graph.add_edge(NodeIndex::new(id), NodeIndex::new(target), ());
            }
        }
    }
    // Iterative SCC traversal visits callees first. Charge every iteration,
    // including mutually recursive functions and register-flow cycles.
    for component in kosaraju_scc(&graph) {
        let recursive = component.len() > 1 || graph.contains_edge(component[0], component[0]);
        loop {
            let mut changed = false;
            for node in &component {
                let id = node.index();
                let f = &fs[id];
                if !f.regs[..f.params].iter().any(|&t| reference(types, t)) {
                    continue;
                }
                let next = summarize(types, f, &summaries, &mut budget)?;
                if next != summaries[id] {
                    summaries[id] = next;
                    changed = true;
                }
            }
            if !recursive || !changed {
                break;
            }
        }
    }
    Some(summaries)
}

fn propagate(sets: &mut [FixedBitSet], dst: Reg, src: Reg) -> bool {
    if src == dst || sets[src].is_subset(&sets[dst]) {
        return false;
    }
    let (l, r) = sets.split_at_mut(src.max(dst));
    if dst > src {
        r[0].union_with(&l[src]);
    } else {
        l[dst].union_with(&r[0]);
    }
    true
}

fn summarize(
    types: &Registry,
    f: &Function,
    all: &[Summary],
    budget: &mut usize,
) -> Option<Summary> {
    let mut result = Summary::default();
    let words = f.params.div_ceil(usize::BITS as usize);
    *budget = budget.checked_sub(f.regs.len() * words)?;
    let mut origins = vec![FixedBitSet::default(); f.regs.len()];
    for (i, set) in origins[..f.params].iter_mut().enumerate() {
        if reference(types, f.regs[i]) {
            set.grow(i + 1);
            set.insert(i);
        }
    }
    loop {
        let mut changed = false;
        for i in &f.code {
            *budget = budget.checked_sub(words)?;
            match &i.op {
                Op::Move(d, s) => changed |= propagate(&mut origins, *d, *s),
                Op::Native(d, Native::RefProject(..), args) => {
                    changed |= propagate(&mut origins, *d, args[0])
                }
                Op::Native(_, Native::RefGet | Native::RefLoadField(_), _) => {}
                Op::Native(_, Native::RefSet | Native::RefStoreField(_), args) => {
                    result.retained.union_with(&origins[args[1]])
                }
                Op::Return(r) => result.returned.union_with(&origins[*r]),
                Op::Call(d, id, args) => {
                    *budget = budget.checked_sub(words * args.len())?;
                    let callee = &all[*id];
                    for (idx, &arg) in args.iter().enumerate() {
                        if callee.retained.contains(idx) {
                            result.retained.union_with(&origins[arg]);
                        }
                        if callee.returned.contains(idx) {
                            changed |= propagate(&mut origins, *d, arg);
                        }
                    }
                }
                Op::Select(..) => {
                    result.retained.grow(f.params);
                    result.retained.insert_range(..);
                    return Some(result);
                }
                // Unknown natives, captures, aggregates and spawned tasks may
                // outlive this frame. Never rely on a host no-escape promise.
                Op::Native(_, _, args)
                | Op::Spawn(_, args)
                | Op::Fork(_, _, args)
                | Op::Pack(_, _, args) => {
                    *budget = budget.checked_sub(words * args.len())?;
                    for &r in args {
                        result.retained.union_with(&origins[r]);
                    }
                }
                Op::Yield(Some(r)) | Op::Exchange(_, Some(r)) | Op::SetField(_, _, r) => {
                    result.retained.union_with(&origins[*r])
                }
                Op::Const(..)
                | Op::Binary(..)
                | Op::Neg(..)
                | Op::Convert(..)
                | Op::TypeOf(..)
                | Op::Jump(..)
                | Op::JumpIfFalse(..)
                | Op::Is(..)
                | Op::Read(..)
                | Op::InvalidVariant
                | Op::Yield(None)
                | Op::Exchange(_, None) => {}
            }
        }
        if !changed {
            return Some(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recursive_summaries_distinguish_returns_from_retention() {
        let m = crate::compile_ir(
            br#"
            import fn save(p:&mut i64);
            fn first(a:&mut i64,b:&mut i64,flag:bool)->&mut i64{
                if flag {return a;}
                second(a,b,true)
            }
            fn second(a:&mut i64,b:&mut i64,flag:bool)->&mut i64{
                save(b);
                first(a,b,flag)
            }
            fn relay(a:&mut i64,b:&mut i64){
                save(first(a,b,false));
            }
        "#,
        )
        .unwrap();
        let fs = m.functions();
        assert!(solve(m.registry(), fs, 1).is_none());
        let results = solve(m.registry(), fs, 20000).unwrap();
        let get = |name: &str| &results[fs.iter().position(|f| &*f.name == name).unwrap()];
        for name in ["first", "second"] {
            assert_eq!(get(name).returned.ones().collect::<Vec<_>>(), [0]);
            assert_eq!(get(name).retained.ones().collect::<Vec<_>>(), [1]);
        }
        assert_eq!(get("relay").retained.ones().collect::<Vec<_>>(), [0, 1]);
    }
}
