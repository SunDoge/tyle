//! A state-parameterized Plico component compiler. Only bindings and actions
//! become VM entry points. Layout and composition are resolved once.
#[path = "component_core.rs"]
mod core;
use self::core::{Check, Component, integer, invalid, literal, named, one, statement};
use plico_tree::prelude::*;
use tyle::{
    Module, Read, Tyle, Vm,
    extension::{Artifacts, Compiler, Expr, Expression as E, FunctionView, Stmt},
    vm::{Frame, Slot, Span},
};

type Error = Box<dyn std::error::Error>;
const UI: &str = r#"
#[trailing] fn column(plico_gap:i64, #[noescape] plico_body:fn()) {plico_body();}
#[trailing] fn row(plico_gap:i64, #[noescape] plico_body:fn()) {plico_body();}
#[trailing] fn card(plico_gap:i64, #[noescape] plico_body:fn()) {plico_body();}
#[trailing] fn button(plico_label:str, #[noescape] plico_event:fn()->__State) {let _=plico_event();}
#[trailing] fn submit(plico_label:str, #[noescape] plico_event:fn()->__State) {let _=plico_event();}
#[trailing] fn toggle(plico_label:str, plico_checked:bool, #[noescape] plico_event:fn()->__State) {let _=plico_event();}
fn text(plico_label:str) {}
fn title(plico_label:str) {}
fn heading(plico_label:str) {}
fn hint(plico_label:str) {}
fn code(plico_label:str, plico_size:i64, plico_wrap:bool, plico_numbers:bool) {}
fn rule() {}
"#;

#[derive(Clone, Copy)]
enum Group {
    Row,
    Column,
    Card,
}
#[derive(Clone, Copy)]
enum Face {
    Body,
    Title,
    Heading,
    Hint,
}

#[derive(Clone)]
enum Node {
    Group(Group, f32, Vec<Node>),
    Child(String, Span),
    Label(Face, String),
    Code(String, String, String, String),
    Button(String, bool, String),
    Toggle(String, String, String),
    Rule,
}

struct Layout {
    nodes: Vec<Node>,
    functions: String,
}

struct Extract<'a> {
    source: &'a str,
    state: &'a str,
    arg: &'a str,
    functions: String,
}
impl Extract<'_> {
    // Use the exact checked expression range, including interpolation and
    // field accesses. The second pass type-checks every generated signature.
    fn lift(&mut self, expr: &Expr, result: &str) -> Check<String> {
        let name = format!("plicoBind{}", expr.span.start);
        let snippet = self
            .source
            .get(expr.span.start..expr.span.end)
            .ok_or_else(|| invalid(expr.span, "invalid binding source range"))?;
        let state = self.state;
        let result = if result == "__State" { state } else { result };
        self.functions.push_str(&format!(
            "\npub fn {name}({}:{state})->{result} {{ {snippet}\n}}\n",
            self.arg
        ));
        Ok(name)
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
                    ("button" | "submit", [label]) => Ok(Node::Button(
                        literal(label)?,
                        *name == "submit",
                        self.lift(one(body, e.span)?, "__State")?,
                    )),
                    ("toggle", [label, value]) => Ok(Node::Toggle(
                        literal(label)?,
                        self.lift(value, "bool")?,
                        self.lift(one(body, e.span)?, "__State")?,
                    )),
                    _ => Err(invalid(e.span, "unsupported layout or callback")),
                }
            }
            E::Call(name, args) => match (*name, args.as_slice()) {
                ("text" | "title" | "heading" | "hint", [label]) => {
                    let face = match *name {
                        "title" => Face::Title,
                        "heading" => Face::Heading,
                        "hint" => Face::Hint,
                        _ => Face::Body,
                    };
                    Ok(Node::Label(face, self.lift(label, "str")?))
                }
                ("code", [label, size, wrap, numbers]) => Ok(Node::Code(
                    self.lift(label, "str")?,
                    self.lift(size, "i64")?,
                    self.lift(wrap, "bool")?,
                    self.lift(numbers, "bool")?,
                )),
                ("rule", []) => Ok(Node::Rule),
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

fn extract(f: FunctionView<'_>, source: &str, state: &str) -> Check<Layout> {
    let [(arg, ty)] = f.params else {
        return Err(invalid(f.span, "expected one state parameter"));
    };
    let registry = f.module.registry();
    if registry.name(ty.ty) != state || registry.name(f.result.ty) != "void" {
        return Err(invalid(
            f.span,
            "component must accept the host state and return void",
        ));
    }
    let mut cx = Extract {
        source,
        state,
        arg: arg.text,
        functions: String::new(),
    };
    let nodes = cx.body(f.body)?;
    Ok(Layout {
        nodes,
        functions: cx.functions,
    })
}

struct Link<'a> {
    modules: &'a Artifacts,
    path: Vec<String>,
    linked: std::collections::BTreeSet<String>,
    functions: String,
    remaining: usize,
}
impl Link<'_> {
    fn expand(&mut self, name: &str, at: Span, depth: usize) -> Check<Vec<Node>> {
        if self.path.iter().any(|n| n == name) {
            return Err(invalid(at, "recursive component"));
        }
        let layout = self
            .modules
            .get::<Component<Layout>>(name)
            .ok_or_else(|| invalid(at, "expected a #[component] function"))?;
        if self.linked.insert(name.to_owned()) {
            self.functions.push_str(&layout.functions);
        }
        self.path.push(name.to_owned());
        let result = self.nodes(&layout.nodes, depth, at);
        self.path.pop();
        result
    }
    fn nodes(&mut self, nodes: &[Node], depth: usize, at: Span) -> Check<Vec<Node>> {
        if depth > 24 || nodes.len() > self.remaining {
            return Err(invalid(at, "component expansion exceeds limit"));
        }
        self.remaining -= nodes.len();
        let mut out = Vec::new();
        for node in nodes {
            match node {
                Node::Child(name, span) => out.extend(self.expand(name, *span, depth + 1)?),
                Node::Group(kind, gap, children) => out.push(Node::Group(
                    *kind,
                    *gap,
                    self.nodes(children, depth + 1, at)?,
                )),
                other => out.push(other.clone()),
            }
        }
        Ok(out)
    }
}

