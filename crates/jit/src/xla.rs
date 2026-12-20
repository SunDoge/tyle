//! Explicit batched graph execution, separate from scalar VM dispatch.
//! Only the host can register #[elementwise] and submit a kernel to PJRT.
use std::fmt::Write;
use tyle_compiler::{
    Diagnostic,
    extension::{Extension, FunctionView},
};
use tyle_ir::{Bin, Op, Span, Type, Value};

/// Register with a Tyle compiler to specialize marked functions for one batch size.
pub struct Xla {
    pub lanes: usize,
}

/// One static elementwise graph. Ordinary Tyle calls retain scalar VM semantics.
#[derive(Debug)]
pub struct Kernel {
    mlir: String,
    lanes: usize,
    params: usize,
    cost: u64,
}

impl Kernel {
    /// Validate every host input and precharge scalar-equivalent work before PJRT.
    pub fn check(&self, inputs: &[&[f32]], fuel: u64) -> Result<(), tyle_ir::Trap> {
        if inputs.len() != self.params || inputs.iter().any(|v| v.len() != self.lanes) {
            return Err(tyle_ir::Trap::SignatureMismatch);
        }
        if fuel < self.cost {
            return Err(tyle_ir::Trap::OutOfFuel);
        }
        Ok(())
    }
    pub fn stablehlo(&self) -> &str {
        &self.mlir
    }
    /// Equivalent number of scalar IR instructions across all lanes.
    pub fn fuel(&self) -> u64 {
        self.cost
    }
}

fn error(span: Span, message: &'static str) -> Diagnostic {
    Diagnostic {
        code: "XLA01",
        message: message.into(),
        span,
    }
}

impl Extension for Xla {
    const ATTRIBUTE: &'static str = "elementwise";
    type Artifact = Kernel;

    fn extract(&self, view: FunctionView<'_>) -> Result<Kernel, Diagnostic> {
        let f = view
            .module
            .function(view.name)
            .ok_or_else(|| error(view.span, "missing JIT function"))?;
        if !view.module.registry().is_public(view.name) {
            return Err(error(view.span, "#[elementwise] requires a public entry"));
        }
        if !(1..=1_048_576).contains(&self.lanes)
            || !(1..=16).contains(&f.params)
            || f.regs.len() > 128
            || f.code.len() > 1024
        {
            return Err(error(
                view.span,
                "XLA batch or function exceeds supported limits",
            ));
        }
        if f.result != Type::F32 || f.regs.iter().any(|t| *t != Type::F32) {
            return Err(error(
                view.span,
                "#[elementwise] requires f32 inputs, temporaries and result",
            ));
        }
        let ty = format!("tensor<{}xf32>", self.lanes);
        let args = (0..f.params)
            .map(|i| format!("%v{i}: {ty}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut mlir = format!("module {{\n  func.func public @main({args}) -> {ty} {{\n");
        // Tyle reuses register indices. Keep the latest SSA value for each one.
        let mut regs: Vec<_> = (0..f.regs.len()).collect();
        for (pc, ins) in f.code.iter().enumerate() {
            let id = pc + f.params;
            let (dst, rhs) = match ins.op {
                Op::Move(d, a) => {
                    regs[d] = regs[a];
                    continue;
                }
                Op::Const(d, Value::F32(v)) => {
                    (d, format!("constant dense<0x{:08X}>", v.to_bits()))
                }
                Op::Neg(d, a) => (d, format!("negate %v{}", regs[a])),
                Op::Binary(d, op, a, b) => {
                    let op = match op {
                        Bin::Add => "add",
                        Bin::Sub => "subtract",
                        Bin::Mul => "multiply",
                        Bin::Div => "divide",
                        _ => return Err(error(ins.span, "unsupported XLA comparison")),
                    };
                    (d, format!("{op} %v{}, %v{}", regs[a], regs[b]))
                }
                Op::Return(a) if pc + 1 == f.code.len() => {
                    writeln!(mlir, "    return %v{} : {ty}\n  }}\n}}", regs[a]).unwrap();
                    return Ok(Kernel {
                        mlir,
                        lanes: self.lanes,
                        params: f.params,
                        cost: self.lanes as u64 * f.code.len() as u64,
                    });
                }
                _ => {
                    return Err(error(
                        ins.span,
                        "#[elementwise] supports only straight-line f32 arithmetic",
                    ));
                }
            };
            writeln!(mlir, "    %v{id} = stablehlo.{rhs} : {ty}").unwrap();
            regs[dst] = id;
        }
        Err(error(view.span, "missing XLA return"))
    }
}
