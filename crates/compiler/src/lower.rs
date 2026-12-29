mod arguments;
mod closures;
mod combinators;
mod equality;
mod extensions;
pub(crate) mod generic;
#[cfg(feature = "incremental")]
pub(crate) mod incremental;
pub(crate) mod interfaces;
#[cfg(feature = "incremental")]
pub(crate) use incremental::Session;
#[cfg(not(feature = "incremental"))]
pub(crate) enum Session {}
mod iter;
mod library;
mod loops;
mod validation;
use loops::{LoopEdges, LoopMode};
mod patterns;
mod refs;
mod select;
mod trailing;
mod try_block;
mod typing;
use super::*;
use crate::parse::*;
use std::collections::BTreeMap;

type Signatures<'a> = BTreeMap<&'a str, (usize, &'a Decl<'a>)>;

#[derive(Clone, Copy)]
struct Binding {
    declaration: Span,
    handle: Option<Annotation>,
    reg: Reg,
    mutable: bool,
    constant: Option<usize>,
}
#[derive(Clone, Copy)]
enum Cleanup {
    Defer(Reg),
    Cancel(Reg),
    Scope(Reg),
}
struct Builder<'a> {
    closures: &'a mut closures::State,
    initializer: Option<BTreeMap<&'a str, (usize, Annotation)>>,
    default_depth: usize,
    closure_depth: usize,
    infer_result: bool,
    callback: Option<(&'a Callback<'a>, trailing::Fragment)>,
    inline_depth: usize,
    uses_blocks: bool,
    inline_result: Option<Reg>,
    addressed: Option<&'a AddressUses<'a>>,
    addresses: BTreeMap<Reg, Reg>,
    defers: Vec<Cleanup>,
    loops: Vec<LoopEdges<'a>>,
    tries: Vec<try_block::Boundary>,
    effects: Effects,
    pure: bool,
    stage: bool,
    generics: &'a generic::Generics<'a>,
    signatures: &'a Signatures<'a>,
    validated: &'a std::collections::BTreeSet<Type>,
    namespace: Option<&'a str>,
    types: &'a Registry,
    work: &'a mut usize,
    scopes: Vec<BTreeMap<&'a str, Binding>>,
    result: Type,
    exact_result: Option<Type>,
    known: Vec<Option<Type>>,
    regs: Vec<Type>,
    code: Vec<Instruction>,
}
pub(super) fn import_name(name: &str) -> String {
    match name.rsplit_once('$') {
        Some((owner, method)) => format!("{owner}.{method}"),
        None => name.to_owned(),
    }
}
fn duplicate(t: Token) -> Diagnostic {
    diag("E200", "duplicate declaration", t.span)
}
fn unknown(name: &str, span: Span) -> Diagnostic {
    if let Some(local) = name.strip_prefix(LOCAL_PREFIX) {
        return crate::parse::project::private(span, local);
    }
    Diagnostic {
        code: "E201",
        message: format!("unknown name `{name}`").into(),
        span,
    }
}
fn mismatch(span: Span) -> Diagnostic {
    diag("E202", "type mismatch", span)
}
fn arity(span: Span) -> Diagnostic {
    diag("E203", "wrong argument count", span)
}

pub fn module(
    decls: &[Decl],
    constants: &[Stmt],
    types: &mut Registry,
    stage: bool,
    generics: &generic::Generics,
    work: &mut usize,
    _cache: Option<&mut Session>,
) -> Result<Box<[Function]>> {
    let mut signatures = Signatures::new();
    for (id, f) in decls.iter().enumerate() {
        if signatures.insert(f.name.text, (id, f)).is_some() {
            return Err(duplicate(f.name));
        }
    }
    let validated = validation::check(types, &signatures)?;
    let mut out = vec![];
    let mut graph = vec![];
    let mut closures = closures::State::new(decls.len());
    equality::validate(types, generics)?;
    // Check even unused defaults, each in an empty lexical environment.
    let fields = generics.fields.iter().map(|(&(ty, tag, index), value)| {
        let field = types.descriptor(ty).unwrap().variants()[tag].fields[index].1;
        (Annotation::plain(field), value)
    });
    let methods = generics
        .method_defaults
        .iter()
        .flat_map(|defaults| defaults.values().map(|(ty, v)| (*ty, v)));
    let functions = decls
        .iter()
        .flat_map(|f| f.defaults.iter().map(|(&i, v)| (f.params[i].1, v)));
    for (ty, value) in fields.chain(methods).chain(functions) {
        let mut b = Builder::new(
            &mut closures,
            generics,
            &signatures,
            &validated,
            types,
            work,
        );
        b.annotated(value, ty)?;
    }
    for stmt in constants {
        let Statement::Const(t, hint, expr) = &stmt.kind else {
            unreachable!()
        };
        let mut b = Builder::new(
            &mut closures,
            generics,
            &signatures,
            &validated,
            types,
            work,
        );
        b.namespace = t.text.split_once("::").map(|(m, _)| m);
        let value = b.initialize(*hint, expr, BTreeMap::new())?;
        closures.constants.insert(t.text.into(), value);
    }
    #[cfg(feature = "incremental")]
    let mut reuse = _cache.and_then(|session| session.prepare(decls, types, generics));
    for f in decls {
        #[cfg(feature = "incremental")]
        let saved = if let Some(pass) = reuse.as_mut() {
            if let Some((function, effects)) = pass.lookup(graph.len(), generics, work) {
                graph.push(effects);
                out.push(function);
                continue;
            }
            closures.touched = false;
            generics.locals.as_ref().map(|l| l.take())
        } else {
            None
        };
        let mut b = Builder::new(
            &mut closures,
            generics,
            &signatures,
            &validated,
            types,
            work,
        );
        b.namespace = f.name.text.split_once("::").map(|(m, _)| m);
        b.uses_blocks = f.uses_blocks;
        b.addressed = Some(&f.addressed);
        b.pure = f.pure;
        b.stage = stage;
        b.result = f.result.ty;
        b.exact_result = f.result.exact;
        for &(t, ty) in &f.params {
            let r = b.reg(ty.ty, t.span)?;
            b.known[r] = ty.exact;
            b.bind(t, r, f.mutable_params.binary_search(&r).is_ok())?;
        }
        for (r, (token, _)) in f.params.iter().enumerate() {
            b.promote(*token, r, f.mutable_params.binary_search(&r).is_ok())?;
        }
        for (r, (t, ty)) in f.params.iter().enumerate() {
            if let Some(expected) = ty.exact {
                b.native(Native::Narrow(expected), vec![r], t.span)?;
            }
        }
        if let Some(cb) = &f.callback {
            b.check_binding(cb.name)?;
            if b.lookup(cb.name.text).is_some() {
                return Err(duplicate(cb.name));
            }
            // Check even an unused declaration against its callback signature.
            let result = b.reg(cb.result.ty, cb.name.span)?;
            b.known[result] = cb.result.exact;
            b.callback = Some((
                cb,
                trailing::Fragment {
                    code: vec![],
                    inputs: vec![],
                    result,
                },
            ));
        }
        if f.imported {
            let args = (0..f.params.len()).collect();
            let constructor = if f.suspend {
                Native::Suspend
            } else {
                Native::Host
            };
            // Keep the internal method symbol private to the compiler.
            let import = import_name(f.name.text);
            let native = constructor(import, b.regs[..f.params.len()].into(), f.result.ty);
            let r = b.native(native, args, f.name.span)?;
            if let Some(expected) = f.result.exact {
                b.native(Native::Narrow(expected), vec![r], f.name.span)?;
            }
            b.emit(Op::Return(r), f.name.span);
        } else if !b.statements(&f.body)? {
            if types.name(b.result) == "void" {
                b.return_void(f.name.span)?;
            } else {
                return Err(diag("E204", "missing return", f.name.span));
            }
        }
        let effects = b.effects;
        let function = Function {
            name: f.name.text.into(),
            params: f.params.len(),
            result: f.result.ty,
            regs: b.regs.into(),
            code: b.code.into(),
        };
        #[cfg(feature = "incremental")]
        if let Some(pass) = reuse.as_mut() {
            let locals = saved.map(|prior| generics.locals.as_ref().unwrap().replace(prior));
            if f.extension.is_none() && f.callback.is_none() && !closures.touched {
                pass.record(
                    (graph.len(), f.cache_key.as_ref().unwrap().extent),
                    &function,
                    &effects,
                    locals.as_ref(),
                    *work,
                );
            }
            if let Some(local) = locals {
                local.merge(generics);
            }
        }
        graph.push(effects);
        if f.callback.is_none() {
            out.push(function);
        }
    }
    let skipped = decls.len() - out.len();
    closures.finish(types, &mut out, &mut graph)?;
    check_effects(decls, &graph)?;
    // Non-escaping trailing templates participate in effect checks only.
    if skipped > 0 {
        for f in &mut out {
            for inst in &mut f.code {
                if let Op::Call(_, id, _) | Op::Fork(_, id, _) | Op::Spawn(id, _) = &mut inst.op
                    && *id >= decls.len()
                {
                    *id -= skipped;
                }
            }
        }
    }
    Ok(out.into())
}

