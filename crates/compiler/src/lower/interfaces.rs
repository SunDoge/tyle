//! Closed-module structural interfaces. Only concrete receivers get payload
//! tags. Interface-to-interface conversions preserve the concrete receiver.
use super::*;
use std::collections::BTreeSet;
use std::rc::Rc;

#[derive(PartialEq, Eq)]
struct Method {
    default_id: Option<usize>,
    no_suspend: bool,
    reference: Option<Type>,
    inputs: Vec<Annotation>,
    labels: Vec<String>,
    result: Annotation,
}
impl Method {
    fn accepts(&self, other: &Self) -> bool {
        (!self.no_suspend || other.no_suspend)
            && self.inputs == other.inputs
            && self.result == other.result
    }
}
type Methods = BTreeMap<String, Rc<Method>>;
#[derive(Default)]
pub(crate) struct Interfaces {
    pub receivers: BTreeMap<Type, Span>,
    methods: BTreeMap<Type, Methods>,
    parents: BTreeMap<Type, (Vec<Type>, Span)>,
    resolved: BTreeSet<Type>,
    members: BTreeSet<(Type, Type)>,
}
fn error(span: Span, msg: &'static str) -> Diagnostic {
    diag("E235", msg, span)
}

impl Interfaces {
    pub fn declare(&mut self, t: Type, parents: Vec<Type>, s: Span) -> Result<()> {
        if self.parents.insert(t, (parents, s)).is_some() {
            return Err(error(s, "duplicate interface"));
        }
        self.methods.entry(t).or_default();
        Ok(())
    }
    pub fn method(
        &mut self,
        t: Type,
        requirement: bool,
        n: Token,
        params: &[(Token, Annotation)],
        result: Annotation,
        (no_suspend, default_id): (bool, Option<usize>),
    ) -> Result<()> {
        if n.text.len() > 256 {
            return Err(limit(n.span));
        }
        if matches!(n.text, "sum" | "fold") {
            return Err(error(n.span, "reserved iterator method"));
        }
        let mut names = BTreeSet::new();
        if params.iter().any(|(p, _)| !names.insert(p.text)) {
            return Err(error(n.span, "duplicate method parameter"));
        }
        if !requirement && self.parents.contains_key(&t) {
            return Err(error(n.span, "expected concrete receiver"));
        }
        let (reference, args) = if requirement {
            (None, params)
        } else {
            let ((_, receiver), args) = params
                .split_first()
                .ok_or_else(|| error(n.span, "missing receiver"))?;
            ((receiver.ty != t).then_some(receiver.ty), args)
        };
        let sig = Method {
            reference,
            default_id,
            no_suspend,
            labels: args.iter().map(|p| p.0.text.into()).collect(),
            inputs: args.iter().map(|p| p.1).collect(),
            result,
        };
        if self
            .methods
            .entry(t)
            .or_default()
            .insert(n.text.into(), Rc::new(sig))
            .is_some()
        {
            return Err(error(n.span, "duplicate method"));
        }
        Ok(())
    }
    pub(super) fn takes_ref(&self, t: Type, name: &str) -> bool {
        self.methods
            .get(&t)
            .and_then(|m| m.get(name))
            .is_some_and(|m| m.reference.is_some())
    }
    pub(super) fn iterator_item(&self, types: &Registry, t: Type) -> Option<Type> {
        let receiver = match types.descriptor(t).map(|d| &d.kind) {
            Some(Kind::Ref(inner) | Kind::MutRef(inner)) => *inner,
            _ => t,
        };
        let next = self.methods.get(&receiver)?.get("next")?;
        if !next.inputs.is_empty() {
            return None;
        }
        types.option_element(next.result.ty)
    }
    pub fn matches(&self, actual: Type, target: Type) -> bool {
        self.members.contains(&(actual, target))
    }
    pub fn resolve(&mut self, types: &mut Registry) -> Result<()> {
        if !self.resolved.is_empty() && self.resolved.len() == self.parents.len() {
            return Ok(());
        }
        for (&t, &span) in &self.receivers {
            if !matches!(
                types.descriptor(t).map(|d| &d.kind),
                Some(Kind::Struct(_) | Kind::Enum(_) | Kind::Opaque)
            ) {
                return Err(error(span, "impl requires a struct, enum or opaque type"));
            }
        }
        // A value has only value methods. References can also dispatch T's
        // reference methods, without copying the referent into the interface.
        let mut references = BTreeMap::new();
        for &t in self.receivers.keys() {
            for kind in ["&", "&mut"] {
                if let Some(handle) = types.lookup(&generic::canonical(kind, &[types.name(t)]))
                    && let Some(Kind::Ref(inner) | Kind::MutRef(inner)) =
                        types.descriptor(handle).map(|d| &d.kind)
                    && *inner == t
                {
                    references.entry(t).or_insert_with(Vec::new).push(handle);
                }
            }
        }
        // Bound inherited signature comparisons, including the number of
        // parameters in each method, before building the dispatch layouts.
        let mut work = 1_000_000usize;
        let mut spend = |n, s| {
            work = work.checked_sub(n).ok_or_else(|| limit(s))?;
            Ok::<_, Diagnostic>(())
        };
        while self.resolved.len() < self.parents.len() {
            let before = self.resolved.len();
            for (&t, (bases, s)) in &self.parents {
                if self.resolved.contains(&t) {
                    continue;
                }
                spend(bases.len() + 1, *s)?;
                if !bases.iter().all(|b| self.resolved.contains(b)) {
                    continue;
                }
                for b in bases {
                    spend(self.methods[b].len(), *s)?;
                    for (name, sig) in self.methods[b].clone() {
                        types
                            .inherit_method(t, *b, &name)
                            .map_err(|m| error(*s, m))?;
                        if let Some(old) =
                            self.methods.get_mut(&t).unwrap().insert(name, sig.clone())
                            && old != sig
                        {
                            return Err(error(*s, "conflicting interface methods"));
                        }
                    }
                }
                let required = &self.methods[&t];
                if required.is_empty() {
                    return Err(error(*s, "empty interface"));
                }
                let weight = required.values().map(|m| 1 + m.inputs.len()).sum::<usize>();
                spend(weight * (self.receivers.len() + self.parents.len()), *s)?;
                let mut variants = vec![];
                for &r in self.receivers.keys() {
                    let Some(have) = self.methods.get(&r) else {
                        continue;
                    };

                    let mut needs_ref = false;
                    let mut write = false;
                    if !required.iter().all(|(name, req)| {
                        have.get(name).is_some_and(|method| {
                            needs_ref |= method.reference.is_some();
                            write |= method.reference.is_some_and(|ty| {
                                matches!(
                                    types.descriptor(ty).map(|d| &d.kind),
                                    Some(Kind::MutRef(_))
                                )
                            });
                            req.accepts(method)
                        })
                    }) {
                        continue;
                    }
                    for receiver in (!needs_ref).then_some(r).into_iter().chain(
                        references
                            .get(&r)
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|t| {
                                !write
                                    || matches!(
                                        types.descriptor(*t).map(|d| &d.kind),
                                        Some(Kind::MutRef(_))
                                    )
                            }),
                    ) {
                        self.members.insert((receiver, t));
                        variants.push(Variant {
                            name: types.name(receiver).into(),
                            shape: Shape::Tuple,
                            fields: vec![("0".into(), receiver)],
                        });
                    }
                }
                types
                    .define(t, Kind::Interface(variants))
                    .map_err(|m| error(*s, m))?;
                self.resolved.insert(t);
            }
            if before == self.resolved.len() {
                return Err(error(
                    self.parents
                        .iter()
                        .find(|(t, _)| !self.resolved.contains(t))
                        .unwrap()
                        .1
                        .1,
                    "cyclic or invalid interface composition",
                ));
            }
        }
        for t in self.parents.keys() {
            for r in self.parents.keys() {
                let required = &self.methods[t];
                if required
                    .iter()
                    .all(|(k, v)| self.methods[r].get(k).is_some_and(|m| v.accepts(m)))
                {
                    self.members.insert((*r, *t));
                }
            }
        }
        Ok(())
    }
}

