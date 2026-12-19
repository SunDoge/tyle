//! Generate one factory per component. Each call creates its own signals,
//! subscriptions and event dispatcher. IDs are relative to the instance.
use super::*;
use std::collections::BTreeSet;
use tyle::{Type, extension::Statement};

pub(super) struct Layout {
    pub nodes: Vec<Node>,
    pub factory: String,
    pub functions: String,
    pub bindings: usize,
    pub reads_host: bool,
}

#[derive(Default)]
struct Dependencies {
    whole: bool,
    fields: BTreeSet<String>,
}

impl Dependencies {
    fn inspect(&mut self, expr: &Expr, arg: &str) {
        match &expr.kind {
            E::Literal(_) | E::Number(_) | E::Data(..) => {}
            E::Name(n) => self.whole |= *n == arg,
            E::Binary(_, a, b) => {
                self.inspect(a, arg);
                self.inspect(b, arg);
            }
            E::Neg(x) | E::Not(_, x) | E::NamedArg(_, x) => self.inspect(x, arg),
            E::Record(fields, base) => {
                for (_, value) in fields {
                    self.inspect(value, arg);
                }
                if let Some(value) = base {
                    self.inspect(value, arg);
                }
            }
            E::Call(_, args) => {
                for a in args {
                    self.inspect(a, arg)
                }
            }
            E::Method(x, _, args) => {
                self.inspect(x, arg);
                for a in args {
                    self.inspect(a, arg);
                }
            }
            E::Field(..) if expr.ty().is_some_and(|t| !matches!(t, Type::Named(_))) => {
                let mut names = vec![];
                let mut root = expr;
                while let E::Field(parent, field) = &root.kind {
                    names.push(field.text);
                    root = parent;
                }
                if matches!(root.kind,E::Name(n) if n==arg) {
                    names.reverse();
                    self.fields.insert(names.join("."));
                } else {
                    self.inspect(root, arg);
                }
            }
            // Control flow and opaque uses of the entire snapshot are
            // conservatively invalidated on every host state change.
            _ => self.whole = true,
        }
    }
}

struct Extract<'a> {
    source: &'a str,
    arg: &'a str,
    captures: String,
    setup: String,
    effects: String,
    actions: String,
    refresh: String,
    cleanup: String,
    bindings: usize,
    triggers: usize,
    events: i64,
}

impl Extract<'_> {
    fn snippet(&self, e: &Expr) -> Check<&str> {
        self.source
            .get(e.span.start..e.span.end)
            .ok_or_else(|| invalid(e.span, "invalid expression range"))
    }
    fn bind(&mut self, expr: &Expr, kind: &str) -> Check<usize> {
        let id = self.bindings;
        self.bindings += 1;
        let mut deps = Dependencies::default();
        deps.inspect(expr, self.arg);
        let arg = self.arg;
        let mut captures = format!("plicoBase{}", self.captures);
        let mut read = String::new();
        if deps.whole || !deps.fields.is_empty() {
            let index = self.triggers;
            self.triggers += 1;
            self.effects.push_str(&format!(
                "let plicoWatch{id}=signal(0); plicoWatches=plicoWatches.push(plicoWatch{id});\n"
            ));
            captures.push_str(&format!(",plicoData,plicoWatch{id}"));
            read = format!("let _=plicoWatch{id}.get(); let {arg}=plicoData.get();");
            let changed = if deps.whole {
                "true".to_owned()
            } else {
                deps.fields
                    .iter()
                    .map(|path| format!("plicoOld.{path}!={arg}.{path}"))
                    .collect::<Vec<_>>()
                    .join(" || ")
            };
            self.refresh.push_str(&format!("if {changed} {{ let plicoKey=plicoWatches[{index}]; plicoKey.set(1-plicoKey.get()); }}\n"));
        }
        let value = self.snippet(expr)?;
        let effect = format!(
            "plicoEffects=plicoEffects.push(effect([{captures}] || {{ {read} plico{kind}(plicoBase+{id},{value}\n); }}));\n"
        );
        self.effects.push_str(&effect);
        Ok(id)
    }
    fn event(&mut self, e: &Expr, body: &[Stmt], local: bool) -> Check<Action> {
        let id = self.events;
        self.events += 1;
        let action = if local {
            format!("{}; return {};", self.snippet(e)?, self.arg)
        } else {
            format!("return {}\n;", self.snippet(one(body, e.span)?)?)
        };
        self.actions
            .push_str(&format!("if plicoEventId=={id} {{ {action} }}\n"));
        Ok(Action { instance: 0, id })
    }
    fn body(&mut self, body: &[Stmt]) -> Check<Vec<Node>> {
        body.iter().map(|s| self.node(statement(s)?)).collect()
    }
    fn node(&mut self, e: &Expr) -> Check<Node> {
        match &e.kind {
            E::Trailing(name, args, params, body) if params.is_empty() => {
                match (*name, args.as_slice()) {
                    ("row" | "column" | "card", [gap]) => {
                        let group = match *name {
                            "row" => Group::Row,
                            "card" => Group::Card,
                            _ => Group::Column,
                        };
                        Ok(Node::Group(
                            group,
                            integer(gap, 0, 128)? as f32,
                            self.body(body)?,
                        ))
                    }
                    ("button" | "submit" | "action", [label]) => Ok(Node::Button(
                        literal(label)?,
                        *name == "submit",
                        self.event(e, body, *name == "action")?,
                    )),
                    ("toggle", [label, value]) => Ok(Node::Toggle(
                        literal(label)?,
                        self.bind(value, "Flag")?,
                        self.event(e, body, false)?,
                    )),
                    _ => Err(invalid(e.span, "unsupported layout or callback")),
                }
            }
            E::Call(name, args) => match (*name, args.as_slice()) {
                ("text" | "title" | "heading" | "hint", [label, rest @ ..]) if rest.len() <= 1 => {
                    let label = match &label.kind {
                        E::NamedArg(n, x) if n.text == "plico_label" => x,
                        E::NamedArg(..) => {
                            return Err(invalid(label.span, "expected text before style"));
                        }
                        _ => label,
                    };
                    let label = self.bind(label, "Text")?;
                    let style = rest
                        .first()
                        .map(|arg| {
                            self.bind(
                                match &arg.kind {
                                    E::NamedArg(_, x) => x,
                                    _ => arg,
                                },
                                "Style",
                            )
                        })
                        .transpose()?;
                    let face = match *name {
                        "title" => Face::Title,
                        "heading" => Face::Heading,
                        "hint" => Face::Hint,
                        _ => Face::Body,
                    };
                    Ok(Node::Label(face, label, style))
                }
                ("code", [label, size, wrap, numbers]) => Ok(Node::Code(
                    self.bind(label, "Text")?,
                    self.bind(size, "Int")?,
                    self.bind(wrap, "Flag")?,
                    self.bind(numbers, "Flag")?,
                )),
                ("rule", []) => Ok(Node::Rule),
                (child, []) => Ok(Node::Child(child.to_owned(), e.span)),
                (child, [arg]) => {
                    named(arg, self.arg)?;
                    Ok(Node::Child(child.to_owned(), e.span))
                }
                _ => Err(invalid(e.span, "unsupported component call")),
            },
            _ => Err(invalid(
                e.span,
                "expected layout, control or child component",
            )),
        }
    }
}