impl<'a> Builder<'a> {
    fn new(
        closures: &'a mut closures::State,
        generics: &'a generic::Generics<'a>,
        signatures: &'a Signatures<'a>,
        validated: &'a std::collections::BTreeSet<Type>,
        types: &'a Registry,
        work: &'a mut usize,
    ) -> Self {
        Builder {
            closures,
            initializer: None,
            default_depth: 0,
            closure_depth: 0,
            infer_result: false,
            callback: None,
            inline_depth: 0,
            uses_blocks: true,
            inline_result: None,
            addressed: None,
            addresses: BTreeMap::new(),
            defers: vec![],
            loops: vec![],
            tries: vec![],
            effects: Effects::default(),
            pure: true,
            stage: false,
            generics,
            signatures,
            validated,
            namespace: None,
            types,
            work,
            scopes: vec![BTreeMap::new()],
            result: Type::Bool,
            exact_result: None,
            known: vec![],
            regs: vec![],
            code: vec![],
        }
    }
    fn initialize(
        mut self,
        hint: Option<Annotation>,
        expr: &Expr<'a>,
        locals: BTreeMap<&'a str, (usize, Annotation)>,
    ) -> Result<(usize, Annotation)> {
        self.initializer = Some(locals);
        let r = self.contextual(expr, hint)?;
        let annotation = hint.unwrap_or_else(|| self.annotation(r));
        self.emit(Op::Return(r), expr.span);
        let id = self.closures.push_constant(
            self.regs,
            self.code,
            annotation.ty,
            self.effects,
            expr.span,
        )?;
        Ok((id, annotation))
    }
    fn load_constant(&mut self, (id, ann): (usize, Annotation), s: Span) -> Result<Reg> {
        #[cfg(feature = "incremental")]
        {
            self.closures.touched = true;
        }
        let r = self.reg(ann.ty, s)?;
        self.known[r] = ann.exact;
        self.emit(Op::Call(r, id, Box::new([])), s);
        Ok(r)
    }
    fn local_constant(
        &mut self,
        t: Token<'a>,
        hint: Option<Annotation>,
        expr: &Expr<'a>,
    ) -> Result<()> {
        let mut locals = BTreeMap::new();
        for scope in &self.scopes {
            for (&name, binding) in scope {
                if let Some(id) = binding.constant {
                    locals.insert(name, (id, self.annotation(binding.reg)));
                } else {
                    locals.remove(name);
                }
            }
        }
        let mut b = Builder::new(
            self.closures,
            self.generics,
            self.signatures,
            self.validated,
            self.types,
            self.work,
        );
        b.namespace = self.namespace;
        b.closure_depth = self.closure_depth;
        let value = b.initialize(hint, expr, locals)?;
        let r = self.load_constant(value, t.span)?;
        self.bind(t, r, false)?;
        self.scopes
            .last_mut()
            .unwrap()
            .get_mut(local_name(t.text))
            .unwrap()
            .constant = Some(value.0);
        Ok(())
    }
    fn return_void(&mut self, s: Span) -> Result<()> {
        if self.infer_result && self.inline_result.is_none() {
            self.result = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
            self.infer_result = false;
        }
        if self.types.name(self.result) != "void" {
            return Err(mismatch(s));
        }
        let r = self.void_value(self.result, s)?;
        self.emit(Op::Return(r), s);
        Ok(())
    }
    fn void_value(&mut self, ty: Type, s: Span) -> Result<Reg> {
        let r = self.reg(ty, s)?;
        self.emit(Op::Pack(r, 0, Box::new([])), s);
        Ok(r)
    }
    fn check_binding(&self, t: Token) -> Result<()> {
        if t.text == "_"
            || intrinsic(t.text)
            || t.type_parameter
            || !t.local_only && self.generics.reserved.contains(t.text)
            || self
                .namespace
                .is_some_and(|m| self.generics.reserved.contains(&format!("{m}::{}", t.text)))
            || self.types.lookup(t.text).is_some()
            || !t.local_only && self.signatures.contains_key(t.text)
        {
            return Err(diag(
                "E231",
                "binding hides a type, function or module",
                t.span,
            ));
        }
        Ok(())
    }
    fn init_binding(
        &mut self,
        t: Token<'a>,
        r: Reg,
        mutable: bool,
        init: Op,
        s: Span,
    ) -> Result<()> {
        self.bind(t, r, mutable)?;
        if let Some(index) = &self.generics.locals {
            index
                .borrow_mut()
                .bindings
                .entry(t.span.start)
                .or_insert_with(|| (t.span, t.text.to_owned()));
        }
        self.emit(init, s);
        self.promote(t, r, mutable)
    }
    fn bind(&mut self, t: Token<'a>, reg: Reg, mutable: bool) -> Result<()> {
        self.check_binding(t)?;
        if self
            .scopes
            .last_mut()
            .unwrap()
            .insert(
                local_name(t.text),
                Binding {
                    declaration: t.span,
                    handle: None,
                    reg,
                    mutable,
                    constant: None,
                },
            )
            .is_some()
        {
            return Err(duplicate(t));
        }
        self.record_local(t.span, t.span, reg);
        Ok(())
    }
    // One source position can have several generic instantiations. Do not
    // advertise a concrete type when they disagree.
    fn record_local(&self, usage: Span, declaration: Span, reg: Reg) {
        if let Some(locals) = &self.generics.locals {
            let value = Some((declaration, self.regs[reg]));
            locals
                .borrow_mut()
                .positions
                .entry(usage.start)
                .and_modify(|old| {
                    if *old != value {
                        *old = None
                    }
                })
                .or_insert(value);
        }
    }
    fn lookup(&self, name: &str) -> Option<Binding> {
        let binding = self
            .scopes
            .iter()
            .rev()
            .find_map(|s| s.get(local_name(name)).copied())?;
        // Include uses without a Name expression (e.g. calling a local closure).
        if let Some(index) = &self.generics.locals {
            index.borrow_mut().used.insert(binding.declaration.start);
        }
        Some(binding)
    }
    fn binary_op(&mut self, op: &Infix, mut a: Reg, mut c: Reg, s: Span) -> Result<Reg> {
        use Infix::*;
        let comparison = matches!(op, Gt | Le | Ge | Basic(Bin::Lt | Bin::Eq | Bin::Ne));
        let ty = self.regs[a];
        if matches!(ty, Type::Str | Type::Bytes) && matches!(op, Basic(Bin::Add)) {
            return self.native(Native::Concat, vec![a, c], s);
        }
        if let Basic(bin @ (Bin::Eq | Bin::Ne)) = op
            && self.types.inline(ty)
        {
            return self.derived_eq(a, c, *bin, s);
        }
        if matches!(op, Basic(Bin::Eq | Bin::Ne)) && !self.types.scalar_equality(ty) {
            return Err(equality::not_comparable(self.types, ty, s));
        }
        if (!matches!(op, Basic(Bin::Eq | Bin::Ne)) && !ty.is_numeric())
            || matches!(op, Integer(_)) && !ty.is_integer()
        {
            return Err(Diagnostic {
                code: "E202",
                span: s,
                message: format!(
                    "operator requires {}, found {}",
                    if matches!(op, Integer(_)) {
                        "integer operands"
                    } else {
                        "numeric operands"
                    },
                    self.types.name(ty)
                )
                .into(),
            });
        }
        if matches!(op, Gt | Ge) {
            std::mem::swap(&mut a, &mut c);
        }
        let b = match op {
            Basic(bin) => *bin,
            Gt => Bin::Lt,
            Le | Ge => {
                return self.native(Native::Library(Library::LessEqual), vec![a, c], s);
            }
            Integer(n) => return self.native(Native::Library(*n), vec![a, c], s),
            Logical { .. } => unreachable!(),
        };
        let r = self.reg(if comparison { Type::Bool } else { ty }, s)?;
        self.emit(Op::Binary(r, b, a, c), s);
        Ok(r)
    }
    fn reg(&mut self, ty: Type, span: Span) -> Result<Reg> {
        let id = self.regs.len();
        if id >= MAX_REGS {
            return Err(limit(span));
        }
        self.regs.push(ty);
        self.known.push(None);
        Ok(id)
    }
    fn emit(&mut self, op: Op, span: Span) -> usize {
        match &op {
            Op::Select(..)
            | Op::Yield(_)
            | Op::Exchange(..)
            | Op::Fork(..)
            | Op::Spawn(..)
            | Op::Native(_, Native::Suspend(..) | Native::Start(..) | Native::ScopeBegin, _) => {
                self.effects.direct = Some(span);
                if self.inline_depth > 0 || self.initializer.is_some() {
                    self.effects.forbidden = Some(span);
                }
            }
            Op::Call(_, id, _) => self.effects.calls.push((
                *id,
                span,
                self.inline_depth > 0 || self.initializer.is_some(),
            )),
            _ => {}
        }
        if matches!(op, Op::Return(_)) {
            self.cleanup_since(0, span);
        }
        let op = if let (Op::Return(src), Some(dst)) = (&op, self.inline_result) {
            self.code.push(Instruction {
                op: Op::Move(dst, *src),
                span,
            });
            Op::Jump(usize::MAX)
        } else {
            op
        };
        let pc = self.code.len();
        self.code.push(Instruction { op, span });
        pc
    }
    fn patch(&mut self, pc: usize) {
        let end = self.code.len();
        match &mut self.code[pc].op {
            Op::Jump(p) | Op::JumpIfFalse(_, p) => *p = end,
            _ => unreachable!(),
        }
    }
    fn elaborate(&mut self, e: &Expr<'a>, expected: Option<Annotation>) -> Result<Reg> {
        let r = self.elaborate_inner(e, expected)?;
        e.inferred.set(Some(self.regs[r]));
        Ok(r)
    }
    fn elaborate_inner(&mut self, e: &Expr<'a>, expected: Option<Annotation>) -> Result<Reg> {
        use Expression::*;
        let s = e.span;
        *self.work = self.work.checked_sub(1).ok_or_else(|| limit(s))?;
        let (r, op) = match &e.kind {
            Deref(e) => {
                let r = self.infer(e)?;
                return self.native(Native::RefGet, vec![r], s);
            }
            Address { place, writable } => {
                if let Literal(Value::Type(inner)) = place.kind {
                    let ty =
                        self.specialization(if *writable { "&mut" } else { "&" }, &[inner], s)?;
                    return self.literal(Value::Type(ty), s);
                }
                let handle = self.address(place)?;
                match self.types.descriptor(self.regs[handle]).map(|d| &d.kind) {
                    Some(Kind::MutRef(inner)) if !writable => {
                        let ty = self.specialization("&", &[*inner], s)?;
                        return self.native(Native::RefProject(ty, None), vec![handle], s);
                    }
                    Some(Kind::Ref(_)) if *writable => {
                        return Err(diag("E268", "&mut requires writable storage", s));
                    }
                    _ => return Ok(handle),
                }
            }
            NamedArg(n, _) => {
                return Err(diag(
                    "E247",
                    "argument labels require a declared parameter name",
                    n.span,
                ));
            }
            Loop(label, body) => return self.loop_expr(*label, body, expected, s),
            Closure(expr) => return self.close(expr, &[], expected, s),
            Invoke(source, args) => {
                let f = self.infer(source)?;
                return self.invoke(f, args, s);
            }
            Trailing(name, args, params, body) => {
                if !self
                    .signatures
                    .get(name)
                    .and_then(|(_, f)| f.callback.as_ref())
                    .is_some_and(|cb| cb.trailing)
                {
                    return Err(trailing::missing(s));
                }
                return self.trailing(name, args, params, body, s);
            }
            Method(source, method, args) if method.text == "collect" && args.is_empty() => {
                let element =
                    expected.and_then(|hint| match self.types.descriptor(hint.ty)?.kind {
                        Kind::Array(t) => Some(Annotation::plain(t)),
                        _ => None,
                    });
                return self.iterate(source, iter::Consumer::Collect(element), s);
            }
            Method(source, method, args)
                if matches!(method.text, "any" | "all")
                    || method.text == "find"
                        && (matches!(source.kind, Range(..))
                            || matches!(&source.kind, Method(_,n,_) if matches!(n.text,"iter"|"map"|"filter"|"take"|"skip"|"rev"|"chars"))
                            || args
                                .first()
                                .is_some_and(|a| matches!(a.kind, Lambda(..) | Closure(..)))) =>
            {
                let [arg] = args.as_slice() else {
                    return Err(arity(s));
                };
                return self.iterate(source, iter::Consumer::Predicate(method.text, arg), s);
            }
            Method(source, method, args) if method.text == "sum" && args.is_empty() => {
                return self.iterate(source, iter::Consumer::Sum(expected), s);
            }
            Method(source, method, args) if method.text == "fold" => {
                let [init, reducer] = args.as_slice() else {
                    return Err(arity(s));
                };
                return self.iterate(source, iter::Consumer::Fold(init, reducer, expected), s);
            }
            Method(source, method, args) => return self.method(source, *method, args, expected, s),
            MethodTrailing(block) => {
                return self.trailing_method(
                    &block.receiver,
                    block.method,
                    &block.args,
                    &block.params,
                    &block.body,
                    s,
                );
            }
            Call("implements", args) => return self.implements(args, s),
            Lambda(..) | Range(..) => return Err(iter::invalid(s)),
            Data(t, bytes) => {
                // One long default may be materialized at many call sites.
                *self.work = self
                    .work
                    .checked_sub(bytes.len() / 8)
                    .ok_or_else(|| limit(s))?;
                return self.native(Native::Literal(*t, bytes.clone()), vec![], s);
            }
            Field(x, n) => return self.field(x, *n, s),
            Conditional(cond, yes, no) => return self.conditional(cond, yes, no, expected, s),
            Spread(_) => return Err(mismatch(s)),
            Array(items, count) => return self.array_literal(items, *count, expected, s),
            Tuple(items) => return self.tuple(items, expected, s),
            TryBlock(body, tail) => return self.try_block(body, tail, expected, s),
            Try(x) => return self.propagate(x, s),
            MapLiteral(ty, entries) => {
                let ty = ty
                    .or_else(|| expected.map(|a| a.ty))
                    .ok_or_else(|| diag("E258", "map literal requires a Map<K,V> context", s))?;
                return self.map_literal(ty, entries.iter().map(|(k, v)| (k.as_ref(), v)), s);
            }
            Record(fields, base) => {
                let invalid = || {
                    diag(
                        "E258",
                        "cannot infer .{...}: expected a named struct or Map type; add a type annotation or use Name {...}",
                        s,
                    )
                };
                let ty = expected.ok_or_else(invalid)?.ty;
                if matches!(
                    self.types.descriptor(ty).map(|d| &d.kind),
                    Some(Kind::Map(..))
                ) {
                    let keys = fields
                        .iter()
                        .map(|(n, v)| Expr::map_key(*n, v))
                        .collect::<Result<Vec<_>>>()?;
                    return self.map_literal(
                        ty,
                        keys.iter()
                            .map(Some)
                            .zip(fields.iter().map(|(_, v)| v))
                            .chain(base.as_deref().map(|v| (None, v))),
                        s,
                    );
                }
                let Some(Kind::Struct(desc)) = self.types.descriptor(ty).map(|d| &d.kind) else {
                    return Err(invalid());
                };
                if desc.shape != Shape::Named {
                    return Err(invalid());
                }
                return self.pack(
                    ty,
                    Token::new(&desc.name, s),
                    Shape::Named,
                    fields,
                    base.as_deref(),
                    s,
                );
            }
            Update(ty, v, fields, base) => {
                return self.pack(*ty, *v, Shape::Named, fields, Some(base), s);
            }
            Construct(Some(ty), v, shape, fields, false) => {
                return self.pack(*ty, *v, *shape, fields, None, s);
            }
            Construct(None, v, shape, fields, false) => {
                let ty = expected
                    .map(|a| a.ty)
                    .filter(|&ty| {
                        matches!(
                            self.types.descriptor(ty).map(|d| &d.kind),
                            Some(Kind::Enum(_))
                        )
                    })
                    .ok_or_else(|| Diagnostic {
                        code: "E258",
                        span: v.span,
                        message: format!(
                            "cannot infer enum for .{}; provide an enum annotation or use Enum::{}",
                            v.text, v.text
                        )
                        .into(),
                    })?;
                return self.pack(ty, *v, *shape, fields, None, s);
            }
            Construct(..) => return Err(diag("E215", "pattern outside match", s)),
            Scope(body) => {
                if let Some(r) = self.task_scope(body, expected, s)? {
                    return Ok(r);
                }
                let hint =
                    expected.ok_or_else(|| diag("E259", "scope has no value-producing path", s))?;
                return self.reg(hint.ty, s);
            }
            Select(arms) => {
                if let Some(value) = self.select(arms, expected, s)? {
                    return Ok(value);
                }
                // All arms exited. The enclosing expression is unreachable, but
                // still needs a typed register for structural verification.
                let hint =
                    expected.ok_or_else(|| diag("E259", "select has no value-producing arm", s))?;
                let r = self.reg(hint.ty, s)?;
                self.known[r] = hint.exact;
                return Ok(r);
            }
            Match(subject, arms) => return self.match_expr(subject, arms, expected, s),
            Name(n) => {
                if let Some(hint) = expected
                    && let Some(&(id, f)) = self.signatures.get(n)
                    && self.lookup(n).is_none()
                {
                    return self.function_value(id, f, hint.ty, s);
                }
                if self.lookup(n).is_none()
                    && let Some(&value) = self
                        .initializer
                        .as_ref()
                        .and_then(|names| names.get(local_name(n)))
                        .or_else(|| self.closures.constants.get(*n))
                {
                    return self.load_constant(value, s);
                }
                let binding = self.lookup(n).ok_or_else(|| {
                    if self.closure_depth > 0 {
                        diag(
                            "E240",
                            "unknown closure binding; list outer values in the capture list",
                            s,
                        )
                    } else {
                        unknown(n, s)
                    }
                })?;
                self.record_local(s, binding.declaration, binding.reg);
                if binding.handle.is_some() {
                    return Err(diag("E259", "task handles can only be used in select", s));
                }
                if let Some(&handle) = self.addresses.get(&binding.reg) {
                    return self.native(Native::RefGet, vec![handle], s);
                }
                // Later operands may execute a block that mutates this capture.
                if self.uses_blocks && binding.mutable {
                    let r = self.reg(self.regs[binding.reg], s)?;
                    self.known[r] = self.known[binding.reg];
                    self.emit(Op::Move(r, binding.reg), s);
                    return Ok(r);
                }
                return Ok(binding.reg);
            }
            Number(n) => {
                let v = n.value(expected.map(|t| t.ty), s)?;
                let r = self.reg(v.ty(), s)?;
                (r, Op::Const(r, v))
            }
            Literal(v) => {
                let v = *v;
                let r = self.reg(v.ty(), s)?;
                if let Value::Type(t) = v {
                    self.known[r] = Some(t)
                }
                (r, Op::Const(r, v))
            }
            Neg(x) => {
                let a = self.contextual(x, expected.filter(|t| t.ty.can_negate()))?;
                if !self.regs[a].can_negate() {
                    return Err(mismatch(s));
                }
                let r = self.reg(self.regs[a], s)?;
                (r, Op::Neg(r, a))
            }
            Not(logical, x) => {
                if !logical {
                    let value = self.contextual(x, expected.filter(|t| t.ty.is_integer()))?;
                    return self.native(Native::Library(Library::BitNot), vec![value], s);
                }
                let value = self.check(x, Type::Bool)?;
                let no = self.literal(Value::Bool(false), s)?;
                let r = self.reg(Type::Bool, s)?;
                (r, Op::Binary(r, Bin::Eq, value, no))
            }
            Binary(Infix::Logical { or }, l, h) => {
                let left = self.check(l, Type::Bool)?;
                let out = self.reg(Type::Bool, s)?;
                self.emit(Op::Move(out, left), s);
                let branch = self.emit(Op::JumpIfFalse(left, 0), s);
                let skip = if *or {
                    let done = self.emit(Op::Jump(0), s);
                    self.patch(branch);
                    done
                } else {
                    branch
                };
                let right = self.check(h, Type::Bool)?;
                self.emit(Op::Move(out, right), h.span);
                self.patch(skip);
                return Ok(out);
            }
            Binary(op, l, h) => {
                use Infix::*;
                let comparison = matches!(op, Gt | Le | Ge | Basic(Bin::Lt | Bin::Eq | Bin::Ne));
                let (a, c) = self.operands(l, h, expected.filter(|_| !comparison))?;
                return self.binary_op(op, a, c, s);
            }
            Call(name, args) if name.starts_with("dbg#") => {
                return self.debug_call(&name[4..], args, expected, s);
            }
            Call(name, args) if builtin(name).is_some_and(Type::is_numeric) => {
                let [arg] = args.as_slice() else {
                    return Err(arity(s));
                };
                let a = self.infer(arg)?;
                if !self.regs[a].is_numeric() {
                    return Err(mismatch(s));
                }
                let to = builtin(name).unwrap();
                if self.regs[a] == to {
                    return Ok(a);
                }
                let r = self.reg(to, s)?;
                (r, Op::Convert(r, a))
            }
            Call("type_of", args) => {
                let [arg] = args.as_slice() else {
                    return Err(arity(s));
                };
                let a = self.infer(arg)?;
                let r = self.reg(Type::Type, s)?;
                self.known[r] = Some(self.regs[a]);
                (r, Op::TypeOf(r, a))
            }
            Call(n, args) | EscapingTrailing(n, args) => {
                if matches!(e.kind, EscapingTrailing(..))
                    && !self
                        .signatures
                        .get(n)
                        .is_some_and(|(_, f)| f.escaping_trailing)
                {
                    return Err(trailing::missing(s));
                }
                if let Some(binding) = self.lookup(n) {
                    let callee = self.load_local(binding.reg, s)?;
                    return self.invoke(callee, args, s);
                }
                if self
                    .callback
                    .as_ref()
                    .is_some_and(|(cb, _)| local_name(cb.name.text) == local_name(n))
                {
                    return self.invoke_block(args, s);
                }
                let Some(&(id, f)) = self.signatures.get(n) else {
                    if let Some(sig) = self.generics.signatures.get(*n) {
                        return self.generic_call(
                            n,
                            sig,
                            generic::Arguments::Expressions(args),
                            expected,
                            s,
                        );
                    }
                    if *n == "Ref" {
                        let [arg] = args.as_slice() else {
                            return Err(arity(s));
                        };
                        let hint = expected.and_then(|a| self.types.descriptor(a.ty)).and_then(
                            |d| match d.kind {
                                Kind::Ref(t) | Kind::MutRef(t) => Some(Annotation::plain(t)),
                                _ => None,
                            },
                        );
                        let value = self.contextual(arg, hint)?;
                        let ty = self.specialization("&mut", &[self.regs[value]], s)?;
                        return self.native(Native::RefNew(ty), vec![value], s);
                    }
                    if *n == "ensure" {
                        return self.ensure(args, expected, s);
                    }
                    return self.builtin(n, args, s);
                };
                if let Some(cb) = &f.callback {
                    let invalid = || diag("E228", "expected a final #[noescape] lambda", s);
                    let (last, rest) = args.split_last().ok_or_else(invalid)?;
                    let last = match &last.kind {
                        NamedArg(n, arg) if n.text == cb.name.text => arg.as_ref(),
                        NamedArg(n, _) => {
                            return Err(diag("E246", "expected callback parameter name", n.span));
                        }
                        _ => last,
                    };
                    let Lambda(params, body) = &last.kind else {
                        return Err(invalid());
                    };
                    return self.trailing(n, rest, params, body, s);
                }
                if self.pure && !(f.pure || self.stage && f.imported && *n == "with_field") {
                    return Err(pure::violation(s));
                }
                let inputs =
                    self.call_arguments(args, f, s, matches!(e.kind, EscapingTrailing(..)))?;
                return self.emit_call(id, f.result, inputs.into(), s);
            }
        };
        self.emit(op, s);
        Ok(r)
    }
    fn refinement(&self, cond: &Expr) -> Option<(Reg, Option<Type>, Type)> {
        if let Expression::Binary(Infix::Basic(Bin::Eq), l, r) = &cond.kind {
            match (&l.kind, &r.kind) {
                (Expression::Name(n), Expression::Literal(Value::Type(t)))
                | (Expression::Literal(Value::Type(t)), Expression::Name(n)) => self
                    .lookup(n)
                    .filter(|b| !b.mutable)
                    .map(|b| (b.reg, self.known[b.reg], *t)),
                _ => None,
            }
        } else {
            None
        }
    }
    fn branch_value(
        &mut self,
        body: &[Stmt<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Option<Reg>> {
        self.scopes.push(BTreeMap::new());
        let value = if let Some((
            Stmt {
                kind: Statement::Tail(tail),
                ..
            },
            prefix,
        )) = body.split_last()
        {
            let base = self.defers.len();
            if self.statements_keep(prefix)? {
                return Err(diag("E252", "unreachable branch value", tail.span));
            }
            let value = self.contextual(tail, expected)?;
            self.close_scope(base, tail.span);
            Some(value)
        } else if self.statements(body)? {
            None
        } else if let Some(hint) = expected
            && self.types.name(hint.ty) == "void"
        {
            // A statement-only branch can join a void trailing call.
            Some(self.void_value(hint.ty, s)?)
        } else {
            return Err(diag("E252", "branch must produce a value or exit", s));
        };
        self.scopes.pop();
        Ok(value)
    }
    fn conditional(
        &mut self,
        cond: &Expr<'a>,
        yes: &[Stmt<'a>],
        no: &[Stmt<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        let test = self.check(cond, Type::Bool)?;
        let branch = self.emit(Op::JumpIfFalse(test, 0), cond.span);
        let refined = self.refinement(cond);
        if let Some((r, _, t)) = refined {
            self.known[r] = Some(t)
        }
        let expected = expected.or_else(|| {
            let Statement::Tail(first) = &yes.last()?.kind else {
                return None;
            };
            let Statement::Tail(second) = &no.last()?.kind else {
                return None;
            };
            if first.needs_constructor_hint() {
                second.constructor_type().map(Annotation::plain)
            } else {
                None
            }
        });
        let first = self.branch_value(yes, expected, s)?;
        if let Some((r, old, _)) = refined {
            self.known[r] = old
        }
        let join = if let Some(r) = first {
            let out = self.reg(self.regs[r], s)?;
            self.emit(Op::Move(out, r), s);
            Some((out, self.emit(Op::Jump(0), s)))
        } else {
            None
        };
        self.patch(branch);
        let hint = expected.or_else(|| first.map(|r| Annotation::plain(self.regs[r])));
        let second = self.branch_value(no, hint, s)?;
        if let Some((out, done)) = join {
            if let Some(r) = second {
                self.emit(Op::Move(out, r), s);
            }
            self.patch(done);
            let known = first.and_then(|r| self.known[r]);
            if second.is_none_or(|r| self.known[r] == known) {
                self.known[out] = known;
            }
            Ok(out)
        } else {
            second.ok_or_else(|| diag("E252", "if expression has no reachable value", s))
        }
    }
    fn block(&mut self, body: &[Stmt<'a>]) -> Result<bool> {
        self.scopes.push(BTreeMap::new());
        let returns = self.statements(body)?;
        self.scopes.pop();
        Ok(returns)
    }
    // Each registration provides a private scratch destination for Drain.
    // An exit edge must not change compile-time state for its siblings.
    fn cleanup_since(&mut self, base: usize, span: Span) {
        let mut end = self.defers.len();
        while end > base {
            end -= 1;
            let op = match self.defers[end] {
                Cleanup::Scope(r) => Op::Native(r, Native::ScopeEnd, Box::new([])),
                Cleanup::Cancel(r) => Op::Native(r, Native::Cancel, Box::new([r])),
                Cleanup::Defer(r) => {
                    let last = end;
                    while end > base && matches!(self.defers[end - 1], Cleanup::Defer(_)) {
                        end -= 1;
                    }
                    Op::Native(r, Native::Drain(last - end + 1), Box::new([]))
                }
            };
            self.code.push(Instruction { op, span });
        }
    }
    fn close_scope(&mut self, base: usize, s: Span) {
        self.cleanup_since(base, s);
        self.defers.truncate(base);
    }
    fn statements(&mut self, body: &[Stmt<'a>]) -> Result<bool> {
        let base = self.defers.len();
        let exits = self.statements_keep(body)?;
        if exits {
            self.defers.truncate(base)
        } else if let Some(last) = body.last() {
            self.close_scope(base, last.span);
        }
        Ok(exits)
    }
    fn statements_keep(&mut self, body: &[Stmt<'a>]) -> Result<bool> {
        let mut end = None;
        let mut reported = false;
        for stmt in body {
            if end.is_some()
                && !reported
                && let Some(index) = &self.generics.locals
            {
                index
                    .borrow_mut()
                    .unreachable
                    .insert(stmt.span.start, stmt.span);
                reported = true;
            }
            let s = stmt.span;
            use Statement::*;
            let returns = match &stmt.kind {
                ReturnVoid | Return(_) | Tail(_) | Const(..) if self.initializer.is_some() => {
                    return Err(diag(
                        "E257",
                        "return or nested const in constant initializer",
                        s,
                    ));
                }
                Const(t, hint, expr) => {
                    self.local_constant(*t, *hint, expr)?;
                    false
                }
                ReturnVoid => {
                    self.return_void(s)?;
                    true
                }
                VoidCall(Expr {
                    kind: Expression::Select(arms),
                    ..
                }) => {
                    let void = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
                    self.select(arms, Some(Annotation::plain(void)), s)?
                        .is_none()
                }
                VoidCall(Expr {
                    kind: Expression::Scope(body),
                    ..
                }) => {
                    let unit = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
                    self.task_scope(body, Some(Annotation::plain(unit)), s)?
                        .is_none()
                }
                VoidCall(e) if matches!(e.kind,Expression::Call(n,_) if n.starts_with("dbg#")) => {
                    self.infer(e)?;
                    false
                }
                VoidCall(e) => {
                    let r = self.infer(e)?;
                    if self.types.name(self.regs[r]) != "void"
                        || !matches!(
                            e.kind,
                            Expression::Call(..)
                                | Expression::Method(..)
                                | Expression::MethodTrailing(..)
                                | Expression::Trailing(..)
                                | Expression::Invoke(..)
                                | Expression::EscapingTrailing(..)
                                | Expression::Try(..)
                        )
                    {
                        return Err(diag("E232", "use let _ = ...; to discard a result", s));
                    }
                    false
                }
                Discard(e) => {
                    self.infer(e)?;
                    false
                }
                Block(body) => self.block(body)?,
                Destructure(pattern, source, fallback) => {
                    self.destructure(pattern, source, fallback.as_deref())?;
                    false
                }
                Exchange(mutable, t, ty, request) => {
                    let src = request.as_ref().map(|e| self.infer(e)).transpose()?;
                    let r = self.reg(*ty, s)?;
                    self.init_binding(*t, r, *mutable, Op::Exchange(r, src), s)?;
                    false
                }
                Bind(mutable, t, ty, e) => {
                    let a = self.contextual(e, *ty)?;
                    let r = self.reg(self.regs[a], s)?;
                    self.known[r] = match ty {
                        Some(annotation) => annotation.exact,
                        None if !mutable => self.known[a],
                        _ => None,
                    };
                    self.init_binding(*t, r, *mutable, Op::Move(r, a), s)?;
                    false
                }
                DerefAssign(pointer, op, rhs) => {
                    let handle = self.infer(pointer)?;
                    let Some(Kind::MutRef(ty)) =
                        self.types.descriptor(self.regs[handle]).map(|d| &d.kind)
                    else {
                        return Err(mismatch(pointer.span));
                    };
                    let value = if let Some(op) = op {
                        let before = self.native(Native::RefGet, vec![handle], s)?;
                        let right = self.check(rhs, *ty)?;
                        self.binary_op(op, before, right, s)?
                    } else {
                        self.check(rhs, *ty)?
                    };
                    self.native(Native::RefSet, vec![handle, value], s)?;
                    false
                }
                FieldAssign(base, name, op, rhs) => {
                    self.assign_field(base, *name, *op, rhs, s)?;
                    false
                }
                Assign(t, e) => {
                    let binding = self.lookup(t.text).ok_or_else(|| unknown(t.text, t.span))?;
                    self.record_local(t.span, binding.declaration, binding.reg);
                    if !binding.mutable {
                        return Err(diag(
                            "E206",
                            "immutable binding; use `let mut` for a local or `mut` on a function parameter",
                            t.span,
                        ));
                    }
                    let a = self.annotated(e, self.annotation(binding.reg))?;
                    self.store_local(binding.reg, a, s)?;
                    false
                }
                Defer(expr) => {
                    let invalid = || {
                        diag(
                            "E255",
                            "defer requires a synchronous void import with at most four arguments",
                            s,
                        )
                    };
                    let (f, args, receiver) = if let Expression::Method(source, name, args) =
                        &expr.kind
                    {
                        let r = self.infer(source)?;
                        let key = format!("{}${}", self.types.name(self.regs[r]), name.text);
                        let &(_, f) = self.signatures.get(key.as_str()).ok_or_else(invalid)?;
                        if !f.imported || f.params.first().map(|p| p.1.ty) != Some(self.regs[r]) {
                            return Err(invalid());
                        }
                        (f, args.as_slice(), Some(r))
                    } else {
                        let (f, args) = self.direct_import(expr).ok_or_else(invalid)?;
                        (f, args, None)
                    };
                    if f.suspend
                        || self.types.name(f.result.ty) != "void"
                        || f.params.len() > MAX_DEFER_ARGS
                    {
                        return Err(invalid());
                    }
                    if self.defers.len() >= MAX_DEFERRED {
                        return Err(limit(s));
                    }
                    let inputs = if let Some(r) = receiver {
                        self.method_inputs(
                            r,
                            f.name.text.rsplit_once('$').unwrap().1,
                            args,
                            expr.span,
                        )?
                    } else {
                        self.call_arguments(args, f, expr.span, false)?
                    };
                    let params = f.params.iter().map(|(_, a)| a.ty).collect();
                    let r = self.native(
                        Native::Defer(import_name(f.name.text), params, f.result.ty),
                        inputs,
                        s,
                    )?;
                    self.defers.push(Cleanup::Defer(r));
                    false
                }
                Start(name, hint, expr) => {
                    if self.defers.len() >= MAX_DEFERRED {
                        return Err(limit(s));
                    }
                    if self.pure {
                        return Err(pure::violation(s));
                    }
                    let (r, result) = if self.direct_import(expr).is_some() {
                        let (import, args, result) = self.request(expr)?;
                        let Native::Suspend(n, p, t) = import else {
                            unreachable!()
                        };
                        (self.native(Native::Start(n, p, t), args, s)?, result)
                    } else {
                        let (id, f, inputs) = self.spawn_inputs(expr)?;
                        if f.imported && !f.suspend {
                            return Err(mismatch(s));
                        }
                        let r = self.reg(Type::Bool, s)?;
                        self.emit(Op::Fork(r, id, inputs.into()), s);
                        (r, f.result)
                    };
                    if hint.is_some_and(|ty| ty != result.ty) {
                        return Err(mismatch(s));
                    }
                    self.bind(*name, r, false)?;
                    self.scopes
                        .last_mut()
                        .unwrap()
                        .get_mut(local_name(name.text))
                        .unwrap()
                        .handle = Some(result);
                    self.defers.push(Cleanup::Cancel(r));
                    false
                }
                Spawn(expr) => {
                    let (id, f, inputs) = self.spawn_inputs(expr)?;
                    if self.types.name(f.result.ty) != "void" {
                        return Err(diag(
                            "E236",
                            "spawn without a handle requires a void result",
                            expr.span,
                        ));
                    }
                    self.emit(Op::Spawn(id, inputs.into()), s);
                    false
                }
                Yield(expr) => {
                    let value = expr.as_ref().map(|e| self.infer(e)).transpose()?;
                    self.emit(Op::Yield(value), s);
                    false
                }
                Return(e) | Tail(e) => {
                    let r = if self.infer_result && self.inline_result.is_none() {
                        let r = self.infer(e)?;
                        // A return inside the expression may already have
                        // established this closure's result type.
                        if self.infer_result {
                            self.infer_result = false;
                            self.result = self.regs[r];
                            r
                        } else {
                            self.coerce_interface(r, Annotation::plain(self.result), e.span)?
                        }
                    } else {
                        self.annotated(
                            e,
                            Annotation {
                                ty: self.result,
                                exact: self.exact_result,
                            },
                        )?
                    };
                    self.emit(Op::Return(r), s);
                    true
                }
                Break(target, value) => {
                    self.break_loop(*target, value.as_ref(), s)?;
                    true
                }
                Continue(target) => {
                    let i = self.loop_index(*target, s)?;
                    self.cleanup_since(self.loops[i].cleanup_base, s);
                    let pc = self.emit(Op::Jump(0), s);
                    self.loops[i].continues.push(pc);
                    true
                }
                For(label, names, source, body) => {
                    self.iterate(source, iter::Consumer::For(*label, names, body), s)?;
                    false
                }
                Loop(label, condition, body) => {
                    let mode = if condition.is_some() {
                        LoopMode::Control
                    } else {
                        LoopMode::Statement
                    };
                    let edges = self.lower_loop(*label, condition.as_ref(), body, mode, s)?;
                    condition.is_none() && edges.breaks.is_empty()
                }
                If(cond, body, alt) => {
                    let c = self.check(cond, Type::Bool)?;
                    let branch = self.emit(Op::JumpIfFalse(c, 0), cond.span);
                    let refined = self.refinement(cond);
                    if let Some((r, _, t)) = refined {
                        self.known[r] = Some(t)
                    }
                    let yes = self.block(body)?;
                    if let Some((r, old, _)) = refined {
                        self.known[r] = old
                    }
                    let skip = (!yes && !alt.is_empty()).then(|| self.emit(Op::Jump(0), s));
                    self.patch(branch);
                    let no = self.block(alt)?;
                    if let Some(pc) = skip {
                        self.patch(pc)
                    }
                    yes && no
                }
            };
            if returns && end.is_none() {
                end = Some(self.code.len())
            }
        }
        // Type-check unreachable statements, but discard their open exits.
        if let Some(pc) = end {
            self.code.truncate(pc);
            if let Some(boundary) = self.tries.last_mut() {
                while boundary.exits.last().is_some_and(|&i| i >= pc) {
                    boundary.exits.pop();
                }
            }
            for edges in &mut self.loops {
                // Edges are ordered. Discard only jumps in the truncated suffix.
                while edges.breaks.last().is_some_and(|exit| exit.jump >= pc) {
                    edges.breaks.pop();
                }
                while edges.continues.last().is_some_and(|&i| i >= pc) {
                    edges.continues.pop();
                }
            }
        }
        Ok(end.is_some())
    }
}

// Record edges even for an unused trailing callback. A reverse worklist
// propagates suspension through recursion and all possible dispatch targets.
#[derive(Default, Clone)]
struct Effects {
    direct: Option<Span>,
    forbidden: Option<Span>,
    calls: Vec<(usize, Span, bool)>,
}
fn check_effects(decls: &[Decl], graph: &[Effects]) -> Result<()> {
    let mut callers = vec![vec![]; graph.len()];
    let mut cause = vec![None; graph.len()];
    let mut queue = vec![];
    let violation = |s| {
        diag(
            "E234",
            "suspension or task creation in a non-suspending context",
            s,
        )
    };
    for (id, e) in graph.iter().enumerate() {
        if let Some(s) = e.forbidden {
            return Err(violation(s));
        }
        if e.direct.is_some() {
            cause[id] = e.direct;
            queue.push(id);
        }
        for &(to, span, restricted) in &e.calls {
            callers[to].push((id, span, restricted));
        }
    }
    while let Some(to) = queue.pop() {
        for &(id, s, restricted) in &callers[to] {
            if restricted {
                return Err(violation(s));
            }
            if cause[id].is_none() {
                cause[id] = Some(s);
                queue.push(id);
            }
        }
    }
    for (d, s) in decls.iter().zip(cause) {
        if let Some(span) = s
            && (d.no_suspend || d.pure || d.callback.is_some())
        {
            return Err(violation(span));
        }
    }
    Ok(())
}
