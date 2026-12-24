use super::*;

impl<'a> Builder<'a> {
    pub(super) fn task_scope(
        &mut self,
        body: &[Stmt<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Option<Reg>> {
        let base = self.defers.len();
        if base >= MAX_DEFERRED {
            return Err(limit(s));
        }
        let marker = self.native(Native::ScopeBegin, vec![], s)?;
        self.defers.push(Cleanup::Scope(marker));
        let unit = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
        let hint = expected.or_else(|| {
            (!matches!(body.last().map(|s| &s.kind), Some(Statement::Tail(_))))
                .then_some(Annotation::plain(unit))
        });
        let value = self.branch_value(body, hint, s)?;
        if value.is_some() {
            self.close_scope(base, s);
        } else {
            self.defers.truncate(base);
        }
        Ok(value)
    }

    pub(super) fn wait_kind(
        &self,
        ty: Annotation,
        checked: bool,
        s: Span,
    ) -> Result<(Native, Annotation)> {
        if !checked {
            return Ok((Native::Wait(ty.ty), ty));
        }
        let error = self.types.lookup("TaskError").ok_or_else(|| mismatch(s))?;
        let result = self.result_type(ty.ty, error, s)?;
        Ok((Native::TryWait(result), Annotation::plain(result)))
    }

    pub(super) fn channel_case(
        &mut self,
        r: Reg,
        name: &str,
        args: &[Expr<'a>],
        s: Span,
    ) -> Result<(Native, Vec<Reg>, Annotation)> {
        let Some(Kind::Channel(item)) = self.types.descriptor(self.regs[r]).map(|d| &d.kind) else {
            return Err(mismatch(s));
        };
        let (op, args) = match (name, args) {
            ("recv", []) => {
                let ty = self
                    .types
                    .lookup(&format!("Option<{}>", self.types.name(*item)))
                    .ok_or_else(|| mismatch(s))?;
                (Native::Recv(ty), vec![r])
            }
            ("send", [e]) => (Native::ChannelSend, vec![r, self.check(e, *item)?]),
            _ => {
                return Err(diag(
                    "E259",
                    "expected channel.send(value) or channel.recv()",
                    s,
                ));
            }
        };
        let ty = op
            .signature(
                self.types,
                &args.iter().map(|&r| self.regs[r]).collect::<Vec<_>>(),
            )
            .ok_or_else(|| mismatch(s))?;
        Ok((op, args, Annotation::plain(ty)))
    }
    pub(super) fn wait_one(
        &mut self,
        op: Native,
        args: Vec<Reg>,
        result: Annotation,
        span: Span,
    ) -> Result<Reg> {
        if self.pure {
            return Err(pure::violation(span));
        }
        let dest = self.reg(result.ty, span)?;
        self.known[dest] = result.exact;
        let case = SelectCase {
            import: op,
            args: args.into(),
            dest,
            target: self.code.len() + 1,
            span,
        };
        self.emit(Op::Select(Box::new([case]), None), span);
        if let Some(t) = result.exact {
            self.native(Native::Narrow(t), vec![dest], span)?;
        }
        Ok(dest)
    }

    pub(super) fn request(&mut self, expr: &Expr<'a>) -> Result<(Native, Vec<Reg>, Annotation)> {
        let invalid = || diag("E259", "expected a direct #[suspend] import", expr.span);
        let (f, args) = self
            .direct_import(expr)
            .filter(|(f, _)| f.suspend)
            .ok_or_else(invalid)?;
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
            let checked = matches!(&expr.kind, Expression::Method(_,n,_) if n.text=="try_join");
            let expr = match &expr.kind {
                Expression::Method(src, n, args)
                    if matches!(n.text, "join" | "try_join") && args.is_empty() =>
                {
                    src.as_ref()
                }
                _ => expr,
            };
            let (import, args, result) = if let Expression::Name(name) = &expr.kind {
                let binding = self.lookup(name).ok_or_else(|| unknown(name, expr.span))?;
                let ty = binding
                    .handle
                    .ok_or_else(|| diag("E259", "expected a task handle", expr.span))?;
                if cases.iter().any(|case: &SelectCase| {
                    matches!(case.import, Native::Wait(_) | Native::TryWait(_))
                        && case.args[0] == binding.reg
                }) {
                    return Err(diag("E259", "duplicate task handle in select", expr.span));
                }
                let (op, result) = self.wait_kind(ty, checked, expr.span)?;
                (op, vec![binding.reg], result)
            } else if let Expression::Method(src, n, args) = &expr.kind {
                let r = self.infer(src)?;
                self.channel_case(r, n.text, args, expr.span)?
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
