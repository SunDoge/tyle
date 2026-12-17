//! Closure conversion. One verified dispatcher per signature switches on a
//! bounded site tag. The script never supplies a function index or stack address.
use super::*;

struct Site {
    body: usize,
    captures: Vec<Type>,
    span: Span,
}
struct Dispatch {
    id: usize,
    sites: Vec<Site>,
    span: Span,
}
pub(super) struct State {
    pub(super) constants: BTreeMap<String, (usize, Annotation)>,
    count: usize,
    base: usize,
    generated: Vec<Option<(Function, Effects)>>,
    dispatch: BTreeMap<Type, Dispatch>,
}
impl State {
    pub(super) fn new(base: usize) -> Self {
        Self {
            base,
            constants: BTreeMap::new(),
            count: 0,
            generated: vec![],
            dispatch: BTreeMap::new(),
        }
    }
    pub(super) fn push_constant(
        &mut self,
        regs: Vec<Type>,
        code: Vec<Instruction>,
        result: Type,
        effects: Effects,
        s: Span,
    ) -> Result<usize> {
        self.count += 1;
        if self.count > 128 {
            return Err(limit(s));
        }
        let id = self.reserve(s)?;
        self.generated[id - self.base] = Some((
            Function {
                name: format!("$const{id}").into(),
                params: 0,
                result,
                regs: regs.into(),
                code: code.into(),
            },
            effects,
        ));
        Ok(id)
    }
    fn reserve(&mut self, span: Span) -> Result<usize> {
        let id = self.base + self.generated.len();
        if id >= MAX_FUNCTIONS {
            return Err(limit(span));
        }
        self.generated.push(None);
        Ok(id)
    }
    fn dispatcher(&mut self, ty: Type, span: Span) -> Result<&mut Dispatch> {
        if !self.dispatch.contains_key(&ty) {
            let id = self.reserve(span)?;
            self.dispatch.insert(
                ty,
                Dispatch {
                    id,
                    sites: vec![],
                    span,
                },
            );
        }
        Ok(self.dispatch.get_mut(&ty).unwrap())
    }
    pub(super) fn finish(
        mut self,
        types: &mut Registry,
        out: &mut Vec<Function>,
        graph: &mut Vec<Effects>,
    ) -> Result<()> {
        for (ty, dispatch) in self.dispatch {
            let Some(Kind::Closure { inputs, result, .. }) = types.descriptor(ty).map(|d| &d.kind)
            else {
                return Err(mismatch(dispatch.span));
            };
            let mut regs = vec![ty];
            regs.extend(inputs);
            let result = *result;
            let params = regs.len();
            let mut code = vec![];
            let mut effects = Effects::default();
            let mut shapes = vec![];
            for (tag, site) in dispatch.sites.into_iter().enumerate() {
                let span = site.span;
                if regs.len() + site.captures.len() + 2 > MAX_REGS {
                    return Err(limit(span));
                }
                let test = regs.len();
                regs.push(Type::Bool);
                code.push(Instruction {
                    op: Op::Native(test, Native::ClosureIs(tag), Box::new([0])),
                    span,
                });
                let branch = code.len();
                code.push(Instruction {
                    op: Op::JumpIfFalse(test, 0),
                    span,
                });
                let mut args = vec![];
                for (index, &t) in site.captures.iter().enumerate() {
                    let dest = regs.len();
                    regs.push(t);
                    code.push(Instruction {
                        op: Op::Native(dest, Native::Capture(tag, index), Box::new([0])),
                        span,
                    });
                    args.push(dest);
                }
                args.extend(1..params);
                let dest = regs.len();
                regs.push(result);
                effects.calls.push((site.body, span, false));
                code.push(Instruction {
                    op: Op::Call(dest, site.body, args.into()),
                    span,
                });
                code.push(Instruction {
                    op: Op::Return(dest),
                    span,
                });
                code[branch].op = Op::JumpIfFalse(test, code.len());
                shapes.push(site.captures);
            }
            code.push(Instruction {
                op: Op::InvalidVariant,
                span: dispatch.span,
            });
            types
                .define_captures(ty, dispatch.id - self.base + out.len(), shapes)
                .map_err(|_| mismatch(dispatch.span))?;
            let name = format!("$invoke{}", dispatch.id).into();
            self.generated[dispatch.id - self.base] = Some((
                Function {
                    name,
                    params,
                    result,
                    regs: regs.into(),
                    code: code.into(),
                },
                effects,
            ));
        }
        for entry in self.generated {
            let (f, e) = entry.ok_or_else(|| limit(Span::default()))?;
            out.push(f);
            graph.push(e);
        }
        Ok(())
    }
}

