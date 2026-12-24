use super::*;
use std::collections::{BTreeSet, VecDeque};

pub const MAX_REGS: usize = 1024;
pub const MAX_CODE: usize = 65536;
const MAX_WORK: usize = 16_000_000;

#[derive(Debug, PartialEq, Eq, snafu::Snafu)]
#[snafu(display("{message} at bytes {}..{}", span.start, span.end))]
pub struct VerifyError {
    pub message: &'static str,
    pub span: Span,
}
fn error(message: &'static str, span: Span) -> VerifyError {
    VerifyError { message, span }
}

pub fn verify(functions: Box<[Function]>) -> Result<VerifiedModule, VerifyError> {
    verify_with(Registry::default(), functions)
}
pub fn verify_with(
    mut types: Registry,
    functions: Box<[Function]>,
) -> Result<VerifiedModule, VerifyError> {
    types.validate().map_err(|m| error(m, Span::default()))?;
    check(&types, &functions)?;
    Ok(build(types, functions))
}

impl VerifiedModule {
    /// Recheck a compiler rewrite against the same frozen type registry.
    /// Keep the verified original if expansion exceeds a verification limit.
    pub fn try_rewrite(self, functions: Box<[Function]>) -> Self {
        if check(self.registry(), &functions).is_err() {
            return self;
        }
        build(self.types, functions)
    }
}

fn check(types: &Registry, functions: &[Function]) -> Result<(), VerifyError> {
    let limit = || error("module limit exceeded", Span::default());
    // A verified body is nonempty. The aggregate instruction budget below
    // therefore also bounds every zero-based function index to u16.
    const _: () = assert!(MAX_CODE <= u16::MAX as usize + 1);
    for ty in types.declarations() {
        if let Some(Kind::Closure {
            inputs,
            result,
            captures,
            dispatch,
        }) = types.descriptor(ty).map(|d| &d.kind)
        {
            if captures.is_empty() && dispatch.is_none() {
                continue;
            }
            if !dispatch.and_then(|i| functions.get(i)).is_some_and(|f| {
                f.result == *result
                    && f.params == inputs.len() + 1
                    && f.regs.first() == Some(&ty)
                    && f.regs.get(1..f.params) == Some(inputs.as_slice())
            }) {
                return Err(error("invalid closure dispatcher", Span::default()));
            }
        }
    }
    let mut literal_bytes = 1usize << 20;
    let mut table_bytes = 1usize << 20;
    let mut remaining = MAX_CODE;
    let mut arguments = MAX_CODE * 4;
    let mut names = BTreeSet::new();
    for f in functions {
        if f.name.len() > 256 || f.regs.len() > MAX_REGS {
            return Err(limit());
        }
        if f.name.is_empty()
            || !names.insert(&f.name)
            || f.params > f.regs.len()
            || f.code.is_empty()
        {
            return Err(error("invalid function metadata", Span::default()));
        }
        remaining = remaining.checked_sub(f.code.len()).ok_or_else(limit)?;
        for i in &f.code {
            if let Op::Select(cases, _) = &i.op {
                if cases.is_empty() || cases.len() > MAX_TASKS {
                    return Err(limit());
                }
                for case in cases {
                    arguments = arguments
                        .checked_sub(1 + case.args.len())
                        .ok_or_else(limit)?;
                }
            }
            if let Op::Native(_, crate::Native::TextCases(c), _) = &i.op {
                table_bytes = table_bytes.checked_sub(c.size()).ok_or_else(limit)?;
            }
            if let Op::Native(_, crate::Native::Literal(_, b), _) = &i.op {
                literal_bytes = literal_bytes.checked_sub(b.len()).ok_or_else(limit)?;
            }
            if let Op::Native(_, _, a)
            | Op::Spawn(_, a)
            | Op::Fork(_, _, a)
            | Op::Call(_, _, a)
            | Op::Pack(_, _, a) = &i.op
            {
                arguments = arguments.checked_sub(a.len()).ok_or_else(limit)?;
            }
        }
    }
    // Bound the unrecycled layout before allocating analysis scratch space.
    for f in functions {
        let mut width = 0usize;
        for &t in &f.regs {
            if !types.valid(t) {
                return Err(limit());
            }
            width = width
                .checked_add(types.width(t))
                .filter(|&n| n <= MAX_FRAME)
                .ok_or_else(limit)?;
        }
    }
    let mut work = MAX_WORK;
    for f in functions {
        for i in &f.code {
            if !types.valid(f.result)
                || !valid(types, functions, f, &i.op)
                || i.span.start > i.span.end
            {
                return Err(error("invalid instruction", i.span));
            }
        }
        check_handles(types, f, functions)?;
        initialized(f, &mut work)?;
    }
    Ok(())
}

