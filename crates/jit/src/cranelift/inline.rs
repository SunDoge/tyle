//! Expand direct calls to bounded, straight-line leaves. Each synthetic PC
//! costs one fuel. Preserve the call's PC and each callee instruction's span.
use super::*;
use tyle_ir::{Instruction, Library, Native};

fn scalar(f: &Function) -> bool {
    f.params <= MAX_ARGS
        && f.regs.len() <= 128
        && f.code.len() <= 1024
        && f.regs
            .iter()
            .chain([&f.result])
            .all(|t| matches!(t, Type::I64 | Type::Bool | Type::F64))
}

fn bitwise(op: &Op) -> bool {
    matches!(
        op,
        Op::Native(
            _,
            Native::Library(Library::BitAnd | Library::BitOr | Library::BitXor | Library::BitNot),
            _
        )
    )
}

fn inst(code: &mut Vec<Instruction>, op: Op, span: tyle_ir::Span) -> Option<()> {
    if code.len() >= 1024 {
        return None;
    }
    if bitwise(&op) {
        // One unit for dispatch and one for the library operation.
        code.push(Instruction {
            op: Op::Jump(code.len() + 1),
            span,
        });
        if code.len() >= 1024 {
            return None;
        }
    }
    code.push(Instruction { op, span });
    Some(())
}

pub(super) fn expand(f: &Function, functions: &[Function]) -> Option<Function> {
    use Op::*;
    if !scalar(f) {
        return None;
    }
    let mut regs = f.regs.to_vec();
    let mut code = vec![];
    let mut starts = vec![];
    let mut jumps = vec![];
    for ins in &f.code {
        starts.push(code.len());
        match &ins.op {
            Call(dst, id, args) => {
                let leaf = &functions[*id];
                if !scalar(leaf)
                    || leaf.code.len() > 32
                    || regs.len() + leaf.regs.len() - leaf.params > 128
                {
                    return None;
                }
                let base = regs.len();
                regs.extend_from_slice(&leaf.regs[leaf.params..]);
                // Parameters alias the caller's values. Reject bodies that
                // overwrite them. Other locals are private to this call site.
                let read = |r: usize| {
                    if r < leaf.params {
                        args[r]
                    } else {
                        base + (r - leaf.params)
                    }
                };
                let write = |r: usize| (r >= leaf.params).then(|| read(r));
                let next = code.len() + 1;
                inst(&mut code, Jump(next), ins.span)?;
                for (pc, i) in leaf.code.iter().enumerate() {
                    let op = match i.op {
                        Const(d, v) => Const(write(d)?, v),
                        Move(d, r) => Move(write(d)?, read(r)),
                        Neg(d, r) => Neg(write(d)?, read(r)),
                        Binary(d, b, x, y) => Binary(write(d)?, b, read(x), read(y)),
                        Native(d, ref n, ref a) if bitwise(&i.op) => {
                            Native(write(d)?, n.clone(), a.iter().copied().map(read).collect())
                        }
                        Return(r) if pc + 1 == leaf.code.len() => Move(*dst, read(r)),
                        _ => return None,
                    };
                    inst(&mut code, op, i.span)?;
                }
            }
            Jump(_) | JumpIfFalse(..) => {
                jumps.push(code.len());
                inst(&mut code, ins.op.clone(), ins.span)?;
            }
            Const(..) | Move(..) | Binary(..) | Neg(..) | Return(_) => {
                inst(&mut code, ins.op.clone(), ins.span)?
            }
            op if bitwise(op) => inst(&mut code, op.clone(), ins.span)?,
            _ => return None,
        }
    }
    for pc in jumps {
        match &mut code[pc].op {
            Jump(t) | JumpIfFalse(_, t) => *t = starts[*t],
            _ => unreachable!(),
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
