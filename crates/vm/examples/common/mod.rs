use tyle_vm::{
    Op::*,
    Type::{Bool, I64},
    *,
};

// Same register order and control flow as examples/sum.tyl.
pub fn sum() -> VerifiedModule {
    let code = [
        Const(0, Value::I64(0)),
        Move(1, 0),
        Const(2, Value::I64(0)),
        Move(3, 2),
        Const(4, Value::I64(10)),
        Binary(5, Bin::Lt, 1, 4),
        JumpIfFalse(5, 13),
        Binary(6, Bin::Add, 3, 1),
        Move(3, 6),
        Const(7, Value::I64(1)),
        Binary(8, Bin::Add, 1, 7),
        Move(1, 8),
        Jump(4),
        Return(3),
    ]
    .into_iter()
    .map(|op| Instruction {
        op,
        span: Span::default(),
    })
    .collect();
    verify(Box::new([Function {
        name: "main".into(),
        params: 0,
        result: I64,
        regs: Box::new([I64, I64, I64, I64, I64, Bool, I64, I64, I64]),
        code,
    }]))
    .unwrap()
}
