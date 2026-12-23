//! Local unification of a generic call with concrete, canonical types. Only
//! names cross an expansion boundary; every generated body is checked normally.
use super::*;
use std::cell::Cell;

#[derive(Default)]
pub(crate) struct Generics<'a> {
    pub locals: Option<std::cell::RefCell<Locals>>,
    pub fields: BTreeMap<(Type, usize, usize), Expr<'a>>,
    pub method_defaults: Vec<BTreeMap<usize, (Annotation, Expr<'a>)>>,
    pub equality: BTreeMap<Type, Span>,
    pub lengths: BTreeMap<String, usize>,
    pub interfaces: super::interfaces::Interfaces,
    pub reserved: std::collections::BTreeSet<String>,
    pub signatures: BTreeMap<String, Signature>,
    pub pending: Cell<Option<Request>>,
}
pub(crate) struct Request {
    pub name: String,
    pub args: Vec<String>,
    pub span: Span,
}
pub(crate) struct Signature {
    pub vars: Vec<String>,
    pub inputs: Vec<String>,
    pub labels: Vec<String>,
    pub mutable_params: Vec<usize>,
    pub result: String,
}
fn unresolved(span: Span) -> Diagnostic {
    diag(
        "E230",
        "cannot infer generic arguments; supply explicit type arguments",
        span,
    )
}

pub(crate) fn array_length(size: &Token, lengths: &BTreeMap<String, usize>) -> Result<usize> {
    size.text
        .parse()
        .ok()
        .or_else(|| lengths.get(size.text).copied())
        .filter(|n| (1..=256).contains(n))
        .ok_or_else(|| {
            diag(
                "E261",
                "array length must be a literal or named integer constant in 1..=256",
                size.span,
            )
        })
}
pub(crate) fn canonical(name: &str, args: &[&str]) -> String {
    if name == "fn"
        && let Some((result, params)) = args.split_last()
    {
        return format!("fn({})->{result}", params.join(","));
    }
    format!("{name}<{}>", args.join(","))
}