impl<'a> Builder<'a> {
    fn pack_receiver(&mut self, r: Reg, target: Type, s: Span) -> Result<Reg> {
        let tag = self
            .types
            .descriptor(target)
            .unwrap()
            .variants()
            .iter()
            .position(|v| v.fields[0].1 == self.regs[r])
            .ok_or_else(|| mismatch(s))?;
        let out = self.reg(target, s)?;
        self.emit(Op::Pack(out, tag, Box::new([r])), s);
        Ok(out)
    }

    // Test the tag before reading. Evaluate the receiver and every argument
    // once outside the branch chain, even if a method has many implementations.
    fn dispatch(
        &mut self,
        r: Reg,
        result: Annotation,
        s: Span,
        mut body: impl FnMut(&mut Self, Reg) -> Result<Reg>,
    ) -> Result<Reg> {
        let Some(Kind::Interface(cases)) = self.types.descriptor(self.regs[r]).map(|d| &d.kind)
        else {
            return body(self, r);
        };
        let out = self.reg(result.ty, s)?;
        self.known[out] = result.exact;
        let mut ends = vec![];
        // One scratch register keeps preceding failed tests unobservable.
        // The VM can then index this verified chain directly by tag.
        let flag = self.reg(Type::Bool, s)?;
        for (tag, v) in cases.iter().enumerate() {
            self.emit(Op::Is(flag, r, tag), s);
            let next = self.emit(Op::JumpIfFalse(flag, 0), s);
            let inner = self.reg(v.fields[0].1, s)?;
            self.emit(Op::Read(inner, r, tag, 0), s);
            let value = body(self, inner)?;
            self.emit(Op::Move(out, value), s);
            ends.push(self.emit(Op::Jump(0), s));
            self.patch(next);
        }
        self.emit(Op::InvalidVariant, s);
        for pc in ends {
            self.patch(pc);
        }
        Ok(out)
    }
    pub(super) fn coerce_interface(&mut self, r: Reg, target: Annotation, s: Span) -> Result<Reg> {
        if let Some(Kind::MutRef(inner)) = self.types.descriptor(self.regs[r]).map(|d| &d.kind)
            && let Some(Kind::Ref(expected)) = self.types.descriptor(target.ty).map(|d| &d.kind)
            && inner == expected
        {
            return self.native(Native::RefProject(target.ty, None), vec![r], s);
        }
        if self.regs[r] != target.ty && self.generics.interfaces.matches(self.regs[r], target.ty) {
            self.dispatch(r, target, s, |b, x| b.pack_receiver(x, target.ty, s))
        } else {
            self.require(r, target, s)
        }
    }
    pub(super) fn method(
        &mut self,
        source: &Expr<'a>,
        n: Token,
        args: &[Expr<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        if matches!(n.text, "join" | "try_join" | "cancel")
            && let Expression::Name(name) = source.kind
            && let Some(b) = self.lookup(name)
            && let Some(ty) = b.handle
        {
            if !args.is_empty() {
                return Err(arity(s));
            }
            if n.text == "cancel" {
                return self.native(Native::CancelTask, vec![b.reg], s);
            }
            let (op, result) = self.wait_kind(ty, n.text == "try_join", s)?;
            return self.wait_one(op, vec![b.reg], result, s);
        }
        if matches!(source.kind, Expression::Literal(Value::Type(Type::Str)))
            && n.text == "from_utf8"
        {
            let [input] = args else { return Err(arity(s)) };
            let bytes = self.infer(input)?;
            let result = self.result_type(Type::Str, Type::Str, s)?;
            return self.native(Native::FromUtf8(result), vec![bytes], s);
        }
        let (r, target) = self.method_receiver(source, n)?;
        self.receiver_method(r, n, args, s, target, expected)
    }

    fn method_receiver(&mut self, source: &Expr<'a>, n: Token) -> Result<(Reg, Option<Reg>)> {
        if let Some((root, path)) = source.receiver_path()
            && !path.is_empty()
            && let Some(binding) = self.lookup(root)
            && let Some(ty) = self.receiver_type(self.regs[binding.reg], &path)
            && self.generics.interfaces.takes_ref(ty, n.text)
        {
            let handle = self.address(source)?;
            return Ok((handle, None));
        }
        let r = self.infer(source)?;
        let target = if let Expression::Name(name) = source.kind {
            self.lookup(name).filter(|b| b.mutable).map(|b| b.reg)
        } else {
            None
        };
        Ok((r, target))
    }

    fn concrete_inputs(
        &mut self,
        r: Reg,
        owner: Option<Reg>,
        target: Option<Reg>,
        n: Token,
        args: &[Expr<'a>],
        s: Span,
    ) -> Result<(usize, &'a Decl<'a>, Vec<Reg>)> {
        let key = format!("{}${}", self.types.name(self.regs[r]), n.text);
        let &(id, f) = self
            .signatures
            .get(key.as_str())
            .ok_or_else(|| unknown(n.text, n.span))?;
        let receiver = if self.generics.interfaces.takes_ref(self.regs[r], n.text) {
            let ty = self.generics.interfaces.methods[&self.regs[r]][n.text]
                .reference
                .unwrap();
            match owner.or_else(|| target.and_then(|reg| self.addresses.get(&reg).copied())) {
                Some(h) => self.coerce_interface(h, Annotation::plain(ty), s)?,
                None if matches!(
                    self.types.descriptor(ty).map(|d| &d.kind),
                    Some(Kind::Ref(_))
                ) =>
                {
                    self.native(Native::RefNew(ty), vec![r], s)?
                }
                None => return Err(diag("E254", "method requires a writable receiver", n.span)),
            }
        } else {
            r
        };
        let mut inputs = self.method_inputs(r, n.text, args, s)?;
        inputs[0] = receiver;
        Ok((id, f, inputs))
    }

    pub(super) fn spawn_inputs(
        &mut self,
        expr: &Expr<'a>,
    ) -> Result<(usize, &'a Decl<'a>, Vec<Reg>)> {
        let s = expr.span;
        if self.pure {
            return Err(pure::violation(s));
        }
        match &expr.kind {
            Expression::Method(source, n, args) => {
                let (r, target) = self.method_receiver(source, *n)?;
                let (r, owner) = self.deref_receiver(r, s)?;
                let (id, f, inputs) = self.concrete_inputs(r, owner, target, *n, args, s)?;
                if f.callback.is_some() {
                    return Err(mismatch(s));
                }
                Ok((id, f, inputs))
            }
            Expression::Call(name, args) => {
                let &(id, f) = self.signatures.get(name).ok_or_else(|| unknown(name, s))?;
                if f.callback.is_some() || self.lookup(name).is_some() {
                    return Err(mismatch(s));
                }
                Ok((id, f, self.call_arguments(args, f, s, false)?))
            }
            _ => Err(diag(
                "E236",
                "spawn requires a direct function or concrete method call",
                s,
            )),
        }
    }

    pub(super) fn method_inputs(
        &mut self,
        r: Reg,
        name: &str,
        args: &[Expr<'a>],
        s: Span,
    ) -> Result<Vec<Reg>> {
        let sig = self
            .generics
            .interfaces
            .methods
            .get(&self.regs[r])
            .and_then(|m| m.get(name))
            .ok_or_else(|| error(s, "unknown receiver method"))?;
        let defaults = sig.default_id.map(|id| &self.generics.method_defaults[id]);
        let mut inputs = self.bind_inputs(
            arguments::actuals(args),
            sig.inputs.len(),
            |i| arguments::Formal {
                name: &sig.labels[i],
                annotation: sig.inputs[i],
                default: defaults.and_then(|d| d.get(&i)).map(|(_, e)| e),
            },
            arguments::Site::Call { trailing: false },
            None,
            s,
        )?;
        inputs.insert(0, r);
        Ok(inputs)
    }

    pub(super) fn receiver_method(
        &mut self,
        r: Reg,
        n: Token,
        args: &[Expr<'a>],
        s: Span,
        target: Option<Reg>,
        expected: Option<Annotation>,
    ) -> Result<Reg> {
        if matches!(
            self.types.descriptor(self.regs[r]).map(|d| &d.kind),
            Some(Kind::Channel(_))
        ) {
            if n.text == "close" && args.is_empty() {
                return self.native(Native::ChannelClose, vec![r], s);
            }
            let (op, inputs, result) = self.channel_case(r, n.text, args, s)?;
            return self.wait_one(op, inputs, result, s);
        }
        // Ref's own operations take precedence over methods on the payload.
        if self.is_ref(r)
            && let Some(result) = self.library_method(r, n, args, s)?
        {
            return Ok(result);
        }
        let (r, owner) = self.deref_receiver(r, s)?;
        if self.generics.interfaces.takes_ref(self.regs[r], n.text) {
            let (id, f, inputs) = self.concrete_inputs(r, owner, target, n, args, s)?;
            return self.emit_call(id, f.result, inputs.into(), s);
        }
        if let Some(result) = self.explicit_method_block(r, n, args, s)? {
            return Ok(result);
        }
        if let Some(result) = self.combinator(r, n, args, expected, s)? {
            return Ok(result);
        }
        if let Some(result) = self.library_method(r, n, args, s)? {
            return Ok(result);
        }
        let sig = self
            .generics
            .interfaces
            .methods
            .get(&self.regs[r])
            .and_then(|m| m.get(n.text))
            .cloned()
            .ok_or_else(|| error(n.span, "unknown receiver method"))?;
        if self.pure {
            return Err(pure::violation(s));
        }
        if !sig.no_suspend && self.generics.interfaces.parents.contains_key(&self.regs[r]) {
            self.effects.direct = Some(s);
            if self.inline_depth > 0 {
                self.effects.forbidden = Some(s);
            }
        }
        let mut inputs = self.method_inputs(r, n.text, args, s)?;
        self.dispatch(r, sig.result, s, |b, x| {
            *b.work = b.work.checked_sub(inputs.len()).ok_or_else(|| limit(s))?;
            let (owner, receiver) = match b.types.descriptor(b.regs[x]).map(|d| &d.kind) {
                Some(Kind::Ref(inner) | Kind::MutRef(inner)) => {
                    let inner = *inner;
                    let receiver =
                        if let Some(ty) = b.generics.interfaces.methods[&inner][n.text].reference {
                            b.coerce_interface(x, Annotation::plain(ty), s)?
                        } else {
                            b.native(Native::RefGet, vec![x], s)?
                        };
                    (inner, receiver)
                }
                _ => (b.regs[x], x),
            };
            let key = format!("{}${}", b.types.name(owner), n.text);
            let &(id, _) = b
                .signatures
                .get(key.as_str())
                .ok_or_else(|| unknown(n.text, n.span))?;
            inputs[0] = receiver;
            b.emit_call(id, sig.result, inputs.clone().into(), s)
        })
    }

    pub(super) fn implements(&mut self, args: &[Expr<'a>], s: Span) -> Result<Reg> {
        let [actual, target] = args else {
            return Err(arity(s));
        };
        let a = self.check(actual, Type::Type)?;
        let b = self.check(target, Type::Type)?;
        let t = self.known[b]
            .filter(|t| self.generics.interfaces.parents.contains_key(t))
            .ok_or_else(|| error(s, "expected a statically known interface"))?;
        let out = self.reg(Type::Bool, s)?;
        if let Some(x) = self.known[a] {
            self.emit(
                Op::Const(out, Value::Bool(self.generics.interfaces.matches(x, t))),
                s,
            );
            return Ok(out);
        }
        let mut jumps = vec![];
        let key = self.reg(Type::Type, s)?;
        self.emit(Op::Const(out, Value::Bool(false)), s);
        *self.work = self
            .work
            .checked_sub(self.generics.interfaces.members.len())
            .ok_or_else(|| limit(s))?;
        for &(x, i) in &self.generics.interfaces.members {
            if i != t {
                continue;
            }
            self.emit(Op::Const(key, Value::Type(x)), s);
            self.emit(Op::Binary(out, Bin::Eq, a, key), s);
            let next = self.emit(Op::JumpIfFalse(out, 0), s);
            jumps.push(self.emit(Op::Jump(0), s));
            self.patch(next);
        }
        for pc in jumps {
            self.patch(pc);
        }
        Ok(out)
    }
}
