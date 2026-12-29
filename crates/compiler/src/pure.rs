//! Purity is a property of the typed call graph, including dead instructions.
use super::*;

pub(super) fn violation(span: Span) -> Diagnostic {
    diag(
        "E225",
        "pure function cannot use effects or call an unmarked function",
        span,
    )
}

// Constant facts never cross a branch target. A trap or an exhausted staging
// budget leaves the original call intact, including its runtime failure span.
pub(super) fn fold(decls: &[parse::Decl], m: VerifiedIr) -> Result<VerifiedIr> {
    if !decls.iter().any(|d| d.pure) {
        return Ok(m);
    }
    let m = VerifiedModule::from_ir(m);
    let mut patches = vec![];
    let mut attempts = 32;
    'functions: for (id, f) in m.functions().iter().enumerate() {
        if f.code.iter().any(|i| matches!(i.op, Op::Select(..))) {
            continue;
        }
        let mut starts = vec![false; f.code.len()];
        for i in &f.code {
            if let Op::Jump(p) | Op::JumpIfFalse(_, p) = i.op {
                starts[p] = true;
            }
        }
        let mut known = vec![None; f.regs.len()];
        for (pc, i) in f.code.iter().enumerate() {
            if starts[pc] {
                known.fill(None);
            }
            use Op::*;
            let (d, value) = match &i.op {
                Const(d, v) => (*d, Some(*v)),
                Move(d, r) => (*d, known[*r]),
                TypeOf(d, r) => (*d, Some(Value::Type(f.regs[*r]))),
                Call(d, target, args)
                    if decls
                        .get(*target)
                        .is_some_and(|f| f.callback.is_none() && f.pure) =>
                {
                    let mut result = None;
                    if let Some(values) = args.iter().map(|&r| known[r]).collect::<Option<Vec<_>>>()
                    {
                        if attempts == 0 {
                            break 'functions;
                        }
                        attempts -= 1;
                        if let Ok(v) =
                            evaluate_closed(&m, &m.functions()[*target].name, &values, 4096)
                            && !matches!(v, Value::Ref(_))
                        {
                            patches.push((id, pc, *d, v));
                            result = Some(v);
                        }
                    }
                    (*d, result)
                }
                Native(d, ..)
                | Call(d, ..)
                | Neg(d, _)
                | Binary(d, ..)
                | Convert(d, _)
                | SetField(d, ..)
                | Pack(d, ..)
                | Read(d, ..)
                | Is(d, ..) => (*d, None),
                Select(..) | Spawn(..) | Fork(..) | Yield(_) | Exchange(..) | Jump(_)
                | Return(_) | InvalidVariant | JumpIfFalse(..) => {
                    known.fill(None);
                    continue;
                }
            };
            known[d] = value;
        }
    }
    if patches.is_empty() {
        return Ok(m.into_verified_ir());
    }
    let (types, mut ir) = m.into_ir();
    for (id, pc, d, v) in patches {
        ir[id].code[pc].op = Op::Const(d, v);
    }
    verify_with(types, ir).map_err(Into::into)
}
