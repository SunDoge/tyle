//! Iterators are statically lowered to a loop. No iterator object or
//! intermediate collection exists at runtime.
use super::*;

pub(super) fn invalid(s: Span) -> Diagnostic {
    diag("E226", "invalid iterator source, adapter or binding", s)
}
#[derive(Clone, Copy)]
pub(super) enum Consumer<'b, 'a> {
    For(Option<Token<'a>>, &'b [Token<'a>], &'b [Stmt<'a>]),
    Sum(Option<Annotation>),
    Collect,
    Predicate(&'a str, &'b Expr<'a>),
    Fold(&'b Expr<'a>, &'b Expr<'a>, Option<Annotation>),
}
enum Adapter<'b, 'a> {
    Apply(&'b Expr<'a>, bool, Span, Option<Reg>),
    Count {
        take: bool,
        remaining: Reg,
        zero: Reg,
        step: Reg,
    },
}
impl<'a> Builder<'a> {
    fn snapshot(&mut self, r: Reg, s: Span) -> Result<Reg> {
        let copy = self.reg(self.regs[r], s)?;
        self.emit(Op::Move(copy, r), s);
        Ok(copy)
    }
    pub(super) fn literal(&mut self, v: Value, s: Span) -> Result<Reg> {
        let r = self.reg(v.ty(), s)?;
        self.emit(Op::Const(r, v), s);
        Ok(r)
    }
    pub(super) fn update(&mut self, d: Reg, op: Bin, r: Reg, s: Span) -> Result<()> {
        let next = self.reg(self.regs[d], s)?;
        self.emit(Op::Binary(next, op, d, r), s);
        self.emit(Op::Move(d, next), s);
        Ok(())
    }

    // Materialize escaping callbacks in the preheader, including for empty ranges.
    pub(super) fn prepare_callback(&mut self, e: &Expr<'a>, hint: &[Type]) -> Result<Option<Reg>> {
        let reg = match &e.kind {
            Expression::Closure(c) => self.close(c, hint, None, e.span)?,
            Expression::Name(n) if self.lookup(n).is_some() => {
                let r = self.lookup(n).unwrap().reg;
                self.snapshot(r, e.span)?
            }
            _ => return Ok(None),
        };
        Ok(Some(reg))
    }

    pub(super) fn apply(
        &mut self,
        callback: &Expr<'a>,
        saved: Option<Reg>,
        inputs: &[Reg],
        expected: Option<Annotation>,
    ) -> Result<Reg> {
        let span = callback.span;
        if let Some(f) = saved {
            let mut regs = vec![f];
            regs.extend_from_slice(inputs);
            let out = self.invoke_regs(regs, span)?;
            if let Some(t) = expected {
                self.require(out, t, span)?;
            }
            return Ok(out);
        }
        match &callback.kind {
            Expression::Lambda(params, body) => {
                let [
                    Stmt {
                        kind: Statement::Tail(expr),
                        ..
                    },
                ] = body.as_slice()
                else {
                    return Err(invalid(span));
                };
                if inputs.len() != params.len() {
                    return Err(arity(span));
                }
                self.scopes.push(BTreeMap::new());
                for (&param, &reg) in params.iter().zip(inputs) {
                    if param.text != "_" {
                        self.bind(param, reg, false)?;
                    }
                }
                let r = self.contextual(expr, expected)?;
                self.scopes.pop();
                Ok(r)
            }
            Expression::Name(name) if self.lookup(name).is_none() => {
                let Some(&(id, f)) = self.signatures.get(name) else {
                    let sig = self
                        .generics
                        .signatures
                        .get(*name)
                        .ok_or_else(|| unknown(name, span))?;
                    return self.generic_call(
                        name,
                        sig,
                        generic::Arguments::Registers(inputs),
                        expected,
                        span,
                    );
                };
                if f.callback.is_some() {
                    return Err(trailing::missing(span));
                }
                if self.pure && !f.pure {
                    return Err(pure::violation(span));
                }
                if f.params.len() != inputs.len() {
                    return Err(arity(span));
                }
                for ((_, param), &r) in f.params.iter().zip(inputs) {
                    self.require(r, *param, span)?;
                }
                let out = self.reg(f.result.ty, span)?;
                self.known[out] = f.result.exact;
                self.emit(Op::Call(out, id, inputs.into()), span);
                Ok(out)
            }
            _ => Err(invalid(span)),
        }
    }

    pub(super) fn iterate(
        &mut self,
        source: &Expr<'a>,
        consumer: Consumer<'_, 'a>,
        s: Span,
    ) -> Result<Reg> {
        use Expression::*;
        let mut base = source;
        let mut chain = vec![];
        while let Method(input, name, args) = &base.kind {
            if !matches!(
                name.text,
                "iter" | "rev" | "enumerate" | "map" | "filter" | "take" | "skip" | "zip"
            ) {
                break;
            }
            chain.push((*name, args.as_slice()));
            base = input;
        }
        let mut chars = false;
        let mut inclusive = false;
        let mut collection = None;
        let mut custom = None;
        let mut map = false;
        let (lo, hi) = match &base.kind {
            Range(start, end, closed) => {
                inclusive = *closed;
                let (a, b) = self.operands(start, end, None)?;
                if !self.regs[a].is_integer() {
                    return Err(mismatch(start.span));
                }
                (self.snapshot(a, start.span)?, self.snapshot(b, end.span)?)
            }
            _ => {
                // Resolve user-defined chars methods normally, evaluating the receiver once.
                let r = match &base.kind {
                    Method(input, name, args) if name.text == "chars" && args.is_empty() => {
                        let receiver = self.infer(input)?;
                        if self.regs[receiver] == Type::Str {
                            chars = true;
                            receiver
                        } else {
                            self.receiver_method(receiver, *name, args, base.span, None)?
                        }
                    }
                    _ => self.infer(base)?,
                };
                let t = self.regs[r];
                match self.types.descriptor(t).map(|d| &d.kind) {
                    _ if chars || self.types.fixed_array(t).is_some() => {}
                    Some(Kind::Array(_)) => {}
                    Some(Kind::Map(..)) => map = true,
                    _ if t == Type::Bytes => {}
                    _ => {
                        custom = Some(
                            self.generics
                                .interfaces
                                .iterator_item(self.types, t)
                                .ok_or_else(|| invalid(base.span))?,
                        )
                    }
                };
                let src = self.snapshot(r, base.span)?;
                collection = Some(src);
                if custom.is_some() {
                    // The receiver itself is the cursor. No indexed bounds.
                    (src, src)
                } else {
                    let len = self.native(Native::Length, vec![src], base.span)?;
                    (self.literal(Value::I64(0), s)?, len)
                }
            }
        };
        let mut reverse = false;
        let mut enumerate = false;
        let mut calls = vec![];
        let mut item = match collection {
            None => Some(self.regs[lo]),
            Some(_) if chars => Some(Type::U32),
            Some(_) if custom.is_some() => custom,
            Some(src) => match self.types.descriptor(self.regs[src]).map(|d| &d.kind) {
                Some(Kind::Array(t)) => Some(*t),
                _ if let Some((element, _)) = self.types.fixed_array(self.regs[src]) => {
                    Some(element)
                }
                _ if self.regs[src] == Type::Bytes => Some(Type::U8),
                _ => None,
            },
        };
        let mut fold_callback = None;
        let mut zip = None;
        for (index, (method, args)) in chain.into_iter().rev().enumerate() {
            let span = method.span;
            if zip.is_some() {
                return Err(invalid(span));
            }
            match (method.text, args) {
                ("iter", []) if index == 0 && collection.is_some() => {}
                ("rev", []) if custom.is_none() && !enumerate && calls.is_empty() => {
                    reverse = !reverse
                }
                ("enumerate", []) if !map && !enumerate => enumerate = true,
                ("zip", [other]) if !map && !enumerate => {
                    let input = if let Method(src, n, args) = &other.kind
                        && n.text == "iter"
                        && args.is_empty()
                    {
                        src
                    } else {
                        other
                    };
                    let r = self.infer(input)?;
                    if self.regs[r] != Type::Bytes
                        && self.types.fixed_array(self.regs[r]).is_none()
                        && !matches!(
                            self.types.descriptor(self.regs[r]).map(|d| &d.kind),
                            Some(Kind::Array(_))
                        )
                    {
                        return Err(invalid(span));
                    }
                    let src = self.snapshot(r, span)?;
                    let len = self.native(Native::Length, vec![src], span)?;
                    let pos = self.literal(Value::I64(0), span)?;
                    let increment = self.literal(Value::I64(1), span)?;
                    zip = Some((src, len, pos, increment));
                }
                ("skip" | "take", [count]) if !map && !enumerate => {
                    let input = self.check(count, Type::I64)?;
                    let remaining = self.snapshot(input, span)?;
                    let zero = self.literal(Value::I64(0), span)?;
                    let step = self.literal(Value::I64(1), span)?;
                    calls.push(Adapter::Count {
                        take: method.text == "take",
                        remaining,
                        zero,
                        step,
                    });
                }
                ("map" | "filter", [arg]) if !map && !enumerate => {
                    let saved = self.prepare_callback(arg, item.as_slice())?;
                    if method.text == "map" {
                        item =
                            saved.and_then(|r| match &self.types.descriptor(self.regs[r])?.kind {
                                Kind::Closure { result, .. } => Some(*result),
                                _ => None,
                            });
                    }
                    calls.push(Adapter::Apply(arg, method.text == "filter", span, saved));
                }
                _ => return Err(invalid(span)),
            }
        }
        let mut acc = None;
        let mut init = self.code.len();
        match consumer {
            Consumer::For(_, names, _) => {
                if names.len() != 1 + usize::from(map || enumerate || zip.is_some()) {
                    return Err(invalid(s));
                }
            }
            _ if map || enumerate || zip.is_some() => return Err(invalid(s)),
            Consumer::Fold(seed, reducer, expected) => {
                let input = self.contextual(seed, expected)?;
                let total = self.snapshot(input, seed.span)?;
                self.known[total] = expected.and_then(|ty| ty.exact);
                acc = Some(total);
                let mut hint = vec![self.regs[total]];
                hint.extend(item);
                fold_callback = self.prepare_callback(reducer, &hint)?;
            }
            Consumer::Predicate(_, arg) => {
                fold_callback = self.prepare_callback(arg, item.as_slice())?;
                init = self.emit(Op::Jump(0), s);
            }
            Consumer::Collect | Consumer::Sum(_) => {
                // The mapped element type is known after lowering the adapters.
                // Reserve a PC outside the loop for its typed additive identity.
                self.emit(Op::Jump(0), s);
            }
        }
        let ordinal = if enumerate {
            Some(self.literal(Value::I64(0), s)?)
        } else {
            None
        };
        let one = if custom.is_none() {
            Some(self.literal(self.regs[lo].integer(1).ok_or_else(|| mismatch(s))?, s)?)
        } else {
            None
        };
        let cursor = if reverse { hi } else { lo };
        let start = self.code.len();
        let test = self.reg(Type::Bool, s)?;
        let mut exits = vec![];
        if let Some((_, len, pos, _)) = zip {
            self.emit(Op::Binary(test, Bin::Lt, pos, len), s);
            exits.push(self.emit(Op::JumpIfFalse(test, 0), s));
        }
        for adapter in &calls {
            if let Adapter::Count {
                take: true,
                remaining,
                zero,
                ..
            } = *adapter
            {
                self.emit(Op::Binary(test, Bin::Lt, zero, remaining), s);
                exits.push(self.emit(Op::JumpIfFalse(test, 0), s));
            }
        }
        let (branch, mut value) = if let Some(element) = custom {
            let next = self.receiver_method(cursor, Token::new("next", s), &[], s, Some(cursor))?;
            self.emit(Op::Is(test, next, 0), s);
            let branch = self.emit(Op::JumpIfFalse(test, 0), s);
            let value = self.reg(element, s)?;
            self.emit(Op::Read(value, next, 0, 0), s);
            (branch, value)
        } else {
            let branch = if inclusive {
                // hi < lo means empty. Never form hi+1 or lo-1.
                self.emit(Op::Binary(test, Bin::Lt, hi, lo), s);
                let enter = self.emit(Op::JumpIfFalse(test, 0), s);
                let exit = self.emit(Op::Jump(0), s);
                self.patch(enter);
                exit
            } else {
                self.emit(Op::Binary(test, Bin::Lt, lo, hi), s);
                self.emit(Op::JumpIfFalse(test, 0), s)
            };
            if reverse && !inclusive && !chars {
                self.update(cursor, Bin::Sub, one.unwrap(), s)?;
            }
            let value = match collection {
                Some(src) => self.native(
                    if chars {
                        Native::ScalarAt { reverse }
                    } else if map {
                        Native::KeyAt
                    } else {
                        Native::Get
                    },
                    vec![src, cursor],
                    s,
                )?,
                None => cursor,
            };
            (branch, value)
        };
        if chars {
            let width = self.native(Native::ScalarWidth, vec![value], s)?;
            self.update(cursor, if reverse { Bin::Sub } else { Bin::Add }, width, s)?;
        }
        let mut skips = vec![];
        let last_map = calls
            .iter()
            .rposition(|a| matches!(a, Adapter::Apply(_, false, ..)));
        for (index, adapter) in calls.into_iter().enumerate() {
            let (arg, filter, span, saved) = match adapter {
                Adapter::Count {
                    take,
                    remaining,
                    zero,
                    step,
                } => {
                    if take {
                        self.update(remaining, Bin::Sub, step, s)?;
                    } else {
                        self.emit(Op::Binary(test, Bin::Lt, zero, remaining), s);
                        let pass = self.emit(Op::JumpIfFalse(test, 0), s);
                        self.update(remaining, Bin::Sub, step, s)?;
                        skips.push(self.emit(Op::Jump(0), s));
                        self.patch(pass);
                    }
                    continue;
                }
                Adapter::Apply(arg, filter, span, saved) => (arg, filter, span, saved),
            };
            let expected = match consumer {
                _ if filter => Some(Annotation::plain(Type::Bool)),
                Consumer::Sum(t) if Some(index) == last_map => t,
                _ => None,
            };
            let out = self.apply(arg, saved, &[value], expected)?;
            if filter {
                if self.regs[out] != Type::Bool {
                    return Err(mismatch(span));
                }
                skips.push(self.emit(Op::JumpIfFalse(out, 0), span));
            } else {
                value = out;
            }
        }
        let mut edges = LoopEdges::default();
        let collecting = matches!(consumer, Consumer::Collect);
        match consumer {
            Consumer::For(label, names, stmts) => {
                self.enter_loop(label, LoopMode::Control)?;
                self.scopes.push(BTreeMap::new());
                let mut values = vec![value];
                if let Some((src, _, pos, _)) = zip {
                    values.push(self.native(Native::Get, vec![src, pos], s)?);
                }
                if let Some(n) = ordinal {
                    values.insert(0, n);
                }
                if let Some(src) = collection
                    && map
                {
                    values.push(self.native(Native::ValueAt, vec![src, cursor], s)?);
                }
                for (&name, r) in names.iter().zip(values) {
                    if name.text != "_" {
                        self.bind(name, r, false)?;
                    }
                }
                self.statements(stmts)?;
                edges = self.loops.pop().unwrap();
                self.scopes.pop();
            }
            Consumer::Collect => {
                let t = self.specialization("Vec", &[self.regs[value]], s)?;
                let array = self.reg(t, s)?;
                self.code[init].op = Op::Native(array, Native::Array(t), Box::new([]));
                let next = self.native(Native::CollectPush, vec![array, value], s)?;
                self.emit(Op::Move(array, next), s);
                acc = Some(array);
            }
            Consumer::Predicate(method, arg) => {
                let pred = self.apply(
                    arg,
                    fold_callback,
                    &[value],
                    Some(Annotation::plain(Type::Bool)),
                )?;
                self.require(pred, Annotation::plain(Type::Bool), arg.span)?;
                let result = if method == "find" {
                    let ty = self.specialization("Option", &[self.regs[value]], s)?;
                    let out = self.reg(ty, s)?;
                    self.code[init].op = Op::Pack(out, 1, Box::new([]));
                    skips.push(self.emit(Op::JumpIfFalse(pred, 0), s));
                    self.emit(Op::Pack(out, 0, Box::new([value])), s);
                    exits.push(self.emit(Op::Jump(0), s));
                    out
                } else {
                    let out = self.reg(Type::Bool, s)?;
                    self.code[init].op = Op::Const(out, Value::Bool(method == "all"));
                    self.emit(Op::Move(out, pred), s);
                    if method == "all" {
                        exits.push(self.emit(Op::JumpIfFalse(pred, 0), s));
                    } else {
                        skips.push(self.emit(Op::JumpIfFalse(pred, 0), s));
                        exits.push(self.emit(Op::Jump(0), s));
                    }
                    out
                };
                acc = Some(result);
            }
            Consumer::Sum(_) => {
                let zero = self.regs[value]
                    .number_from_bits(0)
                    .ok_or_else(|| mismatch(source.span))?;
                let total = self.reg(zero.ty(), s)?;
                self.code[init].op = Op::Const(total, zero);
                self.update(total, Bin::Add, value, s)?;
                acc = Some(total);
            }
            Consumer::Fold(_, reducer, _) => {
                let total = acc.unwrap();
                let next = self.apply(
                    reducer,
                    fold_callback,
                    &[total, value],
                    Some(self.annotation(total)),
                )?;
                self.require(next, self.annotation(total), reducer.span)?;
                self.emit(Op::Move(total, next), s);
            }
        }
        for pc in edges.continues {
            self.patch(pc);
        }
        if let Some((_, _, pos, increment)) = zip {
            self.update(pos, Bin::Add, increment, s)?;
        }
        if let Some(n) = ordinal {
            let increment = if let Some(one) = one
                && self.regs[one] == Type::I64
            {
                one
            } else {
                self.literal(Value::I64(1), s)?
            };
            self.update(n, Bin::Add, increment, s)?;
        }
        for skip in skips {
            self.patch(skip);
        }
        let last = if inclusive {
            self.emit(Op::Binary(test, Bin::Ne, lo, hi), s);
            Some(self.emit(Op::JumpIfFalse(test, 0), s))
        } else {
            None
        };
        if let Some(one) = one
            && !chars
            && (!reverse || inclusive)
        {
            self.update(cursor, if reverse { Bin::Sub } else { Bin::Add }, one, s)?;
        }
        self.emit(Op::Jump(start), s);
        self.patch(branch);
        for exit in exits {
            self.patch(exit);
        }
        for exit in edges.breaks {
            self.patch(exit.jump);
        }
        if let Some(exit) = last {
            self.patch(exit);
        }
        if collecting {
            return self.native(Native::CollectFinish, vec![acc.unwrap()], s);
        }
        Ok(acc.unwrap_or(cursor))
    }
}