impl<'a> Builder<'a> {
    pub(super) fn close(
        &mut self,
        expr: &ClosureExpr<'a>,
        inferred: &[Type],
        expected: Option<Annotation>,
        span: Span,
    ) -> Result<Reg> {
        if self.closure_depth >= 8 || self.stage {
            return Err(limit(span));
        }
        let hint = match expected {
            Some(a) => match self.types.descriptor(a.ty).map(|d| &d.kind) {
                Some(Kind::Closure { inputs, result, .. }) if inputs.len() == expr.params.len() => {
                    Some((inputs, *result))
                }
                Some(Kind::Closure { .. }) => return Err(arity(span)),
                _ => return Err(mismatch(span)),
            },
            None => None,
        };
        // All initializers are evaluated in the enclosing scope, in source order.
        let mut values = vec![];
        for (_, expression) in &expr.captures {
            let r = self.infer(expression)?;
            let saved = self.reg(self.regs[r], expression.span)?;
            self.emit(Op::Move(saved, r), expression.span);
            values.push(saved);
        }
        let mut nested = Builder::new(
            self.closures,
            self.generics,
            self.signatures,
            self.validated,
            self.types,
            self.work,
        );
        nested.closure_depth = self.closure_depth + 1;
        nested.infer_result = hint.is_none();
        nested.pure = false;
        nested.namespace = self.namespace;
        nested.result = hint.map_or(Type::Bool, |(_, r)| r);
        for ((name, _), &value) in expr.captures.iter().zip(&values) {
            let r = nested.reg(self.regs[value], name.span)?;
            nested.bind(*name, r, false)?;
        }
        let mut params = vec![];
        for (i, (name, annotation)) in expr.params.iter().enumerate() {
            let t = match (annotation, hint) {
                (Some(a), _) if a.exact.is_some() => return Err(mismatch(name.span)),
                (Some(a), Some((inputs, _))) if inputs[i] != a.ty => {
                    return Err(mismatch(name.span));
                }
                (Some(a), _) => a.ty,
                (None, Some((inputs, _))) => inputs[i],
                (None, None) if i < inferred.len() => inferred[i],
                _ => {
                    return Err(diag(
                        "E239",
                        "annotate the closure parameter or supply a fn signature",
                        name.span,
                    ));
                }
            };
            params.push(t);
            let r = nested.reg(t, name.span)?;
            if name.text != "_" {
                nested.bind(*name, r, false)?;
            }
        }
        if !nested.statements(&expr.body)? {
            if !nested.infer_result && nested.types.name(nested.result) != "void" {
                return Err(diag("E204", "missing closure result", span));
            }
            nested.return_void(span)?;
        }
        let result = nested.result;
        let names = params
            .iter()
            .chain([&result])
            .map(|&t| self.types.name(t))
            .collect::<Vec<_>>();
        let key = generic::canonical("fn", &names);
        let Some(ty) = self.types.lookup(&key) else {
            self.generics.pending.set(Some(generic::Request {
                name: "fn".into(),
                args: names.into_iter().map(str::to_owned).collect(),
                span,
            }));
            return Err(mismatch(span));
        };
        let body = nested.closures.reserve(span)?;
        let captures = nested.regs[..values.len()].to_vec();
        let f = Function {
            name: format!("$closure{body}").into(),
            params: values.len() + params.len(),
            result,
            regs: nested.regs.into(),
            code: nested.code.into(),
        };
        nested.closures.generated[body - nested.closures.base] = Some((f, nested.effects));
        let dispatch = nested.closures.dispatcher(ty, span)?;
        let tag = dispatch.sites.len();
        dispatch.sites.push(Site {
            body,
            captures,
            span,
        });
        let out = self.reg(ty, span)?;
        self.emit(Op::Native(out, Native::Close(ty, tag), values.into()), span);
        Ok(out)
    }
    pub(super) fn invoke(&mut self, source: Reg, args: &[Expr<'a>], span: Span) -> Result<Reg> {
        let ty = self.regs[source];
        let Some(Kind::Closure { inputs, .. }) = self.types.descriptor(ty).map(|d| &d.kind) else {
            return Err(diag("E205", "local value is not callable", span));
        };
        if self.pure {
            return Err(pure::violation(span));
        }
        if inputs.len() != args.len() {
            return Err(arity(span));
        }
        let copy = self.reg(ty, span)?;
        self.emit(Op::Move(copy, source), span);
        let mut regs = vec![copy];
        for (arg, &t) in args.iter().zip(inputs) {
            regs.push(self.check(arg, t)?);
        }
        self.invoke_regs(regs, span)
    }
    pub(super) fn invoke_regs(&mut self, regs: Vec<Reg>, span: Span) -> Result<Reg> {
        let ty = self.regs[regs[0]];
        let Some(Kind::Closure { inputs, result, .. }) = self.types.descriptor(ty).map(|d| &d.kind)
        else {
            return Err(mismatch(span));
        };
        if self.pure {
            return Err(pure::violation(span));
        }
        if inputs.len() != regs.len() - 1 {
            return Err(arity(span));
        }
        for (&reg, &input) in regs[1..].iter().zip(inputs) {
            self.require(reg, Annotation::plain(input), span)?;
        }
        let id = self.closures.dispatcher(ty, span)?.id;
        let out = self.reg(*result, span)?;
        self.emit(Op::Call(out, id, regs.into()), span);
        Ok(out)
    }
}
