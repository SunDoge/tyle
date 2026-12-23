//! Match calls and constructors in source order. Only the final register
//! vector is ordered by declaration. Patterns reuse matching without defaults.
use super::*;

pub(super) type Plan<'e, 'a> = Vec<(usize, &'e Expr<'a>)>;

#[derive(Clone, Copy)]
pub(super) enum Site {
    Call { trailing: bool },
    Fields,
}

pub(super) fn plan<'e, 'a, 'n>(
    actual: impl ExactSizeIterator<Item = (Option<Token<'a>>, &'e Expr<'a>)>,
    names: impl ExactSizeIterator<Item = &'n str>,
    site: Site,
    s: Span,
) -> Result<Plan<'e, 'a>> {
    let n = names.len();
    let count = actual.len();
    let trailing = matches!(site, Site::Call { trailing: true });
    if count > n || (trailing && count == 0) {
        return Err(match site {
            Site::Fields => diag("E211", "too many fields", s),
            Site::Call { .. } => arity(s),
        });
    }
    // Positional inputs form a prefix. Build the label index lazily so
    // ordinary positional calls don't allocate a map.
    let mut labels = None;
    let mut names = names;
    let mut order = Vec::with_capacity(count);
    for (i, (label, value)) in actual.enumerate() {
        let index = if trailing && i + 1 == count {
            n - 1
        } else if let Some(label) = label {
            let remaining = labels.get_or_insert_with(|| {
                names
                    .by_ref()
                    .enumerate()
                    .take(n - usize::from(trailing))
                    .skip(i)
                    .map(|(index, name)| (name, index))
                    .collect::<BTreeMap<_, _>>()
            });
            remaining.remove(label.text).ok_or_else(|| {
                let (code, kind) = match site {
                    Site::Fields => ("E211", "field"),
                    Site::Call { .. } => ("E246", "argument label"),
                };
                Diagnostic {
                    code,
                    span: label.span,
                    message: {
                        let mut message = format!("unknown or repeated {kind} `{}`", label.text);
                        let candidates = remaining
                            .keys()
                            .copied()
                            .filter(|n| !n.is_empty())
                            .take(8)
                            .collect::<Vec<_>>();
                        if !candidates.is_empty() {
                            message
                                .push_str(&format!(". Available names: {}", candidates.join(", ")));
                        }
                        message.into()
                    },
                }
            })?
        } else {
            i
        };
        order.push((index, value));
    }
    Ok(order)
}

pub(super) fn actuals<'e, 'a>(
    args: &'e [Expr<'a>],
) -> impl ExactSizeIterator<Item = (Option<Token<'a>>, &'e Expr<'a>)> {
    args.iter().map(|arg| match &arg.kind {
        Expression::NamedArg(label, value) => (Some(*label), value.as_ref()),
        _ => (None, arg),
    })
}

pub(super) struct Formal<'e, 'a> {
    pub name: &'e str,
    pub mutable: bool,
    pub annotation: Annotation,
    pub default: Option<&'e Expr<'a>>,
}

pub(super) fn parameter<'e, 'a>(f: &'e Decl<'a>, i: usize) -> Formal<'e, 'a> {
    let (name, annotation) = f.params[i];
    Formal {
        name: name.text,
        mutable: f.mutable_params.binary_search(&i).is_ok(),
        annotation,
        default: f.defaults.get(&i),
    }
}

