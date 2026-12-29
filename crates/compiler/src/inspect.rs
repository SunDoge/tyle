//! Static inspection of verified code. No script or host calls are executed.
use crate::{Diagnostic, Result, diag};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tyle_ir::*;

#[derive(Debug, Default, Serialize)]
pub struct Imports<'a> {
    /// Imports transitively reachable through a closure dispatcher.
    pub dynamic: BTreeSet<&'a str>,
    pub declared: BTreeSet<&'a str>,
    pub referenced: BTreeSet<&'a str>,
    pub reachable: BTreeSet<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct Argument<'a> {
    pub ty: &'a str,
    /// None means unknown, including values crossing a basic block boundary.
    pub constant: Option<Constant<'a>>,
}

#[derive(Debug, Serialize)]
pub struct Call<'a> {
    pub caller: &'a str,
    pub target: &'a str,
    pub kind: &'static str,
    pub host: Option<&'a str>,
    pub reachable: bool,
    pub arguments: Vec<Argument<'a>>,
    pub file: Option<&'a str>,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    pub version: u32,
    pub entries: BTreeSet<&'a str>,
    pub dispatchers: BTreeSet<&'a str>,
    pub functions: BTreeSet<&'a str>,
    pub reachable: BTreeSet<&'a str>,
    pub entry_imports: BTreeSet<&'a str>,
    pub host_functions: Imports<'a>,
    pub calls: Vec<Call<'a>>,
    pub providers: BTreeSet<&'a str>,
    pub actions: bool,
}

fn import(native: &Native) -> Option<(&str, &'static str)> {
    match native {
        Native::Host(n, ..) => Some((n, "host")),
        Native::Suspend(n, ..) => Some((n, "suspend")),
        Native::Start(n, ..) => Some((n, "start")),
        Native::Defer(n, ..) => Some((n, "defer")),
        _ => None,
    }
}

// Compiler import thunks start with the corresponding native instruction.
// Their native operation is a declaration, not a source-level call site.
fn thunk(f: &Function) -> Option<(&str, &'static str)> {
    let Op::Native(_, n, _) = &f.code.first()?.op else {
        return None;
    };
    let (name, kind) = import(n)?;
    (matches!(n, Native::Host(..) | Native::Suspend(..))
        && crate::lower::import_name(&f.name) == name)
        .then_some((name, kind))
}

struct Graph<'a> {
    entries: BTreeSet<&'a str>,
    dispatchers: BTreeSet<&'a str>,
    live: BTreeSet<&'a str>,
    dynamic: BTreeSet<&'a str>,
}

fn graph<'a>(module: &'a VerifiedModule, roots: &[&str]) -> Result<Graph<'a>> {
    let types = module.registry();
    let fs = module.functions();
    let ids: BTreeMap<&str, _> = fs
        .iter()
        .enumerate()
        .map(|(id, f)| (f.name.as_ref(), id))
        .collect();
    let mut entries = BTreeSet::new();
    let mut work = vec![];
    if roots.is_empty() {
        for (&name, &id) in &ids {
            if name == "main" || types.is_public(name) {
                entries.insert(name);
                work.push(id);
            }
        }
    } else {
        for root in roots {
            let Some((&name, &id)) = ids.get_key_value(*root) else {
                return Err(Diagnostic {
                    code: "E410",
                    message: format!("unknown inspection entry {root}").into(),
                    span: Span::default(),
                });
            };
            entries.insert(name);
            work.push(id);
        }
    }
    // The registry holds dispatcher indices. Keep every possible closure body,
    // even when the host chooses a callback dynamically.
    let mut dispatchers = BTreeSet::new();
    let mut callbacks = vec![];
    for t in types.declarations() {
        if let Some(Kind::Closure {
            dispatch: Some(id), ..
        }) = types.descriptor(t).map(|d| &d.kind)
        {
            dispatchers.insert(fs[*id].name.as_ref());
            callbacks.push(*id);
        }
    }
    let dynamic = walk(fs, callbacks, BTreeSet::new());
    let live = walk(fs, work, dynamic.clone());
    Ok(Graph {
        entries,
        dispatchers,
        live,
        dynamic,
    })
}

fn walk<'a>(
    fs: &'a [Function],
    mut work: Vec<usize>,
    mut live: BTreeSet<&'a str>,
) -> BTreeSet<&'a str> {
    while let Some(id) = work.pop() {
        let f = &fs[id];
        if live.insert(f.name.as_ref()) {
            for inst in &f.code {
                if let Op::Call(_, callee, _) | Op::Spawn(callee, _) | Op::Fork(_, callee, _) =
                    inst.op
                {
                    work.push(callee);
                }
            }
        }
    }
    live
}

