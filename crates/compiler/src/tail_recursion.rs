//! Turn direct self calls into back edges after effects and cleanup lowering.
use super::*;

pub(super) fn optimize(module: VerifiedModule) -> VerifiedModule {
    let void = module.registry().lookup("void");
    let patches = module
        .functions()
        .iter()
        .enumerate()
        .map(|(id, f)| rewrite(id, f, Some(f.result) == void))
        .collect();
    apply_patches(module, patches)
}

// A pending defer or cancellation inserts instructions before Return, so
// those calls cannot match. Void statements synthesize a fresh unit value.
fn tail_args(code: &[Instruction], id: usize, void: bool) -> Option<&[Reg]> {
    let Op::Call(dst, target, args) = &code.first()?.op else {
        return None;
    };
    if *target != id {
        return None;
    }
    match &code.get(1)?.op {
        Op::Return(r) if r == dst => Some(args),
        Op::Pack(d, 0, fields)
            if void && fields.is_empty() && matches!(code.get(2)?.op, Op::Return(r) if r == *d) =>
        {
            Some(args)
        }
        _ => None,
    }
}

fn rewrite(id: usize, f: &Function, void: bool) -> Option<Function> {
    let args_at = |pc: usize| tail_args(&f.code[pc..], id, void);
    (0..f.code.len()).find(|&pc| args_at(pc).is_some())?;
    let mut regs = f.regs.to_vec();
    let mut scratch = vec![None; f.params];
    let mut save = vec![false; f.params];
    let mut code = Vec::with_capacity(f.code.len());
    let mut offsets = Vec::with_capacity(f.code.len());
    for (pc, inst) in f.code.iter().enumerate() {
        offsets.push(code.len());
        let Some(args) = args_at(pc) else {
            // Keep the original return available for other incoming edges.
            code.push(inst.clone());
            continue;
        };
        let span = inst.span;
        let mut emit = |op| code.push(Instruction { op, span });
        // Arguments are already evaluated. Write in parameter order, saving
        // only parameters that will be overwritten before their last read.
        for (dst, &src) in args.iter().enumerate() {
            if src < dst && args[src] != src {
                save[src] = true;
            }
        }
        for (dst, &src) in args.iter().enumerate() {
            if save[dst] {
                let tmp = *scratch[dst].get_or_insert_with(|| {
                    regs.push(f.regs[dst]);
                    regs.len() - 1
                });
                emit(Op::Move(tmp, dst));
            }
            if dst != src {
                let input = if src < dst && save[src] {
                    scratch[src]?
                } else {
                    src
                };
                emit(Op::Move(dst, input));
            }
        }
        save.fill(false);
        emit(Op::Jump(0));
    }
    if regs.len() > MAX_REGS || code.len() > MAX_CODE {
        return None;
    }
    for inst in &mut code {
        match &mut inst.op {
            Op::Jump(t) | Op::JumpIfFalse(_, t) => *t = offsets[*t],
            Op::Select(cases, fallback) => {
                for case in cases {
                    case.target = offsets[case.target];
                }
                if let Some(t) = fallback {
                    *t = offsets[*t];
                }
            }
            _ => {}
        }
    }
    Some(Function {
        name: f.name.clone(),
        params: f.params,
        result: f.result,
        regs: regs.into(),
        code: code.into(),
    })
}
