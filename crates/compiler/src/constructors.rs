//! Inline small aggregate constructors inside loops. Fuse private
//! array builders and lift constant aggregate fields out of the loop.
use super::*;

// Charge even failed attempts so recursive call graphs cannot amplify work.
const SITE_BUDGET: usize = 32;
const MAX_DEPTH: usize = 4;

fn operands(op: &mut Op, mut read: impl FnMut(&mut Reg)) -> Option<&mut Reg> {
    use Op::*;
    match op {
        Const(d, _) => Some(d),
        Move(d, s) | Neg(d, s) | Convert(d, s) | TypeOf(d, s) | Read(d, s, ..) | Is(d, s, _) => {
            read(s);
            Some(d)
        }
        Binary(d, _, a, b) => {
            read(a);
            read(b);
            Some(d)
        }
        Call(d, _, a) | Native(d, _, a) | Pack(d, _, a) => {
            a.iter_mut().for_each(read);
            Some(d)
        }
        Spawn(_, a) => {
            a.iter_mut().for_each(read);
            None
        }
        JumpIfFalse(s, _) | Return(s) | Yield(Some(s)) => {
            read(s);
            None
        }
        Select(..) | Yield(None) | Jump(_) | InvalidVariant => None,
    }
}

fn target(op: &mut Op) -> Option<&mut usize> {
    match op {
        Op::Jump(t) | Op::JumpIfFalse(_, t) => Some(t),
        _ => None,
    }
}

struct Expansion<'a> {
    functions: &'a [Function],
    regs: Vec<Type>,
    code: Vec<Instruction>,
}

impl Expansion<'_> {
    // Require sequential fresh destinations and a final pack. In particular,
    // the call destination isn't touched until all arguments have been read.
    fn expand(
        &mut self,
        id: usize,
        args: &[Reg],
        dst: Reg,
        depth: usize,
        budget: &mut usize,
    ) -> Option<()> {
        let f = &self.functions[id];
        let (last, body) = f.code.split_last()?;
        if depth == 0
            || body.len() > 8
            || f.regs.len() > 24
            || f.regs.len() != args.len() + body.len()
            || !matches!(last.op, Op::Return(r) if r + 1 == f.regs.len())
            || !matches!(body.last()?.op, Op::Pack(..))
        {
            return None;
        }
        *budget = budget.checked_sub(body.len())?;
        let mut map = args.to_vec();
        for i in body {
            match &i.op {
                Op::Const(..) | Op::Read(..) | Op::Move(..) => {}
                Op::Native(_, Native::Array(_) | Native::Push, a)
                | Op::Call(_, _, a)
                | Op::Pack(_, _, a)
                    if a.len() <= 16 => {}
                _ => return None,
            }
            let mut inst = i.clone();
            let d = operands(&mut inst.op, |s| *s = map[*s])?;
            if *d != map.len() {
                return None;
            }
            let out = if *d + 1 == f.regs.len() {
                dst
            } else {
                if self.regs.len() >= MAX_REGS {
                    return None;
                }
                self.regs.push(f.regs[*d]);
                self.regs.len() - 1
            };
            *d = out;
            map.push(out);
            if let Op::Call(_, callee, inputs) = &inst.op {
                self.expand(*callee, inputs, out, depth - 1, budget)?;
            } else {
                self.code.push(inst);
            }
        }
        Some(())
    }
}

fn rewrite(types: &Registry, fs: &[Function], f: &Function, work: &mut usize) -> Option<Function> {
    // This pass only relocates single-target jumps.
    if f.code.iter().any(|i| matches!(i.op, Op::Select(..))) {
        return None;
    }
    let end = loop_ends(f);
    if !end.iter().any(|&p| p != 0) {
        return None;
    }
    let mut plan = Expansion {
        functions: fs,
        regs: f.regs.to_vec(),
        code: Vec::new(),
    };
    let mut offsets = Vec::new();
    let mut changed = false;
    let mut until = 0;
    let mut has_builder = false;
    for (pc, i) in f.code.iter().enumerate() {
        offsets.push(plan.code.len());
        until = until.max(end[pc]);
        has_builder |= pc < until && matches!(i.op, Op::Native(_, Native::Push, _) | Op::Pack(..));
        if pc < until
            && let Op::Call(d, id, args) = &i.op
            && *work >= SITE_BUDGET
        {
            *work -= SITE_BUDGET;
            let mut budget = SITE_BUDGET;
            let before = plan.regs.len();
            if plan.expand(*id, args, *d, MAX_DEPTH, &mut budget).is_some() {
                changed = true;
                continue;
            }
            plan.regs.truncate(before);
            plan.code.truncate(offsets[pc]);
        }
        plan.code.push(i.clone());
    }
    if !changed && !has_builder {
        return None;
    }
    for i in &mut plan.code {
        if let Some(t) = target(&mut i.op) {
            *t = offsets[*t];
        }
    }
    let mut out = Function {
        name: f.name.clone(),
        params: f.params,
        result: f.result,
        regs: plan.regs.into(),
        code: plan.code.into(),
    };
    let optimized = simplify(types, &mut out);
    (changed || optimized).then_some(out)
}

