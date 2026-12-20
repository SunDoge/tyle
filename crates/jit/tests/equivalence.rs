#![cfg(feature = "cranelift")]
use Value::{Bool as B, F64 as F, I64 as I};
use tyle_jit::{Executable, cranelift::Program};
use tyle_vm::{Frame, Slot, Trap, Value, Vm};
fn compare(src: &str, cases: &[&[Value]]) {
    let ir = tyle_compiler::compile_ir(src.as_bytes())
        .unwrap()
        .compact_ir();
    let native = Program::compile(&ir, "run").unwrap().unwrap();
    let module = tyle_vm::VerifiedModule::from_ir(ir);
    let mut slots = vec![Slot::default(); module.slots_for_depth(2).unwrap()];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    for &args in cases {
        for fuel in (0..160).chain([u64::MAX]) {
            let expected = vm.call("run", args, fuel);
            let actual = native.call(args, fuel);
            if let (Ok(F(x)), Ok(F(y))) = (&expected, &actual) {
                assert_eq!(x.to_bits(), y.to_bits(), "{src} {args:?} {fuel}");
            } else {
                assert_eq!(expected, actual, "{src} {args:?} {fuel}");
            }
        }
    }
}
#[test]
fn branches_loops_and_tco() {
    compare(
        include_str!("../../../experiments/jit/workloads/sum.tyl"),
        &[&[I(14), I(13), I(1)], &[I(10), I(i64::MAX), I(2)]],
    );
    compare(
        include_str!("../../../experiments/jit/workloads/branch.tyl"),
        &[&[I(10), I(2), I(100)], &[I(0), I(i64::MAX), I(0)]],
    );
    compare(
        include_str!("../../../experiments/jit/workloads/affine.tyl"),
        &[&[I(8), F(0.5), F(0.9999)]],
    );
    compare(
        "fn run(n:i64,x:i64,y:i64)->i64{if n<1{return x;} run(n-1,y,x)}",
        &[&[I(7), I(42), I(1)]],
    );
    compare(
        "fn run(a:bool,b:bool)->bool{if a==b{return false;} true}",
        &[
            &[B(false), B(true)],
            &[B(true), B(true)],
            &[],
            &[I(1), B(true)],
        ],
    );
}
#[test]
fn arithmetic_and_span() {
    for expr in ["x+y", "x-y", "x*y", "x/y", "-x", "x<y", "x!=y", "x==y"] {
        for ty in ["i64", "f64"] {
            let ret = if expr.contains(['<', '=']) {
                "bool"
            } else {
                ty
            };
            let src = format!("fn run(x:{ty},y:{ty})->{ret}{{{expr}}}");
            if ty == "i64" {
                compare(
                    &src,
                    &[
                        &[I(i64::MIN), I(-1)],
                        &[I(i64::MAX), I(2)],
                        &[I(-7), I(3)],
                        &[I(1), I(0)],
                        &[I(9007199254740993), I(1)],
                    ],
                );
            } else {
                compare(
                    &src,
                    &[
                        &[F(-0.), F(0.)],
                        &[F(1.), F(-0.)],
                        &[F(f64::NAN), F(2.)],
                        &[F(0.25), F(-42.)],
                    ],
                );
            }
        }
    }
    compare(
        "fn run(x:i64,y:i64)->i64{(x+1)/(y-1)}",
        &[&[I(i64::MAX), I(1)], &[I(4), I(1)]],
    );
}
#[test]
fn fuel_bounds_infinite_loop_and_unsupported_calls_fall_back() {
    let m =
        tyle_compiler::compile(b"fn run()->i64{loop{}} fn call()->i64{run()} fn s()->str{\"abc\"}")
            .unwrap();
    let native = Program::compile(&m, "run").unwrap().unwrap();
    assert_eq!(native.call(&[], 1000).unwrap_err().trap, Trap::OutOfFuel);
    for name in ["call", "s"] {
        assert!(Program::compile(&m, name).unwrap().is_none());
    }
}

#[test]
fn limit_checks_and_dispatch_for_mixed_modules() {
    let m = tyle_compiler::compile(b"fn pass(x:i64)->i64{x} fn via(x:i64)->i64{pass(x)}").unwrap();
    assert!(Program::compile(&m, "missing").is_err());
    let mut slots = vec![Slot::default(); m.slots_for_depth(2).unwrap()];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for name in ["pass", "via"] {
        let args = [I(9_007_199_254_740_993)];
        let native = Program::compile(&m, name).unwrap();
        assert!(native.is_some());
        let answer = match native {
            Some(code) => code.call(&args, 100),
            None => vm.call(name, &args, 100),
        };
        assert_eq!(answer, Ok(args[0]));
    }
    let params = (0..17)
        .map(|i| format!("x{i}:i64"))
        .collect::<Vec<_>>()
        .join(",");
    let m = tyle_compiler::compile(format!("fn big({params})->i64{{x16}}").as_bytes()).unwrap();
    assert!(Program::compile(&m, "big").unwrap().is_none());
}

#[test]
fn one_register_program_drives_both_backends_without_frontend() {
    use tyle_ir::{Bin, Function, Instruction, Op, Span, Type};
    let code = [
        Op::Const(1, I(3)),
        Op::Binary(0, Bin::Mul, 0, 1),
        Op::Binary(0, Bin::Add, 0, 1),
        Op::Return(0),
    ]
    .into_iter()
    .enumerate()
    .map(|(start, op)| Instruction {
        op,
        span: Span {
            start,
            end: start + 1,
        },
    })
    .collect();
    let ir = tyle_ir::verify(Box::new([Function {
        name: "run".into(),
        params: 1,
        result: Type::I64,
        regs: Box::new([Type::I64; 2]),
        code,
    }]))
    .unwrap();
    let jit = Program::compile(&ir, "run").unwrap().unwrap();
    let module = tyle_vm::VerifiedModule::from_ir(ir).compact_ir();
    let mut slots = vec![Slot::default(); module.frame_size(0).unwrap()];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    for arg in [0, 42, i64::MAX, i64::MAX / 3] {
        for fuel in 0..=4 {
            assert_eq!(vm.call("run", &[I(arg)], fuel), jit.call(&[I(arg)], fuel));
        }
    }
    assert_eq!(jit.call(&[I(42)], 4), Ok(I(129)));
    let restored = module.into_verified_ir();
    assert_eq!(restored.function("run").unwrap().code.len(), 4);
}

#[test]
fn scalar_calls_keep_branches_and_precise_fuel_spans() {
    compare(
        include_str!("../../../experiments/jit/workloads/calls.tyl"),
        &[&[I(11), I(21), I(3)], &[I(12), I(i64::MAX - 5), I(1)]],
    );
    compare(
        "fn div(a:i64,b:i64)->i64{a/b}fn run(x:i64,y:i64)->i64{if x<y{return div(y,x);}div(x,y)}",
        &[&[I(0), I(9)], &[I(10), I(0)], &[I(6), I(2)], &[I(4), I(8)]],
    );
    compare(
        "fn mix(x:i64,y:i64)->i64{(x&y) | (~x ^ y)}fn run(a:i64,b:i64)->i64{mix(b,a)&mix(a,a)}",
        &[&[I(-7), I(23)]],
    );
    compare(
        "fn scale(x:f64,s:f64)->f64{x*s+1.0}fn run(a:f64,b:f64)->f64{scale(b,a)}",
        &[&[F(-1.0), F(0.25)]],
    );
}
