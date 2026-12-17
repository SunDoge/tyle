#![no_main]
use libfuzzer_sys::fuzz_target;
use tyle_vm::{Op::*, *};

// This is a mutation grammar for tests only. Keep a small register file and
// bias operands toward legal indices so mutations reach dataflow analysis.
fn index(byte: u8) -> usize {
    if byte == 255 {
        usize::MAX
    } else {
        usize::from(byte)
    }
}

fn instruction([tag, a, b, c]: [u8; 4]) -> Op {
    let dst = index(a);
    let left = index(b);
    let right = index(c);
    match tag % 20 {
        0 => Return(dst),
        1 => Const(dst, Value::I64(i16::from_le_bytes([b, c]).into())),
        2 => Jump(dst),
        3 => JumpIfFalse(dst, left),
        4 => Move(dst, left),
        5 => Neg(dst, left),
        6 => Call(dst, left, Box::new([right])),
        7 => Const(dst, Value::Bool(b & 1 == 1)),
        8 => TypeOf(dst, left),
        9 => Convert(dst, left),
        10 => Pack(dst, left, Box::new([right])),
        11 => Read(dst, left, right, 0),
        12 => Is(dst, left, right),
        n => Binary(
            dst,
            [
                Bin::Add,
                Bin::Sub,
                Bin::Mul,
                Bin::Div,
                Bin::Lt,
                Bin::Eq,
                Bin::Ne,
            ][usize::from(n - 13)],
            left,
            right,
        ),
    }
}

fuzz_target!(|bytes: &[u8]| {
    let code = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .take(128)
        .map(|&chunk| Instruction {
            op: instruction(chunk),
            span: Span::default(),
        })
        .collect();
    let f = Function {
        name: "f".into(),
        params: 1,
        result: Type::I64,
        regs: Box::new([Type::Bool, Type::I64, Type::I64, Type::Type, Type::F64]),
        code,
    };
    if let Ok(module) = verify(Box::new([f])) {
        let mut slots = [Slot::default(); 64];
        let mut frames = [Frame::default(); 8];
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        for flag in [false, true] {
            if let Ok(value) = vm.call("f", &[Value::Bool(flag)], 256) {
                assert_eq!(value.ty(), Type::I64);
            }
        }
    }
});
