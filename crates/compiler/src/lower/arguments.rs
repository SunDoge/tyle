//! Resolve labels statically. Iterate in source order, then place the
//! resulting registers at their formal indices in the call instruction.
use super::*;
pub(super) fn plan<'e, 'a, 'n>(
    args: &'e [Expr<'a>],
    names: impl ExactSizeIterator<Item = &'n str>,
    s: Span,
) -> Result<Vec<(usize, &'e Expr<'a>)>> {
    if args.len() != names.len() {
        return Err(Diagnostic {
            code: "E203",
            span: s,
            message: format!("expected {} arguments, found {}", names.len(), args.len()).into(),
        });
    }
    if !args
        .iter()
        .any(|a| matches!(a.kind, Expression::NamedArg(..)))
    {
        return Ok(args.iter().enumerate().collect());
    }
    // The parser enforces a positional prefix. An escaping trailing
    // block also occupies the last position without a label.
    let mut remaining = names
        .enumerate()
        .filter(|(i, _)| matches!(args[*i].kind, Expression::NamedArg(..)))
        .map(|(i, n)| (n, i))
        .collect::<BTreeMap<_, _>>();
    let mut order = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        if let Expression::NamedArg(label, value) = &arg.kind {
            let index = remaining.remove(label.text).ok_or_else(|| Diagnostic {
                code: "E246",
                span: label.span,
                message: format!("unknown or repeated argument label `{}`", label.text).into(),
            })?;
            order.push((index, value.as_ref()));
        } else {
            order.push((i, arg));
        }
    }
    Ok(order)
}
impl<'a> Builder<'a> {
    pub(super) fn call_arguments(
        &mut self,
        args: &[Expr<'a>],
        f: &Decl,
        s: Span,
    ) -> Result<Vec<Reg>> {
        let mut inputs = vec![0; args.len()];
        for (i, arg) in plan(args, f.params.iter().map(|p| p.0.text), s)? {
            inputs[i] = self.annotated(arg, f.params[i].1)?;
        }
        Ok(inputs)
    }
}