pub(super) fn extract(f: FunctionView<'_>, source: &str, state: &str) -> Check<Layout> {
    let registry = f.module.registry();
    let arg = match f.params {
        [] => "plicoSnapshot",
        [(arg, ty)] if registry.name(ty.ty) == state && f.defaults.is_empty() => arg.text,
        _ => {
            return Err(invalid(
                f.span,
                "expected no parameters or one required host state",
            ));
        }
    };
    if registry.name(f.result.ty) != "void" {
        return Err(invalid(f.span, "component must return void"));
    }
    let mut cx = Extract {
        source,
        arg,
        captures: String::new(),
        setup: String::new(),
        effects: String::new(),
        actions: String::new(),
        refresh: String::new(),
        cleanup: String::new(),
        bindings: 0,
        triggers: 0,
        events: 0,
    };
    let mut nodes = vec![];
    let mut mounted = false;
    for stmt in f.body {
        if let Statement::Bind(false, name, _, value) = &stmt.kind {
            if mounted
                || !cx.cleanup.is_empty()
                || !nodes.is_empty()
                || !matches!(
                    value.kind,
                    E::Call(
                        "state"
                            | "state_bool"
                            | "state_str"
                            | "state_f64"
                            | "signal"
                            | "signal_bool"
                            | "signal_str"
                            | "signal_f64"
                            | "computed"
                            | "computed_bool"
                            | "computed_str"
                            | "computed_f64",
                        _
                    )
                )
            {
                return Err(invalid(
                    stmt.span,
                    "declare local state or computed values before hooks and layout",
                ));
            }
            cx.setup.push_str(
                source
                    .get(stmt.span.start..stmt.span.end)
                    .ok_or_else(|| invalid(stmt.span, "invalid initializer range"))?,
            );
            cx.setup.push('\n');
            cx.captures.push_str(&format!(",{}", name.text));
            continue;
        }
        let e = statement(stmt)?;
        if let E::Trailing(hook @ ("on_mount" | "on_unmount"), _, _, _) = &e.kind {
            if !nodes.is_empty() {
                return Err(invalid(e.span, "hooks must precede layout"));
            }
            let code = format!("{};\n", cx.snippet(e)?);
            match *hook {
                "on_mount" if !mounted => {
                    mounted = true;
                    cx.setup.push_str(&code);
                }
                "on_unmount" if cx.cleanup.is_empty() => cx.cleanup = code,
                _ => return Err(invalid(e.span, "duplicate lifecycle hook")),
            }
        } else {
            nodes.push(cx.node(e)?);
        }
    }
    let factory = format!("plicoMount{}", f.span.start);
    let Extract {
        setup,
        effects,
        actions,
        cleanup,
        refresh,
        captures,
        bindings,
        triggers,
        ..
    } = cx;
    let functions = format!(
        r#"
pub fn {factory}({arg}:{state},plicoBase:i64)->fn(i64,{state})->{state} {{
    {setup}
    let plicoData=Cell<{state}>({arg});
    let mut plicoEffects=Vec<ptr<RxEffect>>();
    let mut plicoWatches=Vec<Signal<i64>>();
    {effects}
    [plicoData,plicoEffects,plicoWatches{captures}] |plicoEventId,{arg}| {{
        if plicoEventId == -2 {{
            for plicoHandle in plicoEffects {{ let _=dispose(plicoHandle); }}
            {cleanup}
            return {arg};
        }}
        if plicoEventId == -1 {{
            let plicoOld=plicoData.get();
            plicoData.set({arg});
            {refresh}
            return {arg};
        }}
        {actions}
        {arg}
    }}
}}
"#
    );
    Ok(Layout {
        nodes,
        factory,
        functions,
        bindings,
        reads_host: triggers != 0,
    })
}