/// Restrict a module to the selected roots and verify the rewritten code.
pub fn prune(module: VerifiedModule, entries: &[&str]) -> Result<VerifiedModule> {
    let g = graph(&module, entries)?;
    if g.entries.is_empty() {
        return Err(diag("E410", "pruning requires an entry", Span::default()));
    }
    let live: BTreeSet<String> = g.live.into_iter().map(str::to_owned).collect();
    Ok(module.retain_functions(|name| live.contains(name))?)
}

/// Empty roots select main and all public functions. Branches are conservative.
pub fn analyze<'a>(module: &'a VerifiedModule, roots: &[&str]) -> Result<Report<'a>> {
    let g = graph(module, roots)?;
    let fs = module.functions();
    let mut report = Report {
        version: 1,
        entries: g.entries,
        dispatchers: g.dispatchers,
        functions: fs.iter().map(|f| f.name.as_ref()).collect(),
        reachable: g.live,
        entry_imports: BTreeSet::new(),
        host_functions: Imports::default(),
        calls: vec![],
        providers: BTreeSet::new(),
        actions: false,
    };
    let thunks: Vec<_> = fs.iter().map(thunk).collect();
    for (id, f) in fs.iter().enumerate() {
        let live = report.reachable.contains(f.name.as_ref());
        if let Some((name, _)) = thunks[id] {
            report.host_functions.declared.insert(name);
            if report.entries.contains(f.name.as_ref()) {
                report.entry_imports.insert(name);
            }
        }
        let mut require = |name: &'a str| {
            if live {
                report.host_functions.reachable.insert(name);
            }
            if g.dynamic.contains(f.name.as_ref()) {
                report.host_functions.dynamic.insert(name);
            }
        };
        let mut labels = vec![false; f.code.len()];
        for i in &f.code {
            match &i.op {
                Op::Jump(pc) | Op::JumpIfFalse(_, pc) => labels[*pc] = true,
                Op::Select(cases, other) => {
                    for c in cases {
                        labels[c.target] = true;
                    }
                    if let Some(pc) = other {
                        labels[*pc] = true;
                    }
                }
                _ => {}
            }
        }
        let types = module.registry();
        let mut known: Vec<Option<Constant>> = vec![None; f.regs.len()];
        for (pc, i) in f.code.iter().enumerate() {
            if labels[pc] {
                known.fill(None);
            }
            let mut record = |target, kind, host: Option<&'a str>, args: &[Reg], span: Span| {
                if let Some(n) = host {
                    report.host_functions.referenced.insert(n);
                }
                report.calls.push(Call {
                    file: None,
                    caller: &f.name,
                    target,
                    kind,
                    host,
                    reachable: live,
                    start: span.start,
                    end: span.end,
                    arguments: args
                        .iter()
                        .map(|&r| Argument {
                            ty: types.name(f.regs[r]),
                            constant: known[r],
                        })
                        .collect(),
                });
            };
            match &i.op {
                Op::Call(_, to, args) | Op::Spawn(to, args) | Op::Fork(_, to, args) => {
                    let kind = if matches!(i.op, Op::Spawn(..) | Op::Fork(..)) {
                        "spawn"
                    } else {
                        "call"
                    };
                    record(&fs[*to].name, kind, thunks[*to].map(|x| x.0), args, i.span);
                }
                Op::Native(_, n, args) => {
                    if let Some((name, kind)) = import(n) {
                        require(name);
                        if pc != 0 || thunks[id].is_none() {
                            record(name, kind, Some(name), args, i.span);
                        }
                    } else if live {
                        match n {
                            Native::Action => report.actions = true,
                            Native::Provider(t, _) => {
                                report.providers.insert(types.name(*t));
                            }
                            _ => {}
                        }
                    }
                }
                Op::Select(cases, _) => {
                    for c in cases {
                        if let Some((name, _)) = import(&c.import) {
                            require(name);
                            record(name, "select", Some(name), &c.args, c.span);
                        }
                    }
                }
                _ => {}
            }
            match &i.op {
                Op::Const(d, v) => known[*d] = constant(*v, types),
                Op::Native(d, Native::Literal(Type::Str, b), _) => {
                    known[*d] = std::str::from_utf8(b).ok().map(Constant::Text)
                }
                Op::Move(d, s) => known[*d] = known[*s],
                Op::Binary(d, ..)
                | Op::Exchange(d, _)
                | Op::Fork(d, ..)
                | Op::Neg(d, ..)
                | Op::Convert(d, ..)
                | Op::TypeOf(d, ..)
                | Op::Call(d, ..)
                | Op::Native(d, ..)
                | Op::SetField(d, ..)
                | Op::Pack(d, ..)
                | Op::Is(d, ..)
                | Op::Read(d, ..) => known[*d] = None,
                Op::Select(..)
                | Op::Jump(..)
                | Op::JumpIfFalse(..)
                | Op::InvalidVariant
                | Op::Return(_) => known.fill(None),
                Op::Spawn(..) | Op::Yield(_) => {}
            }
        }
    }
    Ok(report)
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(untagged)]
pub enum Constant<'a> {
    Text(&'a str),
    Bool(bool),
    Signed(i64),
    Unsigned(u64),
    Float(f64),
}