fn loop_ends(f: &Function) -> Vec<usize> {
    let mut end = vec![0; f.code.len()];
    for (pc, i) in f.code.iter().enumerate() {
        if let Op::Jump(t) | Op::JumpIfFalse(_, t) = i.op
            && t < pc
        {
            end[t] = end[t].max(pc);
        }
    }
    end
}

fn simplify(types: &Registry, f: &mut Function) -> bool {
    let mut entry = vec![false; f.code.len()];
    let mut writes = vec![0usize; f.regs.len()];
    writes[..f.params].fill(1);
    for (pc, i) in f.code.iter_mut().enumerate() {
        if let Some(t) = target(&mut i.op) {
            entry[*t] = true;
        }
        if matches!(
            i.op,
            Op::Jump(_) | Op::JumpIfFalse(..) | Op::Return(_) | Op::InvalidVariant
        ) && pc + 1 < entry.len()
        {
            entry[pc + 1] = true;
        }
        if let Some(d) = operands(&mut i.op, |_| {}) {
            writes[*d] += 1;
        }
    }
    // Only forward within a block. A single static write in a loop can
    // produce a different value on the next iteration.
    let mut aliases: Vec<_> = (0..f.regs.len()).collect();
    let mut definitions = vec![None::<usize>; f.regs.len()];
    let mut uses = vec![0usize; f.regs.len()];
    let mut block = 0;
    for (pc, starts_block) in entry.iter().copied().enumerate() {
        if starts_block {
            block = pc;
        }
        let (prev, rest) = f.code.split_at_mut(pc);
        let op = &mut rest[0].op;
        operands(op, |s| {
            if let Some(def) = definitions[*s]
                && def >= block
            {
                *s = aliases[*s];
            }
        });
        if let Op::Read(d, s, tag, k) = *op
            && let Some(def) = definitions[s]
            && def >= block
            && let Op::Pack(_, t, args) = &prev[def].op
            && tag == *t
            && writes[args[k]] == 1
        {
            *op = Op::Move(d, args[k]);
        }
        match *op {
            Op::Pack(d, ..) if writes[d] == 1 => definitions[d] = Some(pc),
            Op::Move(d, s) if writes[d] == 1 && writes[s] == 1 => {
                aliases[d] = s;
                definitions[d] = Some(pc);
            }
            _ => {}
        }
        operands(op, |s| uses[*s] += 1);
    }
    let mut keep = vec![true; f.code.len()];
    for (pc, i) in f.code.iter_mut().enumerate().rev() {
        if matches!(i.op, Op::Pack(d, ..) | Op::Move(d, _) if uses[d] == 0) {
            keep[pc] = false;
            operands(&mut i.op, |s| uses[*s] -= 1);
        }
    }
    let ends = loop_ends(f);
    fuse_arrays(f, &entry, &ends, &writes, &uses, &mut keep);
    let lifted = invariants(types, f, &ends, &writes, &mut keep);
    let changed = keep.contains(&false);
    compact(f, keep, lifted);
    changed
}

