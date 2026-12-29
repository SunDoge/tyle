use super::*;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    Tag(usize),
    Int(i128),
    Bool(bool),
}
#[derive(Clone)]
enum Pat {
    Any,
    Node(Head, Rc<[Pat]>),
}
type Row = Vec<Pat>;

fn spend(work: &mut usize, n: usize, s: Span) -> Result<()> {
    *work = work
        .checked_sub(n)
        .ok_or_else(|| diag("E214", "pattern analysis budget exceeded", s))?;
    Ok(())
}

// Specialize both the candidate and the preceding unguarded matrix.
// A successful recursion returns a witness in the original column order.
fn useful(
    types: &Registry,
    rows: &[Row],
    query: &[Pat],
    cols: &[Type],
    work: &mut usize,
    s: Span,
    depth: usize,
) -> Result<Option<Vec<String>>> {
    if depth > 96 {
        return Err(limit(s));
    }
    spend(work, (rows.len() + 1) * (cols.len() + 1), s)?;
    if query.is_empty() {
        return Ok(rows.is_empty().then(Vec::new));
    }
    if rows
        .iter()
        .any(|row| row.iter().all(|p| matches!(p, Pat::Any)))
    {
        return Ok(None);
    }
    let ty = cols[0];
    let heads = match &query[0] {
        Pat::Node(h, _) => vec![*h],
        Pat::Any if ty == Type::Bool => vec![Head::Bool(false), Head::Bool(true)],
        Pat::Any if types.inline(ty) => (0..types.descriptor(ty).unwrap().variants().len())
            .map(Head::Tag)
            .collect(),
        Pat::Any => {
            let present = rows
                .iter()
                .filter_map(|r| match r[0] {
                    Pat::Node(Head::Int(n), _) => Some(n),
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>();
            let (min, max) = ty.integer_bounds().unwrap_or((0, i128::MAX));
            let missing = (0..=max).chain(min..0).find(|i| !present.contains(i));
            if let Some(n) = missing {
                vec![Head::Int(n)]
            } else {
                present.into_iter().map(Head::Int).collect()
            }
        }
    };
    for head in heads {
        let variant = if let Head::Tag(tag) = head {
            types.variant(ty, tag)
        } else {
            None
        };
        let n = variant.map_or(0, |v| v.fields.len());
        spend(work, (rows.len() + 1) * (cols.len() + n + 1), s)?;
        let specialize = |r: &[Pat]| -> Option<Row> {
            let mut row = match &r[0] {
                Pat::Any => vec![Pat::Any; n],
                Pat::Node(h, args) if *h == head => args.to_vec(),
                _ => return None,
            };
            row.extend_from_slice(&r[1..]);
            Some(row)
        };
        let matrix: Vec<_> = rows.iter().filter_map(|row| specialize(row)).collect();
        let mut next = vec![];
        if let Some(v) = variant {
            next.extend(v.fields.iter().map(|(_, t)| *t))
        }
        next.extend_from_slice(&cols[1..]);
        if let Some(mut witness) = useful(
            types,
            &matrix,
            &specialize(query).unwrap(),
            &next,
            work,
            s,
            depth + 1,
        )? {
            let args = witness.drain(..n).collect::<Vec<_>>();
            let text = match head {
                Head::Int(i) if ty.is_integer() => i.to_string(),
                Head::Int(_) => "_".into(),
                Head::Bool(b) => b.to_string(),
                Head::Tag(_) => {
                    let v = variant.unwrap();
                    let mut name = format!("{}::{}", types.name(ty), v.name);
                    match v.shape {
                        Shape::Unit => {}
                        Shape::Tuple => name.push_str(&format!("({})", args.join(", "))),
                        Shape::Named => name.push_str(&format!(
                            " {{ {} }}",
                            v.fields
                                .iter()
                                .zip(args)
                                .map(|((key, _), val)| format!("{key}: {val}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )),
                    }
                    name
                }
            };
            witness.insert(0, text);
            return Ok(Some(witness));
        }
    }
    Ok(None)
}

impl<'a> Builder<'a> {
    fn fields(
        &self,
        ty: Type,
        v: Token,
        shape: Shape,
        fields: &Fields,
        rest: bool,
    ) -> Result<usize> {
        let invalid = || Diagnostic {
            code: "E211",
            span: v.span,
            message: format!("invalid payload for {}::{}", self.types.name(ty), v.text).into(),
        };
        let (tag, desc) = self
            .types
            .descriptor(ty)
            .ok_or_else(invalid)?
            .variants()
            .iter()
            .enumerate()
            .find(|(_, d)| d.name == v.text)
            .ok_or_else(|| Diagnostic {
                code: "E211",
                span: v.span,
                message: format!("{} has no variant `{}`", self.types.name(ty), v.text).into(),
            })?;
        if shape != desc.shape
            || (rest && shape != Shape::Named)
            || (!rest && fields.len() != desc.fields.len())
            || fields.len() > desc.fields.len()
        {
            return Err(Diagnostic {
                code: "E211",
                span: v.span,
                message: format!(
                    "{}::{} expects {:?} payload with {} fields, found {:?} with {}",
                    self.types.name(ty),
                    v.text,
                    desc.shape,
                    desc.fields.len(),
                    shape,
                    fields.len()
                )
                .into(),
            });
        }
        Ok(tag)
    }
    pub(super) fn pack(
        &mut self,
        ty: Type,
        v: Token,
        shape: Shape,
        fields: &Fields<'a>,
        base: Option<&Expr<'a>>,
        s: Span,
    ) -> Result<Reg> {
        let tag = self.fields(ty, v, shape, fields, shape == Shape::Named)?;
        let layout = &self.types.variant(ty, tag).unwrap().fields;
        let defaults = &self.generics.fields;
        let regs = self.bind_inputs(
            fields.iter().map(|(n, e)| (*n, e)),
            layout.len(),
            |i| arguments::Formal {
                name: &layout[i].0,
                annotation: Annotation::plain(layout[i].1),
                default: defaults.get(&(ty, tag, i)),
            },
            arguments::Site::Fields,
            base.map(|expr| (ty, expr)),
            v.span,
        )?;
        let r = self.reg(ty, s)?;
        self.emit(Op::Pack(r, tag, regs.into()), s);
        Ok(r)
    }
    pub(super) fn map_literal<'e>(
        &mut self,
        ty: Type,
        entries: impl Iterator<Item = (Option<&'e Expr<'a>>, &'e Expr<'a>)>,
        s: Span,
    ) -> Result<Reg>
    where
        'a: 'e,
    {
        let Some(Kind::Map(k, v)) = self.types.descriptor(ty).map(|d| &d.kind) else {
            return Err(mismatch(s));
        };
        let mut numbers = std::collections::BTreeSet::new();
        let mut data = std::collections::BTreeSet::new();
        let mut regs = Vec::new();
        let mut chunks = Vec::new();
        for (key, value) in entries {
            let Some(key) = key else {
                if !regs.is_empty() {
                    chunks.push(self.native(Native::Map(ty), std::mem::take(&mut regs), s)?);
                }
                chunks.push(self.check(value, ty)?);
                continue;
            };
            let r = self.check(key, *k)?;
            let duplicate = match &key.kind {
                Expression::Number(n) => {
                    !numbers.insert(n.value(Some(*k), key.span)?.number_bits())
                }
                Expression::Literal(Value::Bool(b)) => !numbers.insert(Some(u64::from(*b))),
                Expression::Data(_, bytes) => !data.insert(bytes.as_ref()),
                _ => false,
            };
            if duplicate {
                return Err(diag("E271", "duplicate map key", key.span));
            }
            regs.push(r);
            regs.push(self.check(value, *v)?);
        }
        self.finish_spread(Native::Map(ty), chunks, regs, s)
    }
    fn finish_spread(
        &mut self,
        ctor: Native,
        mut chunks: Vec<Reg>,
        regs: Vec<Reg>,
        s: Span,
    ) -> Result<Reg> {
        if chunks.is_empty() {
            return self.native(ctor, regs, s);
        }
        if !regs.is_empty() {
            chunks.push(self.native(ctor, regs, s)?);
        }
        if chunks.len() == 1 {
            return Ok(chunks[0]);
        }
        self.native(Native::Library(Library::Merge), chunks, s)
    }

    pub(super) fn array_literal(
        &mut self,
        items: &[Expr<'a>],
        repeat: Option<Token>,
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        let n = repeat
            .map(|size| generic::array_length(&size, &self.generics.lengths))
            .transpose()?
            .unwrap_or(items.len());
        let vector = expected.and_then(|a| match self.types.descriptor(a.ty)?.kind {
            Kind::Array(t) => Some((a.ty, t)),
            _ => None,
        });
        let fixed = expected.and_then(|a| self.types.fixed_array(a.ty));
        if fixed.is_some_and(|(_, len)| len != n) {
            return Err(diag(
                "E261",
                "invalid fixed array length or initializer count",
                s,
            ));
        }
        let mut elem = vector.map(|(_, t)| t).or_else(|| fixed.map(|(t, _)| t));
        if elem.is_none() && items.first().is_some_and(Expr::needs_constructor_hint) {
            elem = items.iter().find_map(Expr::constructor_type);
        }
        let mut regs = Vec::with_capacity(n);
        let mut chunks = Vec::new();
        for item in items {
            if let Expression::Spread(value) = &item.kind {
                if repeat.is_some() || fixed.is_some() {
                    return Err(diag("E261", "spread requires a Vec literal", item.span));
                }
                let r = if let Some(element) = elem {
                    let t = self.specialization("Vec", &[element], s)?;
                    if !regs.is_empty() {
                        chunks.push(self.native(Native::Array(t), std::mem::take(&mut regs), s)?);
                    }
                    self.check(value, t)?
                } else {
                    self.infer(value)?
                };
                let Some(Kind::Array(t)) = self.types.descriptor(self.regs[r]).map(|d| &d.kind)
                else {
                    return Err(mismatch(item.span));
                };
                elem = Some(*t);
                chunks.push(r);
                continue;
            }
            let r = self.contextual(item, elem.map(Annotation::plain))?;
            elem = Some(self.regs[r]);
            regs.push(r);
        }
        if repeat.is_some() {
            regs.resize(n, regs[0]);
        }
        if let Some((ty, _)) = vector {
            return self.finish_spread(Native::Array(ty), chunks, regs, s);
        }
        let element =
            elem.ok_or_else(|| diag("E261", "empty list requires a Vec<T> context", s))?;
        if fixed.is_none() && repeat.is_none() {
            let ty = self.specialization("Vec", &[element], s)?;
            return self.finish_spread(Native::Array(ty), chunks, regs, s);
        }
        let ty =
            self.specialize_names("Array", vec![self.types.name(element), &n.to_string()], s)?;
        let dst = self.reg(ty, s)?;
        self.emit(Op::Pack(dst, 0, regs.into()), s);
        Ok(dst)
    }
    pub(super) fn tuple(
        &mut self,
        items: &[Expr<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        let fields = expected
            .and_then(|a| self.types.variant(a.ty, 0))
            .filter(|v| v.shape == Shape::Tuple && v.fields.len() == items.len());
        let mut regs = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let hint = fields.map(|v| Annotation::plain(v.fields[i].1));
            regs.push(self.contextual(item, hint)?);
        }
        let types = regs.iter().map(|&r| self.regs[r]).collect::<Vec<_>>();
        let t = self.specialization("Tuple", &types, s)?;
        let out = self.reg(t, s)?;
        self.emit(Op::Pack(out, 0, regs.into()), s);
        Ok(out)
    }
    fn pattern(&mut self, r: Reg, e: &Expr<'a>, miss: &mut Vec<usize>) -> Result<Pat> {
        use Expression::*;
        let ty = self.regs[r];
        let s = e.span;
        let test = self.reg(Type::Bool, s)?;
        let (head, children) = match &e.kind {
            Tuple(items) => {
                let variant = self
                    .types
                    .variant(ty, 0)
                    .filter(|v| {
                        self.types.name(ty).starts_with("Tuple<") && v.fields.len() == items.len()
                    })
                    .ok_or_else(|| mismatch(s))?;
                let mut children = vec![];
                for (i, item) in items.iter().enumerate() {
                    let x = self.reg(variant.fields[i].1, item.span)?;
                    self.emit(Op::Read(x, r, 0, i), item.span);
                    children.push(self.pattern(x, item, miss)?);
                }
                (Head::Tag(0), children)
            }
            Name(n) => {
                if *n != "_" {
                    self.bind(Token::new(n, s), r, false)?
                }
                return Ok(Pat::Any);
            }
            Construct(t, v, shape, args, rest) if t.is_none_or(|explicit| explicit == ty) => {
                if t.is_none()
                    && !matches!(
                        self.types.descriptor(ty).map(|d| &d.kind),
                        Some(Kind::Enum(_))
                    )
                {
                    return Err(diag("E215", "expected enum for inferred variant", v.span));
                }
                let tag = self.fields(ty, *v, *shape, args, *rest)?;
                let layout = &self.types.variant(ty, tag).unwrap().fields;
                let order = arguments::plan(
                    args.iter().map(|(n, e)| (*n, e)),
                    layout.iter().map(|(name, _)| name.as_str()),
                    arguments::Site::Fields,
                    v.span,
                )?;
                self.emit(Op::Is(test, r, tag), s);
                miss.push(self.emit(Op::JumpIfFalse(test, 0), s));
                // Keep the full matrix width. Omitted fields need no runtime reads.
                let mut children =
                    vec![Pat::Any; self.types.variant(ty, tag).unwrap().fields.len()];
                for (i, arg) in order {
                    let field = self.reg(layout[i].1, arg.span)?;
                    self.emit(Op::Read(field, r, tag, i), arg.span);
                    children[i] = self.pattern(field, arg, miss)?;
                }
                (Head::Tag(tag), children)
            }
            _ => {
                let (head, value) = match &e.kind {
                    Literal(Value::Bool(b)) => (Head::Bool(*b), Value::Bool(*b)),
                    Number(n) if ty.is_integer() => {
                        let v = n.value(Some(ty), s)?;
                        (Head::Int(v.as_integer().ok_or_else(|| mismatch(s))?), v)
                    }
                    _ => return Err(diag("E215", "invalid pattern", s)),
                };
                if value.ty() != ty {
                    return Err(mismatch(s));
                }
                let c = self.reg(ty, s)?;
                self.emit(Op::Const(c, value), s);
                self.emit(Op::Binary(test, Bin::Eq, r, c), s);
                miss.push(self.emit(Op::JumpIfFalse(test, 0), s));
                (head, vec![])
            }
        };
        Ok(Pat::Node(head, children.into()))
    }
    pub(super) fn destructure(
        &mut self,
        pattern: &Expr<'a>,
        source: &Expr<'a>,
        fallback: Option<&[Stmt<'a>]>,
    ) -> Result<()> {
        let s = pattern.span;
        let mut value = self.infer(source)?;
        // Parenthesized single bindings still snapshot a mutable local.
        if matches!(pattern.kind, Expression::Name(_)) {
            let copy = self.reg(self.regs[value], s)?;
            self.emit(Op::Move(copy, value), s);
            self.known[copy] = self.known[value];
            value = copy;
        }
        self.scopes.push(BTreeMap::new());
        let mut miss = vec![];
        let row = vec![self.pattern(value, pattern, &mut miss)?];
        let bindings = self.scopes.pop().unwrap();
        let refutable = useful(
            self.types,
            &[row],
            &[Pat::Any],
            &[self.regs[value]],
            self.work,
            s,
            0,
        )?
        .is_some();
        if refutable != fallback.is_some() {
            return Err(diag(
                "E253",
                if refutable {
                    "refutable binding requires else"
                } else {
                    "unreachable else after irrefutable binding"
                },
                s,
            ));
        }
        if !miss.is_empty() {
            let success = self.emit(Op::Jump(0), s);
            for pc in miss {
                self.patch(pc);
            }
            if let Some(body) = fallback {
                if !self.block(body)? {
                    return Err(diag("E253", "let else must exit the current path", s));
                }
            } else {
                self.emit(Op::InvalidVariant, s);
            }
            self.patch(success);
        }
        for (name, binding) in bindings {
            self.bind(Token::new(name, s), binding.reg, false)?;
        }
        Ok(())
    }
    pub(super) fn match_expr(
        &mut self,
        subject: &Expr<'a>,
        arms: &[Arm<'a>],
        expected: Option<Annotation>,
        span: Span,
    ) -> Result<Reg> {
        let r = self.infer(subject)?;
        let ty = self.regs[r];
        let mut matrix = vec![];
        let mut exits = vec![];
        let mut dest = None;
        for arm in arms {
            let s = arm.pattern.span;
            self.scopes.push(BTreeMap::new());
            let mut miss = vec![];
            let row = vec![self.pattern(r, &arm.pattern, &mut miss)?];
            if useful(self.types, &matrix, &row, &[ty], self.work, s, 0)?.is_none() {
                return Err(diag("E212", "unreachable pattern", s));
            }
            if let Some(guard) = &arm.guard {
                let g = self.check(guard, Type::Bool)?;
                miss.push(self.emit(Op::JumpIfFalse(g, 0), guard.span));
            } else {
                matrix.push(row)
            }
            let value = self.contextual(&arm.result, expected)?;
            let target = if let Some(d) = dest {
                self.require(value, Annotation::plain(self.regs[d]), arm.result.span)?;
                if self.known[d] != self.known[value] {
                    self.known[d] = None;
                }
                d
            } else {
                let d = self.reg(self.regs[value], span)?;
                self.known[d] = self.known[value];
                dest = Some(d);
                d
            };
            self.emit(Op::Move(target, value), arm.result.span);
            exits.push(self.emit(Op::Jump(0), s));
            for pc in miss {
                self.patch(pc)
            }
            self.scopes.pop();
        }
        if let Some(w) = useful(self.types, &matrix, &[Pat::Any], &[ty], self.work, span, 0)? {
            return Err(Diagnostic {
                code: "E213",
                message: format!("non-exhaustive match, missing {}", w[0]).into(),
                span,
            });
        }
        self.emit(Op::InvalidVariant, span);
        for pc in exits {
            self.patch(pc)
        }
        dest.ok_or_else(|| mismatch(span))
    }
}
