//! Match calls and constructors in source order. Only the final register
//! vector is ordered by declaration. Patterns reuse matching without defaults.
use super::*;

// Labels are ASCII. Bound diagnostic work even for very long identifiers.
fn close_label(a: &str, b: &str) -> bool {
    if a.len().max(b.len()) > 128 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (a, b) = if a.len() >= b.len() {
        (a.as_bytes(), b.as_bytes())
    } else {
        (b.as_bytes(), a.as_bytes())
    };
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if a.len() != b.len() {
        return a[i + 1..] == b[i..];
    }
    i < b.len()
        && (a[i + 1..] == b[i + 1..]
            || (i + 1 < b.len()
                && a[i] == b[i + 1]
                && a[i + 1] == b[i]
                && a[i + 2..] == b[i + 2..]))
}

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
                        if let Some(name) =
                            remaining.keys().find(|name| close_label(label.text, name))
                        {
                            message.push_str(&format!(". Did you mean `{name}`?"));
                        }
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
    pub annotation: Annotation,
    pub default: Option<&'e Expr<'a>>,
}

pub(super) fn parameter<'e, 'a>(f: &'e Decl<'a>, i: usize) -> Formal<'e, 'a> {
    let (name, annotation) = f.params[i];
    Formal {
        name: name.text,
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
        self.bind_inputs(
            actuals(args),
            f.params.len(),
            |i| parameter(f, i),
            Site::Call { trailing },
            None,
            s,
        )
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