// The bool register is a private marker. A matching Start or Fork must exist;
// frame-local liveness and consumption remain runtime checks.
fn check_handles(
    types: &Registry,
    f: &Function,
    functions: &[Function],
) -> Result<(), VerifyError> {
    if !f.code.iter().any(|i| {
        matches!(
            i.op,
            Op::Fork(..)
                | Op::Select(..)
                | Op::Native(
                    _,
                    Native::Start(..) | Native::CancelTask | Native::Cancel,
                    _
                )
        )
    }) {
        return Ok(());
    }
    let mut handles = vec![None; f.regs.len()];
    for i in &f.code {
        let marker = match i.op {
            Op::Native(r, Native::Start(_, _, ty), _) => Some((r, ty)),
            Op::Fork(r, id, _) => Some((r, functions[id].result)),
            _ => None,
        };
        if let Some((r, ty)) = marker
            && handles[r].replace(ty).is_some()
        {
            return Err(error("duplicate task marker", i.span));
        }
    }
    for i in &f.code {
        match &i.op {
            Op::Select(cases, _) => {
                let mut seen = Bits::default();
                for c in cases {
                    if let Native::Wait(ty) | Native::TryWait(ty) = c.import {
                        let ty = if matches!(c.import, Native::TryWait(_)) {
                            types
                                .result_parts(ty)
                                .ok_or_else(|| error("invalid try_join type", c.span))?
                                .0
                        } else {
                            ty
                        };
                        let r = c.args[0];
                        if handles[r] != Some(ty) || seen.has(r) {
                            return Err(error("invalid select handle", c.span));
                        }
                        seen.insert(r);
                    }
                }
            }
            Op::Native(_, Native::CancelTask | Native::Cancel, args)
                if handles[args[0]].is_none() =>
            {
                return Err(error("invalid task cleanup", i.span));
            }
            _ => {}
        }
    }
    Ok(())
}

