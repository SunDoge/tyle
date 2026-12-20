//! Bind a scalar tail call to a granted host function. Retain the invocation,
//! its source position and its entire fuel cost. No callback result is cached.
use super::*;

pub(crate) struct Forward<'a> {
    types: &'a Registry,
    name: &'a str,
    epoch: usize,
    grant: usize,
    required: u64,
    params: &'a [Type],
    constants: [Value; 4],
    count: usize,
    span: Span,
}
impl<'a> Forward<'a> {
    // Only called after the entire module has linked successfully.
    pub fn bind(
        m: &'a VerifiedModule,
        rt: &Runtime,
        id: usize,
        slots: usize,
        frames: usize,
    ) -> Option<Self> {
        let epoch = rt.epoch();
        if epoch == 0 || frames < 2 {
            return None;
        }
        let f = &m.stored_functions()[id];
        let [
            prefix @ ..,
            Instruction {
                op: Op::Call(dest, target, inputs),
                ..
            },
            Instruction {
                op: Op::Return(output),
                ..
            },
        ] = &*f.code
        else {
            return None;
        };
        if dest != output
            || prefix.len() > 4
            || slots < m.layouts[id].size.checked_add(m.layouts[*target].size)?
        {
            return None;
        }
        let g = &m.stored_functions()[*target];
        let [
            Instruction {
                op: Op::Native(result, Native::Host(key, params, out), args),
                span,
            },
            Instruction {
                op: Op::Return(ret),
                ..
            },
        ] = &*g.code
        else {
            return None;
        };
        let scalar = |t: &Type| t.is_numeric() || *t == Type::Bool;
        if ret != result
            || !scalar(out)
            || !params.iter().all(scalar)
            || !args.iter().copied().eq(0..g.params)
        {
            return None;
        }
        let mut constants = [Value::Bool(false); 4];
        if prefix.is_empty() {
            if !inputs.iter().copied().eq(0..f.params) {
                return None;
            }
        } else {
            if f.params != 0 || inputs.len() > constants.len() {
                return None;
            }
            for (slot, &reg) in constants.iter_mut().zip(inputs) {
                *slot = prefix.iter().rev().find_map(|i| match i.op {
                    Op::Const(d, value) if d == reg => Some(value),
                    _ => None,
                })?;
            }
            if !prefix.iter().all(|i| matches!(i.op, Op::Const(..))) {
                return None;
            }
        }
        let (grant, cost) = rt.binding(key)?;
        Some(Self {
            types: m.registry(),
            name: &f.name,
            epoch,
            grant,
            required: cost.checked_add((f.code.len() + g.code.len()) as u64)?,
            params: &f.regs[..f.params],
            constants,
            count: inputs.len(),
            span: *span,
        })
    }
    #[inline(always)]
    pub fn call(
        &self,
        rt: &mut Runtime,
        name: &str,
        args: &[Value],
        fuel: u64,
    ) -> Option<Result<Value, Failure>> {
        if self.epoch != rt.epoch()
            || fuel < self.required
            || self.name != name
            || self.params.len() != args.len()
        {
            return None;
        }
        let inputs = if args.is_empty() {
            &self.constants[..self.count]
        } else {
            if args.iter().zip(self.params).any(|(v, t)| v.ty() != *t) {
                return None;
            }
            args
        };
        Some(
            rt.call_scalar(self.types, self.grant, inputs)
                .map_err(|trap| Failure {
                    trap,
                    span: self.span,
                }),
        )
    }
}
