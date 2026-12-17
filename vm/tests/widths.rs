use tyle_vm::{Op::*, *};

#[test]
fn verifier_rejects_forged_numeric_ops() {
    use Type::{Bool, F32, I32, U8, U32};
    for (out, op) in [
        (U8, Neg(3, 0)),
        (I32, Binary(3, Bin::Add, 1, 2)),
        (Bool, Binary(3, Bin::Eq, 1, 2)),
        (F32, Binary(3, Bin::Div, 1, 1)),
        (U32, Const(3, Value::I32(1))),
        (Bool, Convert(3, 0)),
        (I32, Convert(3, 1)),
    ] {
        let f = Function {
            name: "forged".into(),
            params: 3,
            result: out,
            regs: Box::new([U8, I32, U32, out]),
            code: [op, Return(3)]
                .into_iter()
                .map(|op| Instruction {
                    op,
                    span: Span::default(),
                })
                .collect(),
        };
        assert!(verify(Box::new([f])).is_err());
    }
}

#[test]
fn byte_read_requires_i64_index_and_u8_destination() {
    use Type::{Bytes, I64, U8};
    for (index, result) in [(I64, U8), (U8, U8), (I64, I64)] {
        let f = Function {
            name: "read".into(),
            params: 2,
            result,
            regs: Box::new([Bytes, index, result]),
            code: [
                Op::Native(2, tyle_vm::Native::Get, Box::new([0, 1])),
                Return(2),
            ]
            .into_iter()
            .map(|op| Instruction {
                op,
                span: Span::default(),
            })
            .collect(),
        };
        assert_eq!(verify(Box::new([f])).is_ok(), index == I64 && result == U8);
    }
}