fn build(types: Registry, functions: Box<[Function]>) -> VerifiedModule {
    VerifiedModule {
        functions,
        types,
        archives: Box::default(),
        expanded: Default::default(),
    }
}
fn valid(types: &Registry, fs: &[Function], f: &Function, op: &Op) -> bool {
    use Op::*;
    use Type::Bool;
    let ty = |r: Reg| f.regs.get(r).copied();
    let target = |pc| pc < f.code.len();
    match *op {
        Const(d, v) => {
            ty(d) == Some(v.ty())
                && match v {
                    Value::Type(t) => types.valid(t),
                    Value::Ref(_) => false,
                    _ => true,
                }
        }
        Select(ref cases, fallback) => {
            fallback.is_none_or(target)
                && cases.iter().all(|case| {
                    matches!(
                        case.import,
                        crate::Native::Suspend(..)
                            | crate::Native::Wait(_)
                            | crate::Native::TryWait(_)
                            | crate::Native::ChannelSend
                            | crate::Native::Recv(_)
                    ) && case.span.start <= case.span.end
                        && target(case.target)
                        && case.args.len() <= MAX_REGS
                        && ty(case.dest).is_some()
                        && case
                            .args
                            .iter()
                            .map(|&r| ty(r))
                            .collect::<Option<Vec<_>>>()
                            .is_some_and(|ts| case.import.signature(types, &ts) == ty(case.dest))
                })
        }
        Native(d, ref n, ref args) => {
            !matches!(
                n,
                crate::Native::Wait(_)
                    | crate::Native::TryWait(_)
                    | crate::Native::ChannelSend
                    | crate::Native::Recv(_)
            ) && args.len() <= MAX_REGS
                && ty(d).is_some()
                && args
                    .iter()
                    .map(|&r| ty(r))
                    .collect::<Option<Vec<_>>>()
                    .is_some_and(|ts| n.signature(types, &ts) == ty(d))
        }
        SetField(d, k, v) => {
            let Some(Kind::Struct(record)) =
                ty(d).and_then(|t| types.descriptor(t)).map(|d| &d.kind)
            else {
                return false;
            };
            record
                .fields
                .get(k)
                .is_some_and(|(_, field)| Some(*field) == ty(v))
        }
        Pack(d, tag, ref args) => ty(d).and_then(|t| types.variant(t, tag)).is_some_and(|v| {
            args.len() == v.fields.len()
                && args
                    .iter()
                    .zip(&v.fields)
                    .all(|(&r, (_, t))| ty(r) == Some(*t))
        }),
        Is(d, s, tag) => ty(d) == Some(Bool) && ty(s).and_then(|t| types.variant(t, tag)).is_some(),
        Read(d, s, tag, index) => ty(s)
            .and_then(|t| types.field(t, tag, index))
            .is_some_and(|(_, t)| ty(d) == Some(t)),
        InvalidVariant => true,
        Move(d, s) => ty(d).is_some() && ty(d) == ty(s),
        Neg(d, s) => ty(s).is_some_and(Type::can_negate) && ty(d) == ty(s),
        Convert(d, s) => {
            ty(d) != ty(s)
                && ty(d).is_some_and(Type::is_numeric)
                && ty(s).is_some_and(Type::is_numeric)
        }
        TypeOf(d, s) => ty(d) == Some(Type::Type) && ty(s).is_some(),
        Binary(d, b, l, r) => {
            let input = ty(l);
            input.is_some()
                && input == ty(r)
                && match b {
                    Bin::Eq | Bin::Ne => {
                        types.scalar_equality(input.unwrap()) && ty(d) == Some(Bool)
                    }
                    Bin::Lt => input.is_some_and(Type::is_numeric) && ty(d) == Some(Bool),
                    _ => input.is_some_and(Type::is_numeric) && ty(d) == input,
                }
        }
        Jump(p) => target(p),
        JumpIfFalse(c, p) => ty(c) == Some(Bool) && target(p),
        Fork(d, id, ref args) => {
            ty(d) == Some(Bool)
                && fs.get(id).is_some_and(|g| {
                    args.len() == g.params
                        && args.iter().zip(&g.regs).all(|(&a, &t)| ty(a) == Some(t))
                })
        }
        Spawn(id, ref args) => fs.get(id).is_some_and(|g| {
            let unit = matches!(
                types.descriptor(g.result).map(|d| &d.kind),
                Some(Kind::Struct(v)) if v.fields.is_empty()
            );
            unit && types.name(g.result) == "void"
                && args.len() == g.params
                && args.iter().zip(&g.regs).all(|(&a, &t)| ty(a) == Some(t))
        }),
        Call(d, id, ref args) => fs.get(id).is_some_and(|g| {
            ty(d) == Some(g.result)
                && args.len() == g.params
                && args.iter().zip(&g.regs).all(|(&a, &t)| ty(a) == Some(t))
        }),
        Exchange(d, r) => ty(d).is_some() && r.is_none_or(|s| ty(s).is_some()),
        Yield(r) => r.is_none_or(|s| ty(s).is_some()),
        Return(s) => ty(s) == Some(f.result),
    }
}

#[derive(Clone, Copy, Default)]
struct Bits([u64; MAX_REGS / 64]);
impl Bits {
    fn insert(&mut self, r: Reg) {
        self.0[r / 64] |= 1 << (r % 64)
    }
    fn has(&self, r: Reg) -> bool {
        self.0[r / 64] & (1 << (r % 64)) != 0
    }
    fn intersect(&mut self, other: Self) -> bool {
        let old = self.0;
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a &= b
        }
        old != self.0
    }
}

