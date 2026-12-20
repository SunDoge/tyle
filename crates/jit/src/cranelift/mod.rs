//! Opt-in numeric leaf compiler for trusted hosts. The VM remains independent.
mod emit;
#[allow(unsafe_code)]
mod native;

use tyle_ir::{Failure, Function, Op, Trap, Type, Value, VerifiedModule};
const MAX_ARGS: usize = 16;
const FUEL: i64 = 1;
const OVERFLOW: i64 = 2;
const ZERO: i64 = 3;

/// Compile selected scalar leaves with Cranelift.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cranelift;

impl super::Engine for Cranelift {
    fn compile(
        &self,
        module: &VerifiedModule,
        name: &str,
    ) -> Result<Option<Box<dyn super::Executable>>, String> {
        Ok(Program::compile(module, name)?.map(|p| Box::new(p) as Box<dyn super::Executable>))
    }
}

/// One finalized function, independent of the source module's lifetime.
pub struct Program {
    params: Box<[Type]>,
    result: Type,
    spans: Box<[tyle_ir::Span]>,
    code: native::Code,
}

impl Program {
    /// None means use the interpreter. Unsupported instructions, including
    /// unreachable ones, are rejected before allocating executable memory.
    pub fn compile(module: &VerifiedModule, name: &str) -> Result<Option<Self>, String> {
        let f = module
            .functions()
            .iter()
            .find(|f| &*f.name == name)
            .ok_or("unknown function")?;
        if f.params > MAX_ARGS
            || f.regs.len() > 128
            || f.code.len() > 1024
            || !f
                .regs
                .iter()
                .chain([&f.result])
                .all(|t| matches!(t, Type::I64 | Type::Bool | Type::F64))
            || !f.code.iter().all(|i| {
                matches!(
                    i.op,
                    Op::Const(..)
                        | Op::Move(..)
                        | Op::Binary(..)
                        | Op::Neg(..)
                        | Op::Jump(..)
                        | Op::JumpIfFalse(..)
                        | Op::Return(..)
                )
            })
        {
            return Ok(None);
        }
        Ok(Some(Self {
            params: f.regs[..f.params].into(),
            result: f.result,
            spans: f.code.iter().map(|i| i.span).collect(),
            code: native::Code::compile(f)?,
        }))
    }
}
impl super::Executable for Program {
    fn code_bytes(&self) -> usize {
        self.code.bytes
    }
    fn call(&self, args: &[Value], fuel: u64) -> Result<Value, Failure> {
        if args.len() != self.params.len()
            || args.iter().zip(&self.params).any(|(a, &t)| a.ty() != t)
        {
            return Err(Failure {
                trap: Trap::SignatureMismatch,
                span: Default::default(),
            });
        }
        let mut io = [0u64; MAX_ARGS];
        for (dst, &arg) in io.iter_mut().zip(args) {
            *dst = match arg {
                Value::I64(n) => n as u64,
                Value::Bool(b) => b.into(),
                Value::F64(x) => x.to_bits(),
                _ => unreachable!(),
            };
        }
        let status = self.code.run(&mut io, fuel);
        if status != 0 {
            let trap = match status % 4 {
                FUEL => Trap::OutOfFuel,
                OVERFLOW => Trap::Overflow,
                ZERO => Trap::DivisionByZero,
                _ => unreachable!(),
            };
            return Err(Failure {
                trap,
                span: self.spans[status as usize / 4],
            });
        }
        Ok(match self.result {
            Type::I64 => Value::I64(io[0] as i64),
            Type::Bool => Value::Bool(io[0] != 0),
            Type::F64 => Value::F64(f64::from_bits(io[0])),
            _ => unreachable!(),
        })
    }
}