enum Widget {
    Group(Group, f32, Vec<Widget>),
    Label(Face, String),
    Code(String, f32, bool, bool),
    Button(String, bool, String),
    Toggle(String, bool, String),
    Rule,
}
struct Eval<'a, 'm, S> {
    module: &'a Module,
    vm: Vm<'a, 'm>,
    state: &'a S,
}
impl<S: Tyle + Clone> Eval<'_, '_, S> {
    fn read<R: Tyle + for<'h> Read<'h>>(&mut self, name: &str) -> Result<R, Error> {
        Ok(self.module.function::<(S,), R>(name)?.call(
            &mut self.vm,
            (self.state.clone(),),
            20_000,
        )?)
    }
    fn render(&mut self, nodes: &[Node]) -> Result<Vec<Widget>, Error> {
        nodes
            .iter()
            .map(|n| {
                Ok(match n {
                    Node::Group(kind, gap, children) => {
                        Widget::Group(*kind, *gap, self.render(children)?)
                    }
                    Node::Label(face, label) => Widget::Label(*face, self.read(label)?),
                    Node::Code(label, size, wrap, numbers) => Widget::Code(
                        self.read(label)?,
                        self.read::<i64>(size)?.clamp(8, 48) as f32,
                        self.read(wrap)?,
                        self.read(numbers)?,
                    ),
                    Node::Button(label, submit, event) => {
                        Widget::Button(label.clone(), *submit, event.clone())
                    }
                    Node::Toggle(label, checked, event) => {
                        Widget::Toggle(label.clone(), self.read(checked)?, event.clone())
                    }
                    Node::Rule => Widget::Rule,
                    Node::Child(..) => unreachable!("child resolved by linker"),
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Change,
    Submit,
}

fn show(ui: &mut Ui<'_>, view: &[Widget], event: &mut Option<(String, Event)>, key: &mut i64) {
    for widget in view {
        *key += 1;
        let id = *key;
        match widget {
            Widget::Group(kind, gap, children) => {
                let draw = |ui: &mut Ui<'_>| show(ui, children, event, key);
                match kind {
                    Group::Row => {
                        row().key(id).gap(*gap).align(Align::Center).show(ui, draw);
                    }
                    Group::Column => {
                        column().key(id).gap(*gap).width_full().show(ui, draw);
                    }
                    Group::Card => {
                        column()
                            .key(id)
                            .gap(*gap)
                            .width_full()
                            .padding(16.)
                            .radius(12.)
                            .background(Color::Panel)
                            .border(1., Color::Border)
                            .show(ui, draw);
                    }
                }
            }
            Widget::Label(face, label) => {
                let t = text(label.as_str()).key(id);
                match face {
                    Face::Title => t.font_size(26.).weight(700),
                    Face::Heading => t.font_size(16.).weight(600),
                    Face::Hint => t.font_size(13.).color(Color::Muted),
                    Face::Body => t,
                }
                .show(ui);
            }
            Widget::Code(content, size, wrap, numbers) => {
                column().key(id).width_full().gap(2.).show(ui, |ui| {
                    for (i, line) in content.lines().take(64).enumerate() {
                        row()
                            .key(i as i64)
                            .align(Align::Start)
                            .width_full()
                            .gap(16.)
                            .show(ui, |ui| {
                                if *numbers {
                                    text(format!("{:>2}", i + 1))
                                        .font_family("monospace")
                                        .font_size(*size)
                                        .color(Color::Muted)
                                        .show(ui);
                                }
                                text(line)
                                    .font_family("monospace")
                                    .font_size(*size)
                                    .grow(1.)
                                    .wrap(*wrap)
                                    .ellipsis(!*wrap)
                                    .show(ui);
                            });
                    }
                });
            }
            Widget::Button(label, submit, action) => {
                let b = button(label.as_str()).key(id);
                if (if *submit { b.primary() } else { b }).show(ui).clicked() {
                    *event = Some((
                        action.clone(),
                        if *submit {
                            Event::Submit
                        } else {
                            Event::Change
                        },
                    ));
                }
            }
            Widget::Toggle(label, checked, action) => {
                let mut value = *checked;
                switch(label.as_str(), &mut value).key(id).show(ui);
                if value != *checked {
                    *event = Some((action.clone(), Event::Change));
                }
            }
            Widget::Rule => {
                divider().show(ui);
            }
        }
    }
}

pub struct Panel<S> {
    module: Module,
    nodes: Vec<Node>,
    view: Vec<Widget>,
    state: S,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
    error: Option<String>,
}
impl<S: Tyle + Clone + for<'h> Read<'h>> Panel<S> {
    pub fn compile(
        source: &str,
        types: &str,
        entry: &str,
        init: impl FnOnce(&Module) -> Result<S, Error>,
    ) -> Result<Self, Error> {
        let mut compiler = Compiler::default();
        let src = source.to_owned();
        compiler.register(Component::new(move |f| extract(f, &src, &S::name())))?;
        let input = format!(
            "{source}\n{types}\n{}\n{}",
            S::declaration(),
            UI.replace("__State", &S::name())
        );
        let (_, artifacts) = compiler.compile(&input)?;
        let mut link = Link {
            modules: &artifacts,
            path: vec![],
            linked: Default::default(),
            functions: String::new(),
            remaining: 512,
        };
        let nodes = link.expand(entry, Span::default(), 0)?;
        let generated = link.functions;
        let (verified, _) = compiler.compile(format!("{input}\n{generated}"))?;
        let module = Module::from_verified(verified);
        let state = init(&module)?;
        let mut slots = vec![Slot::default(); module.slots_for_depth(64).ok_or("frame limit")?];
        let mut frames = vec![Frame::default(); 64];
        let view = Eval {
            module: &module,
            vm: Vm::new(&module, &mut slots, &mut frames),
            state: &state,
        }
        .render(&nodes)?;
        Ok(Self {
            module,
            nodes,
            view,
            state,
            slots,
            frames,
            error: None,
        })
    }
    pub fn state(&self) -> &S {
        &self.state
    }
    /// Rebind a new host snapshot without recompiling the layout.
    pub fn set_state(&mut self, next: S) -> Result<(), Error> {
        self.replace(next, |_, _| Ok(()))
    }
    fn replace(
        &mut self,
        next: S,
        commit: impl FnOnce(&S, &S) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let view = Eval {
            module: &self.module,
            vm: Vm::new(&self.module, &mut self.slots, &mut self.frames),
            state: &next,
        }
        .render(&self.nodes)?;
        commit(&self.state, &next)?;
        self.state = next;
        self.view = view;
        self.error = None;
        Ok(())
    }
    fn update(
        &mut self,
        name: &str,
        commit: impl FnOnce(&S, &S) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let next = Eval {
            module: &self.module,
            vm: Vm::new(&self.module, &mut self.slots, &mut self.frames),
            state: &self.state,
        }
        .read(name)?;
        self.replace(next, commit)
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        commit: impl FnOnce(Event, &S, &S) -> Result<(), Error>,
    ) {
        let mut action = None;
        show(ui, &self.view, &mut action, &mut 0);
        if let Some((name, event)) = action {
            self.error = self
                .update(&name, |old, next| commit(event, old, next))
                .err()
                .map(|e| e.to_string());
            ui.request_rebuild();
        }
        if let Some(error) = &self.error {
            text(error.as_str()).show(ui);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plico_tree::{Size, TreeTester};
    #[derive(Tyle, Clone)]
    struct Counter {
        value: i64,
    }
    struct Demo(Panel<Counter>);
    impl TreeView for Demo {
        fn show(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui, |_, _, _| Ok(()));
        }
    }
    fn compile(source: &str) -> Result<Panel<Counter>, Error> {
        Panel::compile(source, "", "root", |_| Ok(Counter { value: 2 }))
    }
    #[test]
    fn reused_child_and_host_rebinding() {
        let panel = compile(
            r#"
            #[component] fn label(c:Counter){ text("N = ${c.value}"); }
            #[component] fn root(s:Counter){
                column(5) {
                    row(4) { label(s); button("Up"){ Counter {value:s.value+1} }; };
                    card(3){ label(s); text("__State"); };
                };
            }
        "#,
        )
        .unwrap();
        let mut ui = TreeTester::with_viewport(Demo(panel), Size::new(600., 400.));
        assert!(ui.has_text("__State"));
        ui.click_button("Up");
        ui.frame();
        assert!(ui.has_text("N = 3"));
        ui.view_mut().0.set_state(Counter { value: 17 }).unwrap();
        ui.source.request_rebuild();
        ui.frame();
        assert!(ui.has_text("N = 17"));
        assert!(!ui.has_text("N = 3"));
    }
    #[test]
    fn trap_leaves_state_and_bindings_intact() {
        let panel = compile(
            r#"
            #[component] fn root(s:Counter){
                column(8) {
                    text("Value ${12 / s.value}");
                    button("Zero") { Counter {value:0} };
                    button("Trap") { Counter {value:s.value / 0} };
                    button("Recover") { Counter {value:4} };
                };
            }
        "#,
        )
        .unwrap();
        let mut ui = TreeTester::new(Demo(panel));
        for button in ["Zero", "Trap"] {
            ui.click_button(button);
            ui.frame();
            assert!(ui.view().0.error.is_some());
            assert_eq!(ui.view().0.state().value, 2);
            assert!(ui.has_text("Value 6"));
        }
        ui.click_button("Recover");
        ui.frame();
        assert!(ui.view().0.error.is_none());
        assert!(ui.has_text("Value 3"));
    }
    #[test]
    fn reject_cycles_non_components_bad_actions_and_unbounded_expansion() {
        for source in [
            "#[component] fn root(s:Counter){root(s);}",
            "fn ordinary(s:Counter){} #[component] fn root(s:Counter){ordinary(s);}",
            "#[component] fn root(s:Counter){button(\"Bad\"){42};}",
            "#[component] fn root(s:Counter){toggle(\"Bad\",s.value){s};}",
            "#[component] fn root(s:Counter){row(s.value){text(\"Bad\");};}",
        ] {
            assert!(compile(source).is_err(), "{source}");
        }
        let mut src = String::from("#[component] fn child0(s:Counter){text(\"leaf\");}");
        for n in 1..10 {
            let m = n - 1;
            src.push_str(&format!(
                "\n#[component] fn child{n}(s:Counter){{child{m}(s);child{m}(s);}}"
            ));
        }
        src.push_str("\n#[component] fn root(s:Counter){child9(s);}");
        assert!(
            compile(&src)
                .err()
                .unwrap()
                .to_string()
                .contains("expansion exceeds limit")
        );
    }
}
