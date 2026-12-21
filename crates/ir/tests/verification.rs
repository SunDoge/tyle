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

#[test]
fn forged_container_equality_is_rejected_even_in_dead_code() {
    use tyle_ir::{Bin, Kind, Registry};
    let mut types = Registry::default();
    let vector = types.declare("Vec<i64>").unwrap();
    types.define(vector, Kind::Array(Type::I64)).unwrap();
    let mut fs = program([Op::Return(0), Op::Binary(0, Bin::Eq, 1, 1)]);
    fs[0].regs = Box::new([Type::Bool, vector]);
    fs[0].params = 2;
    fs[0].result = Type::Bool;
    assert!(tyle_ir::verify_with(types, fs).is_err());
}

#[test]
fn result_recognition_checks_descriptors_before_extracting_payloads() {
    use tyle_ir::{Kind, Registry, Shape, Variant};
    let variant = |name: &str, t| Variant {
        name: name.into(),
        shape: Shape::Tuple,
        fields: vec![(String::new(), t)],
    };
    let ok = variant("Ok", Type::I64);
    let err = variant("Err", Type::I32);
    let parts = |cases| {
        let mut types = Registry::default();
        let ty = types.declare("Result<i64,i32>").unwrap();
        types.define(ty, Kind::Enum(cases)).unwrap();
        types.result_parts(ty)
    };
    assert_eq!(
        parts(vec![ok.clone(), err.clone()]),
        Some((Type::I64, Type::I32))
    );
    assert_eq!(parts(vec![err.clone(), ok.clone()]), None);
    assert_eq!(
        parts(vec![
            ok.clone(),
            Variant {
                fields: vec![],
                ..err.clone()
            }
        ]),
        None
    );
    assert_eq!(
        parts(vec![
            ok,
            Variant {
                shape: Shape::Named,
                ..err
            }
        ]),
        None
    );
}