// Each instruction is a one-instruction block. Once reached, its input
// can only shrink, so a missing read cannot be repaired by a later edge.
fn initialized(f: &Function, work: &mut usize) -> Result<(), VerifyError> {
    use Op::*;
    // Charge storage initialization before allocating the per-PC tables.
    let exhausted = || error("verification budget exceeded", f.code[0].span);
    let setup = f
        .code
        .len()
        .checked_mul(MAX_REGS / 64 + 2)
        .ok_or_else(exhausted)?;
    *work = work.checked_sub(setup).ok_or_else(exhausted)?;
    let mut inputs = vec![None; f.code.len()];
    let mut queued = vec![false; f.code.len()];
    let mut queue = VecDeque::with_capacity(f.code.len());
    let mut entry = Bits::default();
    for r in 0..f.params {
        entry.insert(r)
    }
    inputs[0] = Some(entry);
    queue.push_back(0);
    while let Some(pc) = queue.pop_front() {
        queued[pc] = false;
        let i = &f.code[pc];
        let cost = 2 * entry.0.len()
            + match &i.op {
                Select(cases, _) => cases.iter().map(|c| c.args.len() + 2 * entry.0.len()).sum(),
                Native(_, _, args)
                | Spawn(_, args)
                | Fork(_, _, args)
                | Call(_, _, args)
                | Pack(_, _, args) => args.len(),
                _ => 0,
            };
        *work = work
            .checked_sub(cost)
            .ok_or_else(|| error("verification budget exceeded", i.span))?;
        let mut out = inputs[pc].unwrap();
        let reads = match &i.op {
            Select(cases, _) => cases.iter().all(|c| c.args.iter().all(|&r| out.has(r))),
            Const(..) | Jump(_) | InvalidVariant | Yield(None) | Exchange(_, None) => true,
            Is(_, s, _)
            | Read(_, s, ..)
            | Move(_, s)
            | Convert(_, s)
            | Neg(_, s)
            | TypeOf(_, s)
            | Yield(Some(s))
            | Exchange(_, Some(s))
            | Return(s)
            | JumpIfFalse(s, _) => out.has(*s),
            SetField(a, _, b) | Binary(_, _, a, b) => out.has(*a) && out.has(*b),
            Native(_, _, args)
            | Spawn(_, args)
            | Fork(_, _, args)
            | Call(_, _, args)
            | Pack(_, _, args) => args.iter().all(|&r| out.has(r)),
        };
        if !reads {
            return Err(error("uninitialized register", i.span));
        }
        match i.op {
            Native(d, ..)
            | Pack(d, ..)
            | Read(d, ..)
            | Is(d, ..)
            | Const(d, _)
            | Move(d, _)
            | Convert(d, _)
            | Neg(d, _)
            | Binary(d, ..)
            | TypeOf(d, _)
            | Fork(d, ..)
            | Exchange(d, _)
            | Call(d, ..) => out.insert(d),
            Return(_) | InvalidVariant => continue,
            _ => {}
        }
        let mut edge = |next: usize, out: Bits| -> Result<(), VerifyError> {
            if next == 0 {
                return Ok(());
            }
            let state = inputs
                .get_mut(next)
                .ok_or_else(|| error("reachable fallthrough", i.span))?;
            let changed = match state {
                Some(old) => old.intersect(out),
                None => {
                    *state = Some(out);
                    true
                }
            };
            if changed && !queued[next] {
                queue.push_back(next);
                queued[next] = true
            }
            Ok(())
        };
        match i.op {
            Select(ref cases, fallback) => {
                for case in cases {
                    let mut selected = out;
                    selected.insert(case.dest);
                    edge(case.target, selected)?;
                }
                if let Some(p) = fallback {
                    edge(p, out)?;
                }
            }
            Jump(p) => edge(p, out)?,
            JumpIfFalse(_, p) => {
                edge(p, out)?;
                edge(pc + 1, out)?
            }
            _ => edge(pc + 1, out)?,
        }
    }
    Ok(())
}
