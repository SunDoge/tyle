//! A try expression only redirects explicit Result propagation. No VM
//! handler, stack unwind, or implicit branch on ordinary Result values.
use super::*;

#[derive(Default)]
pub(super) struct Boundary {
    // Every error edge initializes the same payload register. The tail
    // determines the success type, so defer constructing Err until the join.
    cleanup_base: usize,
    error: Option<Reg>,
    pub exits: Vec<usize>,
}

impl<'a> Builder<'a> {
    pub(super) fn result_type(&self, ok: Type, err: Type, s: Span) -> Result<Type> {
        let (a, b) = (self.types.name(ok), self.types.name(err));
        if let Some(t) = self.types.lookup(&format!("Result<{a},{b}>")) {
            return Ok(t);
        }
        self.generics.pending.set(Some(generic::Request {
            name: "Result".into(),
            args: vec![a.into(), b.into()],
            span: s,
        }));
        Err(diag("E230", "cannot specialize Result", s))
    }
    pub(super) fn result_parts(&self, t: Type) -> Option<(Type, Type)> {
        if !self.types.name(t).starts_with("Result<") {
            return None;
        }
        Some((
            self.types.variant(t, 0)?.fields.first()?.1,
            self.types.variant(t, 1)?.fields.first()?.1,
        ))
    }
    pub(super) fn try_block(
        &mut self,
        body: &[Stmt<'a>],
        tail: &Expr<'a>,
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        let hint = expected
            .map(|a| {
                self.result_parts(a.ty)
                    .ok_or_else(|| diag("E233", "try produces Result<T,E>", s))
            })
            .transpose()?;
        let base = self.defers.len();
        self.tries.push(Boundary {
            cleanup_base: base,
            ..Boundary::default()
        });
        self.scopes.push(BTreeMap::new());
        self.statements_keep(body)?;
        let value = self.contextual(tail, hint.map(|(ok, _)| Annotation::plain(ok)))?;
        self.close_scope(base, tail.span);
        self.scopes.pop();
        let boundary = self.tries.pop().unwrap();
        let error = boundary.error.map(|r| self.regs[r]);
        let err = match (hint, error) {
            (Some((_, t)), Some(actual)) if t != actual => {
                return Err(diag("E222", "incompatible Result error type in try", s));
            }
            (Some((_, t)), _) | (_, Some(t)) => t,
            _ => {
                return Err(diag(
                    "E233",
                    "cannot infer try error type; annotate Result<T,E>",
                    s,
                ));
            }
        };
        let ty = self.result_type(self.regs[value], err, s)?;
        let out = self.reg(ty, s)?;
        self.emit(Op::Pack(out, 0, Box::new([value])), tail.span);
        if let Some(error) = boundary.error
            && !boundary.exits.is_empty()
        {
            let done = self.emit(Op::Jump(0), s);
            for pc in boundary.exits {
                self.patch(pc);
            }
            self.emit(Op::Pack(out, 1, Box::new([error])), s);
            self.patch(done);
        }
        Ok(out)
    }

    pub(super) fn propagate(&mut self, e: &Expr<'a>, s: Span) -> Result<Reg> {
        let x = self.infer(e)?;
        let ty = self.regs[x];
        let invalid = || {
            diag(
                "E222",
                "? requires compatible Result error types or an Option-returning function",
                s,
            )
        };
        let (ok, err) = if let Some(inner) = self.types.option_element(ty) {
            if !self.tries.is_empty() || self.types.option_element(self.result).is_none() {
                return Err(invalid());
            }
            (inner, None)
        } else {
            let (ok, err) = self.result_parts(ty).ok_or_else(invalid)?;
            if self.tries.is_empty() && self.result_parts(self.result).map(|p| p.1) != Some(err) {
                return Err(invalid());
            }
            (ok, Some(err))
        };
        let test = self.reg(Type::Bool, s)?;
        self.emit(Op::Is(test, x, 1), s);
        let success = self.emit(Op::JumpIfFalse(test, 0), s);
        let payload = if let Some(t) = err {
            let r = match self.tries.last().and_then(|b| b.error) {
                Some(r) if self.regs[r] != t => return Err(invalid()),
                Some(r) => r,
                None => self.reg(t, s)?,
            };
            self.emit(Op::Read(r, x, 1, 0), s);
            Some(r)
        } else {
            None
        };
        if self.tries.is_empty() {
            let wrapped = self.reg(self.result, s)?;
            self.emit(Op::Pack(wrapped, 1, payload.into_iter().collect()), s);
            self.emit(Op::Return(wrapped), s);
        } else {
            self.cleanup_since(self.tries.last().unwrap().cleanup_base, s);
            let pc = self.emit(Op::Jump(0), s);
            let target = self.tries.last_mut().unwrap();
            target.error = payload;
            target.exits.push(pc);
        }
        self.patch(success);
        let val = self.reg(ok, s)?;
        self.emit(Op::Read(val, x, 0, 0), s);
        Ok(val)
    }
}
