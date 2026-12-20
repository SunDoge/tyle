use tyle_ir::{Function, HandleOwner, Instruction, Op, Span, Type, Value, verify};

fn program(ops: impl IntoIterator<Item = Op>) -> Box<[Function]> {
    Box::new([Function {
        name: "choose".into(),
        params: 1,
        regs: Box::new([Type::Bool, Type::I64]),
        result: Type::I64,
        code: ops
            .into_iter()
            .enumerate()
            .map(|(start, op)| Instruction {
                op,
                span: Span {
                    start,
                    end: start + 1,
                },
            })
            .collect(),
    }])
}

#[test]
fn check_all_targets_and_only_definitely_initialized_reads() {
    use Op::*;
    let set = || Const(1, Value::I64(42));
    assert!(verify(program([set(), Return(1), Jump(3)])).is_err());
    assert!(verify(program([JumpIfFalse(0, 2), set(), Return(1)])).is_err());
    assert!(verify(program([Move(1, 1), set(), Jump(0)])).is_err());
    let ir = verify(program([
        JumpIfFalse(0, 3),
        set(),
        Jump(4),
        set(),
        Return(1),
    ]))
    .unwrap();
    let original = ir.try_rewrite(program([Return(1)]));
    assert_eq!(original.functions()[0].code.len(), 5);
    let (types, mut fs) = original.into_ir();
    fs[0].code[0].op = Jump(usize::MAX);
    assert!(tyle_ir::verify_with(types, fs).is_err());
}

#[test]
fn handle_capability_cannot_mint_scalars_or_cross_heaps() {
    let owner = HandleOwner::fresh();
    assert!(owner.handle(0, 1, Type::I64).is_none());
    let h = owner.handle(0, 1, Type::Str).unwrap();
    let other = tyle_ir::Handle::from_bits(h.bits(), HandleOwner::fresh(), Type::Str).unwrap();
    assert_ne!(h, other);
}