// Split at outer commas only. An arrow never closes a generic argument.
fn parts(s: &str) -> (&str, Vec<&str>) {
    let (head, tail) = if let Some(t) = s.strip_prefix("fn(") {
        ("fn", t)
    } else if let Some(t) = s.strip_prefix('(') {
        ("Tuple", t)
    } else if let Some(pair) = s.split_once('<') {
        pair
    } else {
        return (s, vec![]);
    };
    let mut start = 0;
    let mut fields = vec![];
    let mut depth = 0usize;
    for (i, c) in tail.bytes().enumerate() {
        match c {
            b'<' | b'(' => depth += 1,
            b'>' if i > 0 && tail.as_bytes()[i - 1] == b'-' => {}
            b')' | b'>' if depth == 0 => {
                if start < i {
                    fields.push(&tail[start..i]);
                }
                if let Some(result) = tail[i..].strip_prefix(")->") {
                    fields.push(result);
                }
                return (head, fields);
            }
            b')' | b'>' => depth -= 1,
            b',' if depth == 0 => {
                fields.push(&tail[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    (s, vec![])
}

struct Solution<'a> {
    sig: &'a Signature,
    types: &'a Registry,
    bindings: Vec<Option<String>>,
}
impl Solution<'_> {
    fn unify(&mut self, formal: &str, actual: &str, span: Span) -> Result<()> {
        if let Some(i) = self.sig.vars.iter().position(|v| v == formal) {
            if let Some(prior) = &self.bindings[i] {
                if prior != actual {
                    return Err(Diagnostic {
                        code: "E202",
                        message: format!("expected {prior} for {formal}, found {actual}").into(),
                        span,
                    });
                }
            } else {
                self.bindings[i] = Some(actual.into());
            }
        } else {
            let (a, params) = parts(formal);
            let (b, args) = parts(actual);
            if a == b && params.len() == args.len() {
                for (p, v) in params.into_iter().zip(args) {
                    self.unify(p, v, span)?;
                }
            }
        }
        Ok(())
    }
    fn observe(&mut self, formal: &str, ty: Annotation, span: Span) -> Result<()> {
        if let Some(inner) = formal
            .strip_prefix("Type<")
            .and_then(|s| s.strip_suffix('>'))
        {
            if let Some(t) = ty.exact {
                self.unify(inner, self.types.name(t), span)?;
            }
            return Ok(());
        }
        self.unify(formal, self.types.name(ty.ty), span)
    }
    fn resolve(&self, formal: &str) -> Option<Type> {
        if let Some(i) = self.sig.vars.iter().position(|v| v == formal) {
            return self
                .types
                .lookup(self.bindings[i].as_ref()?)
                .or_else(|| builtin(self.bindings[i].as_ref()?));
        }
        if let Some(t) = builtin(formal).or_else(|| self.types.lookup(formal)) {
            return Some(t);
        }
        let (name, args) = parts(formal);
        if args.is_empty() {
            return None;
        }
        let concrete = args
            .into_iter()
            .map(|x| self.resolve(x).map(|t| self.types.name(t)))
            .collect::<Option<Vec<_>>>()?;
        self.types.lookup(&canonical(name, &concrete))
    }
    fn expected(&self, formal: &str) -> Option<Annotation> {
        if let Some(inner) = formal
            .strip_prefix("Type<")
            .and_then(|s| s.strip_suffix('>'))
        {
            return Some(Annotation {
                ty: Type::Type,
                exact: Some(self.resolve(inner)?),
            });
        }
        Some(Annotation::plain(self.resolve(formal)?))
    }
}

pub(super) enum Arguments<'b, 'a> {
    Expressions(&'b [Expr<'a>]),
    Registers(&'b [Reg]),
}
impl<'a> Builder<'a> {
    pub(super) fn specialization(&self, name: &str, types: &[Type], span: Span) -> Result<Type> {
        let args = types
            .iter()
            .map(|&t| self.types.name(t))
            .collect::<Vec<_>>();
        self.specialize_names(name, args, span)
    }
    pub(super) fn specialize_names(&self, name: &str, args: Vec<&str>, span: Span) -> Result<Type> {
        if let Some(ty) = self.types.lookup(&canonical(name, &args)) {
            return Ok(ty);
        }
        self.generics.pending.set(Some(Request {
            name: name.into(),
            args: args.into_iter().map(str::to_owned).collect(),
            span,
        }));
        Err(diag("E230", "cannot specialize type", span))
    }
    pub(super) fn generic_call(
        &mut self,
        name: &str,
        sig: &Signature,
        args: Arguments<'_, 'a>,
        expected: Option<Annotation>,
        span: Span,
    ) -> Result<Reg> {
        let count = match args {
            Arguments::Expressions(a) => a.len(),
            Arguments::Registers(r) => r.len(),
        };
        if count > sig.inputs.len()
            || count < sig.inputs.len() && matches!(args, Arguments::Registers(_))
        {
            return Err(arity(span));
        }
        let mut solution = Solution {
            sig,
            types: self.types,
            bindings: vec![None; sig.vars.len()],
        };
        if let Some(ty) = expected {
            solution.observe(&sig.result, ty, span)?;
        }
        // All arguments see the same initial constraints. Never feed an
        // earlier argument's defaults into the next one's contextual check.
        let mut inputs = vec![usize::MAX; sig.inputs.len()];
        let mut locations = vec![span; sig.inputs.len()];
        let ordered = match args {
            Arguments::Expressions(a) => Some(arguments::plan(
                arguments::actuals(a),
                sig.labels.iter().map(String::as_str),
                arguments::Site::Call { trailing: false },
                span,
            )?),
            Arguments::Registers(_) => None,
        };
        let pending = self.pending_writes.len();
        let mut evidence = Vec::new();
        let mut numbers = Vec::new();
        for source in 0..count {
            let index = ordered.as_ref().map_or(source, |v| v[source].0);
            let formal = &sig.inputs[index];
            *self.work = self
                .work
                .checked_sub(formal.len())
                .ok_or_else(|| limit(span))?;
            let context = solution.expected(formal);
            let mutable = sig.mutable_params.binary_search(&index).is_ok();
            let (r, location) = match args {
                Arguments::Expressions(_) => {
                    let arg = ordered.as_ref().unwrap()[source].1;
                    locations[index] = arg.span;
                    if mutable {
                        (self.mutable_input(arg)?, arg.span)
                    } else if let Expression::Number(n) = arg.kind
                        && n.suffix.is_none()
                        && context.is_none()
                    {
                        // Keep the original PC for evaluation order and diagnostics.
                        let r = self.reg(n.default_type(), arg.span)?;
                        let pc = self.emit(Op::Const(r, Value::I64(0)), arg.span);
                        numbers.push((formal, r, pc, arg.span, n));
                        inputs[index] = r;
                        continue;
                    } else {
                        (self.contextual(arg, context)?, arg.span)
                    }
                }
                Arguments::Registers(_) if mutable => {
                    return Err(diag(
                        "E268",
                        "mut parameters require explicit arguments",
                        span,
                    ));
                }
                Arguments::Registers(rs) => (rs[index], span),
            };
            evidence.push((formal, self.annotation(r), location));
            inputs[index] = r;
        }
        for (formal, ty, location) in evidence {
            solution.observe(formal, ty, location)?;
        }
        // A decimal forces floating point before any integer defaults are applied.
        numbers.sort_by_key(|(_, _, _, _, n)| !n.real);
        for (formal, r, pc, location, n) in numbers {
            let v = n.value(solution.expected(formal).map(|t| t.ty), location)?;
            self.code[pc].op = Op::Const(r, v);
            self.regs[r] = v.ty();
            solution.observe(formal, self.annotation(r), location)?;
        }
        let params = solution
            .bindings
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| unresolved(span))?;
        let key = format!("{name}<{}>", params.join(","));
        if key.len() > 256 {
            return Err(limit(span));
        }
        let Some(&(id, f)) = self.signatures.get(key.as_str()) else {
            self.generics.pending.set(Some(Request {
                name: name.into(),
                args: params,
                span,
            }));
            return Err(unresolved(span));
        };
        self.check_registers(f, &inputs, span, |i| locations[i])?;
        if count < inputs.len() {
            self.fill_defaults(
                &mut inputs,
                |i| arguments::parameter(f, i),
                arguments::Site::Call { trailing: false },
                span,
            )?;
        }
        self.pending_writes.truncate(pending);
        for &i in &f.mutable_params {
            self.check_mut_type(inputs[i], f.params[i].1, locations[i])?;
        }
        self.direct_call(id, f, inputs, span)
    }
}
