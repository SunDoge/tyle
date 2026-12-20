use super::*;
use cranelift_codegen::{
    ir::{
        self, InstBuilder, MemFlagsData,
        condcodes::{FloatCC, IntCC},
        types::{F64, I64},
    },
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use tyle_ir::Bin;

fn fail_if(b: &mut FunctionBuilder, cond: ir::Value, status: ir::Value) {
    let bad = b.create_block();
    let ok = b.create_block();
    b.ins().brif(cond, bad, &[], ok, &[]);
    b.switch_to_block(bad);
    b.ins().return_(&[status]);
    b.switch_to_block(ok);
}

fn check(b: &mut FunctionBuilder, cond: ir::Value, pc: usize, trap: i64) {
    let status = b.ins().iconst(I64, pc as i64 * 4 + trap);
    fail_if(b, cond, status);
}

fn binary(b: &mut FunctionBuilder, op: Bin, x: ir::Value, y: ir::Value, pc: usize) -> ir::Value {
    use Bin::*;
    if b.func.dfg.value_type(x) == F64 {
        let n = match op {
            Add => b.ins().fadd(x, y),
            Sub => b.ins().fsub(x, y),
            Mul => b.ins().fmul(x, y),
            Div => b.ins().fdiv(x, y),
            Lt | Eq | Ne => {
                let cc = match op {
                    Lt => FloatCC::LessThan,
                    Eq => FloatCC::Equal,
                    _ => FloatCC::NotEqual,
                };
                let v = b.ins().fcmp(cc, x, y);
                return b.ins().uextend(I64, v);
            }
        };
        let nan = b.ins().fcmp(FloatCC::Unordered, n, n);
        let canonical = b.ins().f64const(f64::NAN);
        return b.ins().select(nan, canonical, n);
    }
    let (v, over) = match op {
        Add => b.ins().sadd_overflow(x, y),
        Sub => b.ins().ssub_overflow(x, y),
        Mul => b.ins().smul_overflow(x, y),
        Div => {
            let zero = b.ins().icmp_imm_s(IntCC::Equal, y, 0);
            check(b, zero, pc, ZERO);
            let min = b.ins().icmp_imm_s(IntCC::Equal, x, i64::MIN);
            let neg = b.ins().icmp_imm_s(IntCC::Equal, y, -1);
            let over = b.ins().band(min, neg);
            check(b, over, pc, OVERFLOW);
            return b.ins().sdiv(x, y);
        }
        Lt | Eq | Ne => {
            let cc = match op {
                Lt => IntCC::SignedLessThan,
                Eq => IntCC::Equal,
                _ => IntCC::NotEqual,
            };
            let v = b.ins().icmp(cc, x, y);
            return b.ins().uextend(I64, v);
        }
    };
    check(b, over, pc, OVERFLOW);
    v
}

// Split on incoming edges, control flow, and *after* potentially trapping
// operations. With insufficient fuel no earlier instruction in this range
// can trap or publish a side effect. The first unaffordable PC is start+fuel.
fn blocks(f: &Function) -> Vec<(usize, usize)> {
    use Op::*;
    let n = f.code.len();
    let mut seen = vec![false; n];
    let mut head = vec![false; n + 1];
    head[0] = true;
    head[n] = true;
    let mut todo = vec![0];
    while let Some(pc) = todo.pop() {
        if std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        let op = &f.code[pc].op;
        match *op {
            Jump(t) | JumpIfFalse(_, t) => {
                head[t] = true;
                head[pc + 1] = true;
            }
            Return(_) | Neg(..) | Binary(_, Bin::Add | Bin::Sub | Bin::Mul | Bin::Div, ..) => {
                head[pc + 1] = true
            }
            _ => {}
        }
        match *op {
            Return(_) => {}
            Jump(t) => todo.push(t),
            JumpIfFalse(_, t) => todo.extend([t, pc + 1]),
            _ => todo.push(pc + 1),
        }
    }
    let starts: Vec<_> = (0..=n).filter(|&i| head[i]).collect();
    starts
        .windows(2)
        .filter(|w| seen[w[0]])
        .map(|w| (w[0], w[1]))
        .collect()
}

pub(super) fn lower(f: &Function, func: &mut ir::Function, config: TargetFrontendConfig) {
    let mut context = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(func, &mut context);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let io = b.block_params(entry)[0];
    let fuel = b.declare_var(I64);
    b.def_var(fuel, b.block_params(entry)[1]);
    let ty = |r: usize| if f.regs[r] == Type::F64 { F64 } else { I64 };
    let vars: Vec<_> = (0..f.regs.len()).map(|r| b.declare_var(ty(r))).collect();
    for (i, &var) in vars.iter().take(f.params).enumerate() {
        let x = b.ins().load(ty(i), MemFlagsData::new(), io, (i * 8) as i32);
        b.def_var(var, x);
    }
    let ranges = blocks(f);
    let mut labels = vec![None; f.code.len()];
    for &(pc, _) in &ranges {
        labels[pc] = Some(b.create_block());
    }
    let label = |pc: usize| labels[pc].unwrap();
    b.ins().jump(label(0), &[]);
    for (start, end) in ranges {
        b.switch_to_block(label(start));
        let left = b.use_var(fuel);
        let cost = (end - start) as i64;
        let exhausted = b.ins().icmp_imm_s(IntCC::UnsignedLessThan, left, cost);
        let used = b.ins().ishl_imm_s(left, 2);
        let status = b.ins().iadd_imm_s(used, start as i64 * 4 + FUEL);
        fail_if(&mut b, exhausted, status);
        let remaining = b.ins().iadd_imm_s(left, -cost);
        b.def_var(fuel, remaining);
        for pc in start..end {
            use Op::*;
            let (dst, value) = match f.code[pc].op {
                Const(d, val) => (
                    d,
                    match val {
                        Value::I64(n) => b.ins().iconst(I64, n),
                        Value::Bool(v) => b.ins().iconst(I64, i64::from(v)),
                        Value::F64(n) => b.ins().f64const(n),
                        _ => unreachable!(),
                    },
                ),
                Move(d, s) => (d, b.use_var(vars[s])),
                Neg(d, s) => {
                    let x = b.use_var(vars[s]);
                    (
                        d,
                        if ty(s) == F64 {
                            b.ins().fneg(x)
                        } else {
                            let zero = b.ins().iconst(I64, 0);
                            binary(&mut b, Bin::Sub, zero, x, pc)
                        },
                    )
                }
                Binary(d, op, l, r) => {
                    let x = b.use_var(vars[l]);
                    let y = b.use_var(vars[r]);
                    (d, binary(&mut b, op, x, y, pc))
                }
                Native(d, tyle_ir::Native::Library(op), ref args) => {
                    use tyle_ir::Library;
                    let x = b.use_var(vars[args[0]]);
                    let value = if matches!(op, Library::BitNot) {
                        b.ins().bnot(x)
                    } else {
                        let y = b.use_var(vars[args[1]]);
                        match op {
                            Library::BitAnd => b.ins().band(x, y),
                            Library::BitOr => b.ins().bor(x, y),
                            Library::BitXor => b.ins().bxor(x, y),
                            _ => unreachable!(),
                        }
                    };
                    (d, value)
                }
                Jump(t) => {
                    b.ins().jump(label(t), &[]);
                    continue;
                }
                JumpIfFalse(c, t) => {
                    let x = b.use_var(vars[c]);
                    b.ins().brif(x, label(pc + 1), &[], label(t), &[]);
                    continue;
                }
                Return(r) => {
                    let x = b.use_var(vars[r]);
                    b.ins().store(MemFlagsData::new(), x, io, 0);
                    let ok = b.ins().iconst(I64, 0);
                    b.ins().return_(&[ok]);
                    continue;
                }
                _ => unreachable!(),
            };
            b.def_var(vars[dst], value);
            if pc + 1 == end {
                b.ins().jump(label(end), &[]);
            }
        }
    }
    b.seal_all_blocks();
    b.finalize(config);
}