impl<'a> Builder<'a> {
    /// Only unshadowed imports with no trailing callback can be deferred or suspended.
    pub(super) fn direct_import<'e>(
        &self,
        expr: &'e Expr<'a>,
    ) -> Option<(&'a Decl<'a>, &'e [Expr<'a>])> {
        let Expression::Call(name, args) = &expr.kind else {
            return None;
        };
        let &(_, f) = self.signatures.get(name)?;
        (f.imported && f.callback.is_none() && self.lookup(name).is_none()).then_some((f, args))
    }

    pub(super) fn check_registers(
        &self,
        f: &Decl<'a>,
        inputs: &[Reg],
        span: Span,
        location: impl Fn(usize) -> Span,
    ) -> Result<()> {
        if self.pure && !f.pure {
            return Err(pure::violation(span));
        }
        if inputs.len() != f.params.len() {
            return Err(arity(span));
        }
        for (i, (&r, (_, t))) in inputs.iter().zip(&f.params).enumerate() {
            // Missing arguments are checked when their defaults are filled.
            if r != usize::MAX {
                self.require(r, *t, location(i))?;
            }
        }
        Ok(())
    }

    pub(super) fn mutable_input(&mut self, arg: &Expr<'a>) -> Result<Reg> {
        let Expression::MutArg(token) = arg.kind else {
            return Err(diag("E268", "expected an explicit mut argument", arg.span));
        };
        let binding = self
            .lookup(token.text)
            .ok_or_else(|| unknown(token.text, token.span))?;
        if !binding.mutable {
            return Err(diag(
                "E206",
                "mut argument requires a mutable binding",
                token.span,
            ));
        }
        self.check_write(binding.reg, token.span)?;
        self.record_local(token.span, binding.declaration, binding.reg);
        arg.inferred.set(Some(self.regs[binding.reg]));
        self.pending_writes.push((binding.reg, token.span));
        Ok(binding.reg)
    }

    pub(super) fn check_mut_type(&self, reg: Reg, expected: Annotation, s: Span) -> Result<()> {
        // A value must fit in both directions. Never widen an exact type or
        // wrap a concrete value in an interface for a writeback parameter.
        self.require(reg, expected, s)?;
        if self.known[reg] != expected.exact {
            return Err(mismatch(s));
        }
        Ok(())
    }

    pub(super) fn writeback_type(&self, f: &Decl, s: Span) -> Result<Type> {
        let fields = f
            .mutable_params
            .iter()
            .map(|&i| f.params[i].1.ty)
            .chain([f.result.ty])
            .collect::<Vec<_>>();
        self.specialization("Tuple", &fields, s)
    }

    pub(super) fn direct_call(
        &mut self,
        id: usize,
        f: &Decl,
        inputs: Vec<Reg>,
        s: Span,
    ) -> Result<Reg> {
        if f.mutable_params.is_empty() {
            return self.emit_call(id, f.result, inputs.into(), s);
        }
        let targets = f
            .mutable_params
            .iter()
            .map(|&i| inputs[i])
            .collect::<Vec<_>>();
        self.writeback_call(id, f, inputs, &targets, s)
    }

    // Ordinary mut arguments target their input registers. A method can
    // instead target the interface binding from which self was unpacked.
    pub(super) fn writeback_call(
        &mut self,
        id: usize,
        f: &Decl,
        inputs: Vec<Reg>,
        targets: &[Reg],
        s: Span,
    ) -> Result<Reg> {
        let ty = self.writeback_type(f, s)?;
        let tuple = self.emit_call(id, Annotation::plain(ty), inputs.into(), s)?;
        for (field, (&index, &dest)) in f.mutable_params.iter().zip(targets).enumerate() {
            let inner = f.params[index].1.ty;
            if inner == self.regs[dest] {
                self.emit(Op::Read(dest, tuple, 0, field), s);
            } else {
                let updated = self.reg(inner, s)?;
                self.emit(Op::Read(updated, tuple, 0, field), s);
                let updated =
                    self.coerce_interface(updated, Annotation::plain(self.regs[dest]), s)?;
                self.emit(Op::Move(dest, updated), s);
            }
        }
        let result = self.reg(f.result.ty, s)?;
        self.known[result] = f.result.exact;
        self.emit(Op::Read(result, tuple, 0, targets.len()), s);
        Ok(result)
    }

    pub(super) fn emit_call(
        &mut self,
        id: usize,
        result: Annotation,
        inputs: Box<[Reg]>,
        span: Span,
    ) -> Result<Reg> {
        let out = self.reg(result.ty, span)?;
        self.known[out] = result.exact;
        self.emit(Op::Call(out, id, inputs), span);
        Ok(out)
    }

    pub(super) fn call_arguments(
        &mut self,
        args: &[Expr<'a>],
        f: &Decl<'a>,
        s: Span,
        trailing: bool,
    ) -> Result<Vec<Reg>> {
        let pending = self.pending_writes.len();
        let result = self.bind_inputs(
            actuals(args),
            f.params.len(),
            |i| parameter(f, i),
            Site::Call { trailing },
            None,
            s,
        );
        self.pending_writes.truncate(pending);
        result
    }

    pub(super) fn bind_inputs<'e, 'p>(
        &mut self,
        actual: impl ExactSizeIterator<Item = (Option<Token<'a>>, &'e Expr<'a>)>,
        len: usize,
        formal: impl Fn(usize) -> Formal<'p, 'a>,
        site: Site,
        base: Option<(Type, &Expr<'a>)>,
        s: Span,
    ) -> Result<Vec<Reg>>
    where
        'a: 'e,
        'a: 'p,
    {
        let order = plan(actual, (0..len).map(|i| formal(i).name), site, s)?;
        let count = order.len();
        let mut inputs = vec![usize::MAX; len];
        for (i, value) in order {
            let param = formal(i);
            if param.mutable {
                let dest = self.mutable_input(value)?;
                self.check_mut_type(dest, param.annotation, value.span)?;
                inputs[i] = dest;
                continue;
            }
            inputs[i] = self.annotated(value, param.annotation).map_err(|mut e| {
                if e.code == "E202" && !param.name.is_empty() && e.span == value.span {
                    let kind = match site {
                        Site::Fields => "field",
                        Site::Call { .. } => "argument",
                    };
                    e.message = format!("{kind} `{}`: {}", param.name, e.message).into();
                }
                e
            })?;
        }
        // An update evaluates its base exactly once, even with no missing fields.
        if let Some((ty, expr)) = base {
            let source = self.check(expr, ty)?;
            for (i, slot) in inputs.iter_mut().enumerate() {
                if *slot == usize::MAX {
                    *slot = self.reg(formal(i).annotation.ty, expr.span)?;
                    self.emit(Op::Read(*slot, source, 0, i), expr.span);
                }
            }
        } else if count < inputs.len() {
            self.fill_defaults(&mut inputs, formal, site, s)?;
        }
        Ok(inputs)
    }

    // Generic calls already evaluated their explicit operands during inference.
    pub(super) fn fill_defaults<'p>(
        &mut self,
        inputs: &mut [Reg],
        formal: impl Fn(usize) -> Formal<'p, 'a>,
        site: Site,
        s: Span,
    ) -> Result<()>
    where
        'a: 'p,
    {
        let count = inputs.iter().filter(|&&r| r != usize::MAX).count();
        let total = inputs.len();
        for (i, slot) in inputs.iter_mut().enumerate() {
            if *slot != usize::MAX {
                continue;
            }
            let param = formal(i);
            let default = param.default.ok_or_else(|| {
                let (code, what) = match site {
                    Site::Call { .. } => ("E203", "argument"),
                    Site::Fields => ("E211", "field"),
                };
                Diagnostic {
                    code,
                    span: s,
                    message: format!(
                        "missing {what} `{}` (expected {total}, found {count})",
                        param.name
                    )
                    .into(),
                }
            })?;
            // A chain of field defaults can be deeper than any individual AST.
            if self.default_depth >= 32 {
                return Err(limit(default.span));
            }
            self.default_depth += 1;
            let result = self.annotated(default, param.annotation);
            self.default_depth -= 1;
            *slot = result?;
        }
        Ok(())
    }
}
