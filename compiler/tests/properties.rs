use proptest::prelude::*;
use std::fmt::Write;
use tyle_compiler::compile;
use tyle_vm::{Op::*, *};

fn integer() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => -16i64..=16,
        2 => prop::sample::select(vec![i64::MIN, i64::MAX, -1, 0, 1, (1 << 53) + 1]),
        3 => any::<i64>(),
    ]
}

fn checked(x: i64, op: char, y: i64) -> Result<i64, Trap> {
    match op {
        '+' => x.checked_add(y),
        '-' => x.checked_sub(y),
        '*' => x.checked_mul(y),
        '/' if y == 0 => return Err(Trap::DivisionByZero),
        '/' => x.checked_div(y),
        _ => unreachable!(),
    }
    .ok_or(Trap::Overflow)
}

proptest! {
    // The initial value comes from the host, so compile-time evaluation
    // cannot replace the arithmetic chain. Compare the first trap as well.
    #[test]
    fn checked_i64_matches_rust(
        initial in integer(),
        steps in prop::collection::vec((prop::sample::select(vec!['+', '-', '*', '/']), integer()), 1..12),
    ) {
        // Parenthesize each prefix to preserve the reference fold order.
        let mut source = format!("fn calc(x:i64)->i64{{return {}x", "(".repeat(steps.len()));
        let mut expected = Ok(initial);
        for (op, y) in steps {
            write!(source, " {op} ({y}))").unwrap();
            expected = expected.and_then(|x| checked(x, op, y));
        }
        source.push_str(";}");
        let module = compile(source.as_bytes()).unwrap();
        let mut slots = vec![Slot::default(); module.slots_for_depth(1).unwrap()];
        let mut frames = [Frame::default()];
        let actual = Vm::new(&module, &mut slots, &mut frames)
            .call("calc", &[Value::I64(initial)], 128).map_err(|e|e.trap);
        prop_assert_eq!(actual, expected.map(Value::I64), "{}", source);
    }

    #[test]
    fn branch_join_requires_both_writes(
        then_writes in any::<u8>(), else_writes in any::<u8>(), read in 0..8usize
    ) {
        // Each bit indicates an initialized register on one path. Duplicate
        // paths and empty blocks are legal, even when they share a target.
        let writes = |mask:u8| (0..8).filter(move |i| mask & (1<<i) != 0)
            .map(move |i| Const(i+1, Value::I64(mask.into())));
        let after_then = 2 + then_writes.count_ones() as usize;
        let join = after_then + else_writes.count_ones() as usize;
        let mut ops = vec![JumpIfFalse(0, after_then)];
        ops.extend(writes(then_writes));
        ops.push(Jump(join));
        ops.extend(writes(else_writes));
        ops.push(Return(1+read));
        let mut regs = [Type::I64;9];
        regs[0] = Type::Bool;
        let result = verify(Box::new([Function {
            name:"pick".into(),params:1,result:Type::I64,regs:Box::new(regs),
            code:ops.into_iter().map(|op| Instruction {op,span:Span::default()}).collect(),
        }]));
        prop_assert_eq!(result.is_ok(), then_writes & else_writes & (1<<read) != 0);
        if let Ok(module)=result {
            let mut slots = [Slot::default();9];
            let mut frames = [Frame::default()];
            let mut vm=Vm::new(&module,&mut slots,&mut frames);
            for (flag, value) in [(true,then_writes),(false,else_writes)] {
                let actual=vm.call("pick",&[Value::Bool(flag)],32);
                prop_assert_eq!(actual,Ok(Value::I64(value.into())));
            }
        }
    }
}