// A private immutable append chain can materialize just its final array.
// Never delay an allocation across a branch, call, trap or another allocation.
// Unique definitions prevent a captured element changing before the last push.
fn fuse_arrays(
    f: &mut Function,
    entry: &[bool],
    ends: &[usize],
    writes: &[usize],
    uses: &[usize],
    keep: &mut [bool],
) {
    let mut candidate = None::<usize>;
    let mut until = 0;
    for pc in 0..f.code.len() {
        until = until.max(ends[pc]);
        if entry[pc] {
            candidate = None;
        }
        if !keep[pc] || pc >= until {
            continue;
        }
        let (prev, rest) = f.code.split_at_mut(pc);
        let op = &mut rest[0].op;
        match op {
            Op::Const(..) | Op::Move(..) | Op::Pack(..) => continue,
            Op::Native(d, Native::Push, args) => {
                if let Some(start) = candidate.take()
                    && let Op::Native(src, Native::Array(ty), items) = &prev[start].op
                    && args[0] == *src
                {
                    let mut values = items.to_vec();
                    values.push(args[1]);
                    *op = Op::Native(*d, Native::Array(*ty), values.into());
                    keep[start] = false;
                }
            }
            _ => {}
        }
        candidate = match op {
            Op::Native(d, Native::Array(_), items)
                if uses[*d] == 1
                    && writes[*d] == 1
                    && items.len() < 16
                    && items.iter().all(|&s| writes[s] == 1) =>
            {
                Some(pc)
            }
            _ => None,
        };
    }
}

// Only speculate infallible, allocation-free values built entirely from
// constants. Bound extra work on zero-trip paths and newly pinned slots.
// The verifier rejects any incoming edge that bypasses a required definition.
fn invariants(
    types: &Registry,
    f: &Function,
    ends: &[usize],
    writes: &[usize],
    keep: &mut [bool],
) -> Vec<(usize, Instruction)> {
    let mut lifted = Vec::new();
    let mut header = 0;
    let mut until = 0;
    let mut room = 32;
    let mut constant = vec![None; f.regs.len()];
    for (pc, i) in f.code.iter().enumerate() {
        if pc >= until {
            header = pc;
        }
        until = until.max(ends[pc]);
        if pc >= until || !keep[pc] {
            continue;
        }
        let d = match &i.op {
            Op::Const(d, _) => *d,
            Op::Pack(d, _, inputs) if inputs.iter().all(|&r| constant[r] == Some(header)) => *d,
            _ => continue,
        };
        let width = types.width(f.regs[d]);
        if writes[d] == 1 && width <= room {
            room -= width;
            constant[d] = Some(header);
            keep[pc] = false;
            lifted.push((header, i.clone()));
        }
    }
    lifted
}

// Wide registers have dedicated storage, even when unused. Drop those
// eliminated by forwarding and retarget branches past deleted instructions.
fn compact(f: &mut Function, keep: Vec<bool>, lifted: Vec<(usize, Instruction)>) {
    let mut offsets = Vec::new();
    let mut code = Vec::new();
    let mut live = vec![false; f.regs.len()];
    live[..f.params].fill(true);
    let mut prelude = lifted.into_iter().peekable();
    for (pc, i) in std::mem::take(&mut f.code)
        .into_vec()
        .into_iter()
        .enumerate()
    {
        while prelude.peek().is_some_and(|(header, _)| *header == pc) {
            code.push(prelude.next().unwrap().1);
        }
        offsets.push(code.len());
        if keep[pc] && !matches!(i.op, Op::Jump(t) if t == pc + 1) {
            code.push(i);
        }
    }
    for i in &mut code {
        if let Some(d) = operands(&mut i.op, |s| live[*s] = true) {
            live[*d] = true;
        }
    }
    let mut regs = Vec::new();
    let map: Vec<_> = live
        .iter()
        .zip(&f.regs)
        .map(|(&used, &ty)| {
            let r = regs.len();
            if used {
                regs.push(ty);
            }
            r
        })
        .collect();
    for i in &mut code {
        if let Some(t) = target(&mut i.op) {
            *t = offsets[*t];
        }
        if let Some(d) = operands(&mut i.op, |s| *s = map[*s]) {
            *d = map[*d];
        }
    }
    f.code = code.into();
    f.regs = regs.into();
}

pub(super) fn optimize(module: VerifiedModule) -> VerifiedModule {
    let mut work = MAX_CODE;
    let fs = module.functions();
    let patches: Vec<_> = fs
        .iter()
        .map(|f| rewrite(module.registry(), fs, f, &mut work))
        .collect();
    if patches.iter().all(Option::is_none) {
        return module;
    }
    let functions = patches
        .into_iter()
        .zip(fs)
        .map(|(patch, f)| {
            patch.unwrap_or_else(|| Function {
                name: f.name.clone(),
                params: f.params,
                result: f.result,
                regs: f.regs.clone(),
                code: f.code.clone(),
            })
        })
        .collect();
    module.try_rewrite(functions)
}
