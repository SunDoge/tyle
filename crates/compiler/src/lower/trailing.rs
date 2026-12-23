//! A trailing block is a non-escaping, statically typed callback. Lower it
//! in its caller's lexical environment, and splice its IR only at body().
//! No function pointer, environment allocation or VM callback is involved.
use super::*;
use std::mem;

pub(super) struct Fragment {
    pub inputs: Vec<Reg>,
    pub code: Vec<Instruction>,
    pub result: Reg,
}
pub(super) fn missing(s: Span) -> Diagnostic {
    diag(
        "E228",
        "expected an explicitly marked #[trailing] fn and a final block",
        s,
    )
}

impl<'a> Builder<'a> {
    fn fragment(&mut self, body: &[Stmt<'a>], ty: Annotation, s: Span) -> Result<Fragment> {
        let dest = self.reg(ty.ty, s)?;
        self.known[dest] = ty.exact;
        let saved = mem::take(&mut self.code);
        let defers = mem::take(&mut self.defers);
        let loops = mem::take(&mut self.loops);
        let tries = mem::take(&mut self.tries);
        let result = mem::replace(&mut self.result, ty.ty);
        let exact = mem::replace(&mut self.exact_result, ty.exact);
        let prior = self.inline_result.replace(dest);
        if !self.statements(body)? {
            if self.types.name(ty.ty) != "void" {
                return Err(diag("E204", "missing block result", s));
            }
            self.return_void(s)?;
        }
        let mut code = mem::replace(&mut self.code, saved);
        let end = code.len();
        for i in &mut code {
            if matches!(i.op, Op::Jump(usize::MAX)) {
                i.op = Op::Jump(end);
            }
        }
        self.inline_result = prior;
        self.exact_result = exact;
        self.result = result;
        self.defers = defers;
        self.loops = loops;
        self.tries = tries;
        Ok(Fragment {
            inputs: vec![],
            code,
            result: dest,
        })
    }
    fn append(&mut self, fragment: &Fragment, s: Span) -> Result<()> {
        // Repeated or nested calls must not amplify source literals without bound.
        if fragment.code.len() > MAX_CODE.saturating_sub(self.code.len()) {
            return Err(limit(s));
        }
        for i in &fragment.code {
            let extra = match &i.op {
                Op::Select(cases, _) => cases.iter().map(|c| c.args.len() + 1).sum(),
                Op::Native(_, Native::Literal(_, b), _) => b.len(),
                Op::Call(_, _, a) | Op::Native(_, _, a) | Op::Pack(_, _, a) => a.len(),
                _ => 0,
            };
            *self.work = self.work.checked_sub(extra + 1).ok_or_else(|| limit(s))?;
        }
        let base = self.code.len();
        self.code.extend(fragment.code.iter().cloned().map(|mut i| {
            if let Op::Select(cases, fallback) = &mut i.op {
                for case in cases {
                    case.target += base;
                }
                if let Some(p) = fallback {
                    *p += base;
                }
            }
            if let Op::Jump(p) | Op::JumpIfFalse(_, p) = &mut i.op {
                *p += base;
            }
            i
        }));
        Ok(())
    }
    pub(super) fn invoke_block(&mut self, args: &[Expr<'a>], span: Span) -> Result<Reg> {
        let sig = self.callback.as_ref().unwrap().0;
        if sig.inputs.len() != args.len() {
            return Err(arity(span));
        }
        // Evaluate all operands before writing the shared parameter registers.
        // An operand can itself invoke the very same block.
        let mut values = Vec::with_capacity(args.len());
        for (arg, annotation) in args.iter().zip(&sig.inputs) {
            values.push(self.annotated(arg, *annotation)?);
        }
        let (_, fragment) = self.callback.take().unwrap();
        for (&dst, src) in fragment.inputs.iter().zip(values) {
            self.emit(Op::Move(dst, src), span);
        }
        self.append(&fragment, span)?;
        // Distinct calls in one expression must retain distinct return values.
        let out = self.reg(self.regs[fragment.result], span)?;
        self.known[out] = self.known[fragment.result];
        self.emit(Op::Move(out, fragment.result), span);
        self.callback = Some((sig, fragment));
        Ok(out)
    }
    pub(super) fn trailing(
        &mut self,
        name: &str,
        args: &[Expr<'a>],
        params: &[Token<'a>],
        body: &[Stmt<'a>],
        s: Span,
    ) -> Result<Reg> {
        self.trailing_inner(name, args, params, body, s, None)
    }

    pub(super) fn trailing_method(
        &mut self,
        source: &Expr<'a>,
        method: Token<'a>,
        args: &[Expr<'a>],
        params: &[Token<'a>],
        body: &[Stmt<'a>],
        s: Span,
    ) -> Result<Reg> {
        let receiver = self.infer(source)?;
        let name = format!("{}${}", self.types.name(self.regs[receiver]), method.text);
        if !self
            .signatures
            .get(name.as_str())
            .and_then(|(_, f)| f.callback.as_ref())
            .is_some_and(|cb| cb.trailing)
        {
            return Err(missing(s));
        }
        self.trailing_inner(&name, args, params, body, s, Some(receiver))
    }

    /// A concrete noescape method can also accept a final explicit lambda.
    pub(super) fn explicit_method_block(
        &mut self,
        receiver: Reg,
        method: Token<'_>,
        args: &[Expr<'a>],
        s: Span,
    ) -> Result<Option<Reg>> {
        let Some((last, rest)) = args.split_last() else {
            return Ok(None);
        };
        let last = match &last.kind {
            Expression::NamedArg(_, value) => value.as_ref(),
            _ => last,
        };
        let Expression::Lambda(params, body) = &last.kind else {
            return Ok(None);
        };
        let name = format!("{}${}", self.types.name(self.regs[receiver]), method.text);
        let Some(cb) = self
            .signatures
            .get(name.as_str())
            .and_then(|(_, f)| f.callback.as_ref())
        else {
            return Ok(None);
        };
        if let Expression::NamedArg(label, _) = &args.last().unwrap().kind
            && label.text != cb.name.text
        {
            return Err(diag("E246", "expected callback parameter name", label.span));
        }
        self.trailing_inner(&name, rest, params, body, s, Some(receiver))
            .map(Some)
    }

    fn trailing_inner(
        &mut self,
        name: &str,
        args: &[Expr<'a>],
        params: &[Token<'a>],
        body: &[Stmt<'a>],
        s: Span,
        receiver: Option<Reg>,
    ) -> Result<Reg> {
        let &(_, f) = self.signatures.get(name).ok_or_else(|| missing(s))?;
        let cb = f.callback.as_ref().ok_or_else(|| missing(s))?;
        if self.lookup(name).is_some() {
            return Err(missing(s));
        }
        if self.pure {
            return Err(pure::violation(s));
        }
        if params.len() != cb.inputs.len() {
            return Err(arity(s));
        }
        if self.inline_depth >= 12 {
            return Err(limit(s));
        }
        let mut locals = BTreeMap::new();
        let offset = usize::from(receiver.is_some());
        let inputs = self.bind_inputs(
            arguments::actuals(args),
            f.params.len() - offset,
            |i| arguments::parameter(f, i + offset),
            arguments::Site::Call { trailing: false },
            None,
            s,
        )?;
        for (i, r) in receiver.into_iter().chain(inputs).enumerate() {
            let (t, annotation) = &f.params[i];
            let copy = self.reg(annotation.ty, s)?;
            self.emit(Op::Move(copy, r), s);
            self.known[copy] = annotation.exact;
            locals.insert(
                t.text,
                Binding {
                    declaration: t.span,
                    handle: None,
                    reg: copy,
                    mutable: f.mutable_params.contains(&i),
                    constant: None,
                },
            );
        }
        self.inline_depth += 1;
        self.scopes.push(BTreeMap::new());
        let mut inputs = Vec::with_capacity(params.len());
        for (&token, ty) in params.iter().zip(&cb.inputs) {
            let r = self.reg(ty.ty, token.span)?;
            self.known[r] = ty.exact;
            if token.text != "_" {
                self.bind(token, r, false)?;
            }
            inputs.push(r);
        }
        let mut block = self.fragment(body, cb.result, s)?;
        self.scopes.pop();
        block.inputs = inputs;
        let old = self.callback.replace((cb, block));
        let scopes = mem::replace(&mut self.scopes, vec![locals]);
        let previous = mem::replace(
            &mut self.namespace,
            f.name.text.split_once("::").map(|(m, _)| m),
        );
        let previous_addresses = self.addressed.replace(&f.addressed);
        for &i in &f.mutable_params {
            let name = f.params[i].0;
            self.promote(name, self.lookup(name.text).unwrap().reg, true)?;
        }
        let expansion = self.fragment(&f.body, f.result, f.name.span)?;
        self.addressed = previous_addresses;
        self.namespace = previous;
        self.scopes = scopes;
        self.callback = old;
        self.inline_depth -= 1;
        self.append(&expansion, s)?;
        Ok(expansion.result)
    }
}
