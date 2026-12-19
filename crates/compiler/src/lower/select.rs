use super::*;

impl<'a> Builder<'a> {
    pub(super) fn request(&mut self, expr: &Expr<'a>) -> Result<(Native, Vec<Reg>, Annotation)> {
        let invalid = || diag("E259", "expected a direct #[suspend] import", expr.span);
        let Expression::Call(name, args) = &expr.kind else {
            return Err(invalid());
        };
        let &(_, f) = self.signatures.get(name).ok_or_else(invalid)?;
        if !f.imported || !f.suspend || f.callback.is_some() || self.lookup(name).is_some() {
            return Err(invalid());
        }
        let args = self.call_arguments(args, f, expr.span, false)?;
        let import = Native::Suspend(
            f.name.text.into(),
            f.params.iter().map(|(_, a)| a.ty).collect(),
            f.result.ty,
        );
        Ok((import, args, f.result))
    }
    pub(super) fn select(
        &mut self,
        arms: &[SelectArm<'a>],
        expected: Option<Annotation>,
        span: Span,
    ) -> Result<Option<Reg>> {
        if self.pure {
            return Err(pure::violation(span));
        }
        // Evaluate arguments once, before introducing any branch-local bindings.
        let mut cases = Vec::new();
        for arm in arms {
            let Some((_, expr)) = &arm.input else {
                continue;
            };
            let (import, args, result) = if let Expression::Name(name) = &expr.kind {
                let binding = self.lookup(name).ok_or_else(|| unknown(name, expr.span))?;
                let ty = binding
                    .handle
                    .ok_or_else(|| diag("E259", "expected a task handle", expr.span))?;
                if cases.iter().any(|case: &SelectCase| {
                    matches!(case.import, Native::Wait(_)) && case.args[0] == binding.reg
                }) {
                    return Err(diag("E259", "duplicate task handle in select", expr.span));
                }
                (Native::Wait(ty.ty), vec![binding.reg], ty)
            } else {
                self.request(expr)?
            };
            let dest = self.reg(result.ty, expr.span)?;
            self.known[dest] = result.exact;
            cases.push(SelectCase {
                import,
                args: args.into(),
                dest,
                target: 0,
                span: expr.span,
            });
        }
        let pc = self.emit(Op::Select(Box::new([]), None), span);
        let mut fallback = None;
        let mut dest = None;
        let mut exits = Vec::new();
        for (index, arm) in arms.iter().enumerate() {
            self.scopes.push(BTreeMap::new());
            if let Some((binding, _)) = &arm.input {
                let case = &mut cases[index];
                case.target = self.code.len();
                if let Some(t) = self.known[case.dest] {
                    self.native(Native::Narrow(t), vec![case.dest], case.span)?;
                }
                if binding.text != "_" {
                    self.bind(*binding, case.dest, false)?;
                }
            } else {
                fallback = Some(self.code.len());
            }
            let hint = expected.or_else(|| dest.map(|r| Annotation::plain(self.regs[r])));
            let value = if matches!(arm.body.last().map(|s| &s.kind), Some(Statement::Tail(_))) {
                self.branch_value(&arm.body, hint, arm.span)?
            } else if self.statements(&arm.body)? {
                None
            } else {
                let void = self
                    .types
                    .lookup("void")
                    .ok_or_else(|| mismatch(arm.span))?;
                let r = self.reg(void, arm.span)?;
                self.emit(Op::Pack(r, 0, Box::new([])), arm.span);
                if let Some(t) = hint {
                    self.require(r, t, arm.span)?;
                }
                Some(r)
            };
            if let Some(r) = value {
                let d = if let Some(d) = dest {
                    if self.known[d] != self.known[r] {
                        self.known[d] = None;
                    }
                    d
                } else {
                    let d = self.reg(self.regs[r], arm.span)?;
                    self.known[d] = self.known[r];
                    dest = Some(d);
                    d
                };
                self.emit(Op::Move(d, r), arm.span);
                exits.push(self.emit(Op::Jump(0), arm.span));
            }
            self.scopes.pop();
        }
        self.code[pc].op = Op::Select(cases.into(), fallback);
        for exit in exits {
            self.patch(exit);
        }
        Ok(dest)
    }
}