fn constant(v: Value, types: &Registry) -> Option<Constant<'_>> {
    use Constant::*;
    Some(match v {
        Value::Type(t) => Text(types.name(t)),
        Value::Bool(b) => Bool(b),
        Value::F32(n) if n.is_finite() => Float(n.into()),
        Value::F64(n) if n.is_finite() => Float(n),
        Value::F32(_) | Value::F64(_) | Value::Ref(_) => return None,
        Value::I8(n) => Signed(n.into()),
        Value::I16(n) => Signed(n.into()),
        Value::I32(n) => Signed(n.into()),
        Value::I64(n) => Signed(n),
        Value::U8(n) => Unsigned(n.into()),
        Value::U16(n) => Unsigned(n.into()),
        Value::U32(n) => Unsigned(n.into()),
        Value::U64(n) => Unsigned(n),
    })
}

/// Trusted build policy, keyed by the exact VM import name.
pub type Rules = BTreeMap<String, Rule>;
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub rust: Option<String>,
    pub cost: Option<u64>,
    pub component: Option<String>,
    pub capability: Option<String>,
    pub feature: Option<String>,
    pub resource: Option<usize>,
    pub translation: Option<usize>,
}

#[derive(Debug, Default, Serialize)]
pub struct Metadata<'a> {
    pub components: BTreeSet<&'a str>,
    pub capabilities: BTreeSet<&'a str>,
    pub features: BTreeSet<&'a str>,
    pub resources: BTreeSet<&'a str>,
    pub translations: BTreeSet<&'a str>,
    pub dynamic_resources: BTreeSet<&'a str>,
    pub dynamic_translations: BTreeSet<&'a str>,
    pub unmapped: BTreeSet<&'a str>,
}

impl Report<'_> {
    pub fn metadata<'a>(&'a self, rules: &'a Rules) -> Metadata<'a> {
        let mut out = Metadata::default();
        for &name in &self.host_functions.reachable {
            let Some(rule) = rules.get(name) else {
                out.unmapped.insert(name);
                continue;
            };
            if self.entry_imports.contains(name) {
                if rule.resource.is_some() {
                    out.dynamic_resources.insert(name);
                }
                if rule.translation.is_some() {
                    out.dynamic_translations.insert(name);
                }
            }
            out.components.extend(rule.component.as_deref());
            out.features.extend(rule.feature.as_deref());
            out.capabilities.extend(rule.capability.as_deref());
        }
        for call in self.calls.iter().filter(|c| c.reachable) {
            let Some(host) = call.host else { continue };
            let Some(rule) = rules.get(host) else {
                continue;
            };
            for (index, values, dynamic) in [
                (
                    rule.resource,
                    &mut out.resources,
                    &mut out.dynamic_resources,
                ),
                (
                    rule.translation,
                    &mut out.translations,
                    &mut out.dynamic_translations,
                ),
            ] {
                if let Some(index) = index {
                    if let Some(Argument {
                        ty: "str",
                        constant: Some(Constant::Text(text)),
                    }) = call.arguments.get(index)
                    {
                        values.insert(*text);
                    } else {
                        dynamic.insert(host);
                    }
                }
            }
        }
        out
    }

    /// Generate an expression suitable for Host::exports(include!(...)).
    /// Never interpolate identifiers from the script.
    pub fn bindings(&self, rules: &Rules) -> Result<String> {
        if self.entries.is_empty() {
            return Err(diag(
                "E410",
                "binding generation requires an entry",
                Span::default(),
            ));
        }
        let mut code = String::from("[\n");
        for &name in &self.host_functions.reachable {
            let Some(Rule {
                rust: Some(path),
                cost: Some(cost),
                ..
            }) = rules.get(name)
            else {
                return Err(Diagnostic {
                    code: "E411",
                    message: format!("missing Rust binding or cost for {name}").into(),
                    span: Span::default(),
                });
            };
            if !path.split("::").all(|p| {
                p != "_"
                    && p.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }) {
                return Err(diag("E411", "invalid Rust binding path", Span::default()));
            }
            code.push_str(&format!("    {path}::binding({cost}),\n"));
        }
        code.push(']');
        Ok(code)
    }
}
