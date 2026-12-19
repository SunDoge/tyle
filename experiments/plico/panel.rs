//! Static Plico layout with one reactive closure per component occurrence.
//! Events stage individual property edits until the host accepts the snapshot.
#[path = "component_core.rs"]
mod core;
use self::core::{Check, Component, integer, invalid, literal, named, one, statement};
use plico_tree::prelude::*;
use tyle::{
    Closure, Host, Persistent, Read, Session, Tyle,
    extension::{Artifacts, Compiler, Expr, Expression as E, FunctionView, Stmt},
    signals::ReactiveWorkspace,
    vm::Span,
};

use std::sync::{Arc, Mutex};
#[path = "panel_compile.rs"]
mod codegen;
use codegen::{Layout, extract};
#[path = "panel_rows.rs"]
mod rows;
use rows::RowCache;
type Error = Box<dyn std::error::Error>;
const UI: &str = r#"
#[trailing] fn column(plico_gap:i64, #[noescape] plico_body:fn()) {plico_body();}
#[trailing] fn row(plico_gap:i64, #[noescape] plico_body:fn()) {plico_body();}
#[trailing] fn card(plico_gap:i64, #[noescape] plico_body:fn()) {plico_body();}
#[trailing] fn button(plico_label:str, #[noescape] plico_event:fn()->__State) {let _=plico_event();}
#[trailing] fn submit(plico_label:str, #[noescape] plico_event:fn()->__State) {let _=plico_event();}
#[trailing] fn toggle(plico_label:str, plico_checked:bool, #[noescape] plico_event:fn()->__State) {let _=plico_event();}
fn text(plico_label:str, style:TextStyle=.{}) {}
fn title(plico_label:str, style:TextStyle=.{}) {}
fn heading(plico_label:str, style:TextStyle=.{}) {}
fn hint(plico_label:str, style:TextStyle=.{}) {}
fn code(plico_label:str, plico_size:i64, plico_wrap:bool, plico_numbers:bool) {}
fn rule() {}
fn state(initial:i64)->Signal<i64>{signal(initial)}
fn state_bool(initial:bool)->Signal<bool>{signal_bool(initial)}
fn state_str(initial:str)->Signal<str>{signal_str(initial)}
fn state_f64(initial:f64)->Signal<f64>{signal_f64(initial)}
#[trailing] fn action(plico_label:str,#[noescape] plico_event:fn()){plico_event();}
#[trailing] fn on_mount(#[noescape] plico_hook:fn()){plico_hook();}
#[trailing] fn on_unmount(#[noescape] plico_hook:fn()){plico_hook();}
pub fn plicoBatch(open:bool){let _=rxBatch(open); if !open {flush_effects();}}
"#;

// Zero inherits the face's setting. Bound numeric overrides at render time.
#[derive(Tyle)]
struct TextStyle {
    #[tyle(default = 0)]
    size: i64,
    #[tyle(default = 0)]
    weight: i64,
    #[tyle(default = false)]
    accent: bool,
}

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
    Label(Face, usize, Option<usize>),
    Code(usize, usize, usize, usize),
    Button(String, bool, Action),
    Toggle(String, usize, Action),
    Rule,
}

#[derive(Clone, Copy)]
struct Action {
    instance: usize,
    id: i64,
}
struct Factory {
    name: String,
    base: usize,
    reads_host: bool,
}
struct Link<'a> {
    factories: Vec<Factory>,
    count: usize,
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
        let instance = self.factories.len();
        let base = self.count;
        self.count += layout.bindings;
        self.factories.push(Factory {
            name: layout.factory.clone(),
            base,
            reads_host: layout.reads_host,
        });
        self.path.push(name.to_owned());
        let result = self.nodes(&layout.nodes, depth, at, instance, base);
        self.path.pop();
        result
    }
    fn nodes(
        &mut self,
        nodes: &[Node],
        depth: usize,
        at: Span,
        instance: usize,
        base: usize,
    ) -> Check<Vec<Node>> {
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
                    self.nodes(children, depth + 1, at, instance, base)?,
                )),
                Node::Label(f, i, style) => {
                    out.push(Node::Label(*f, base + i, style.map(|j| base + j)))
                }
                Node::Code(a, b, c, d) => {
                    out.push(Node::Code(base + a, base + b, base + c, base + d))
                }
                Node::Button(label, submit, a) => out.push(Node::Button(
                    label.clone(),
                    *submit,
                    Action { instance, ..*a },
                )),
                Node::Toggle(label, i, a) => out.push(Node::Toggle(
                    label.clone(),
                    base + i,
                    Action { instance, ..*a },
                )),
                Node::Rule => out.push(Node::Rule),
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Change,
    Submit,
}

fn show(
    ui: &mut Ui<'_>,
    view: &[Node],
    values: &[Property],
    event: &mut Option<(Action, Event)>,
    key: &mut i64,
) {
    for widget in view {
        *key += 1;
        let id = *key;
        match widget {
            Node::Group(kind, gap, children) => {
                let draw = |ui: &mut Ui<'_>| show(ui, children, values, event, key);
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
            Node::Label(face, label, style) => {
                let t = text(values[*label].text()).key(id);
                let mut t = match face {
                    Face::Title => t.font_size(26.).weight(700),
                    Face::Heading => t.font_size(16.).weight(600),
                    Face::Hint => t.font_size(13.).color(Color::Muted),
                    Face::Body => t,
                };
                if let Some(i) = style {
                    let Property::Style(x) = &values[*i] else {
                        unreachable!()
                    };
                    if x.size != 0 {
                        t = t.font_size(x.size.clamp(8, 96) as f32);
                    }
                    if x.weight != 0 {
                        t = t.weight(x.weight.clamp(100, 900) as u16);
                    }
                    if x.accent {
                        t = t.color(Color::Accent);
                    }
                }
                t.show(ui);
            }
            Node::Code(content, size, wrap, numbers) => {
                let content = values[*content].text();
                let size = values[*size].size();
                let wrap = values[*wrap].flag();
                let numbers = values[*numbers].flag();
                column().key(id).width_full().gap(2.).show(ui, |ui| {
                    for (i, line) in content.lines().take(64).enumerate() {
                        row()
                            .key(i as i64)
                            .align(Align::Start)
                            .width_full()
                            .gap(16.)
                            .show(ui, |ui| {
                                if numbers {
                                    text(format!("{:>2}", i + 1))
                                        .font_family("monospace")
                                        .font_size(size)
                                        .color(Color::Muted)
                                        .show(ui);
                                }
                                text(line)
                                    .font_family("monospace")
                                    .font_size(size)
                                    .grow(1.)
                                    .wrap(wrap)
                                    .ellipsis(!wrap)
                                    .show(ui);
                            });
                    }
                });
            }
            Node::Button(label, submit, action) => {
                let b = button(label.as_str()).key(id);
                if (if *submit { b.primary() } else { b }).show(ui).clicked() {
                    *event = Some((
                        *action,
                        if *submit {
                            Event::Submit
                        } else {
                            Event::Change
                        },
                    ));
                }
            }
            Node::Toggle(label, checked, action) => {
                let mut value = values[*checked].flag();
                switch(label.as_str(), &mut value).key(id).show(ui);
                if value != values[*checked].flag() {
                    *event = Some((*action, Event::Change));
                }
            }
            Node::Child(..) => unreachable!(),
            Node::Rule => {
                divider().show(ui);
            }
        }
    }
}

enum Property {
    Style(TextStyle),
    Text(String),
    Int(i64),
    Flag(bool),
}
impl Property {
    fn text(&self) -> &str {
        let Self::Text(x) = self else { unreachable!() };
        x
    }
    fn size(&self) -> f32 {
        let Self::Int(x) = self else { unreachable!() };
        (*x).clamp(8, 48) as f32
    }
    fn flag(&self) -> bool {
        let Self::Flag(x) = self else { unreachable!() };
        *x
    }
}
type Patches = Arc<Mutex<Vec<(usize, Property)>>>;
type Dispatch<S> = Closure<(i64, S), S>;
struct Instance<S> {
    dispatch: Persistent<Dispatch<S>>,
    reads_host: bool,
}
pub struct Panel<S: Tyle + Clone + PartialEq + for<'h> Read<'h>> {
    workspace: ReactiveWorkspace,
    rows: Option<RowCache>,
    fuel: u64,
    nodes: Vec<Node>,
    values: Vec<Property>,
    pending: Patches,
    instances: Vec<Instance<S>>,
    state: S,
    error: Option<String>,
    last_updates: usize,
}

impl<S: Tyle + Clone + PartialEq + for<'h> Read<'h>> Panel<S> {
    pub fn compile(
        source: &str,
        entry: &str,
        init: impl FnOnce(&mut Session<'_>) -> Result<S, Error>,
    ) -> Result<Self, Error> {
        Self::compile_with(source, entry, Host::new, init)
    }
    /// Both compilation passes must see the same explicitly granted API.
    pub fn compile_with(
        source: &str,
        entry: &str,
        host: impl Fn() -> Host,
        init: impl FnOnce(&mut Session<'_>) -> Result<S, Error>,
    ) -> Result<Self, Error> {
        let mut compiler = Compiler::default();
        let src = source.to_owned();
        compiler.register(Component::new(move |f| extract(f, &src, &S::name())))?;
        let input = format!("{source}\n{}", UI.replace("__State", &S::name()));
        let (_, artifacts) = host()
            .ty::<S>()
            .ty::<TextStyle>()
            .compile_reactive_with(&compiler, &input, 4096)?;
        let mut link = Link {
            modules: &artifacts,
            path: vec![],
            linked: Default::default(),
            functions: String::new(),
            remaining: 4096,
            factories: vec![],
            count: 0,
        };
        let nodes = link.expand(entry, Span::default(), 0)?;
        let pending = Patches::default();
        let text = pending.clone();
        let flag = pending.clone();
        let int = pending.clone();
        let style = pending.clone();
        let bindings = host()
            .ty::<S>()
            .ty::<TextStyle>()
            .bind("plicoStyle", 1, move |i: i64, x: TextStyle| {
                style.lock().unwrap().push((i as usize, Property::Style(x)))
            })
            .bind("plicoText", 1, move |i: i64, x: String| {
                text.lock().unwrap().push((i as usize, Property::Text(x)))
            })
            .bind("plicoFlag", 1, move |i: i64, x: bool| {
                flag.lock().unwrap().push((i as usize, Property::Flag(x)))
            })
            .bind("plicoInt", 1, move |i: i64, x: i64| {
                int.lock().unwrap().push((i as usize, Property::Int(x)))
            });
        let source = format!("{input}\n{}", link.functions);
        let limits = tyle::vm::Limits {
            bytes: 16 << 20,
            objects: 65536,
            ..Default::default()
        };
        let incremental =
            !(cfg!(feature = "window-probe") && std::env::var_os("PLICO_FULL_GC").is_some());
        let (mut workspace, _) = bindings.compile_reactive_with_heap(
            &compiler,
            &source,
            4096,
            tyle::signals::ReactiveHeap {
                limits,
                incremental,
            },
        )?;
        let state = workspace.transaction(init)?;
        // Construct the owner first. A failed later mount unwinds the already
        // installed children in reverse order via Drop.
        let mut panel = Self {
            workspace,
            rows: RowCache::new(&nodes, link.count),
            fuel: if incremental { 500_000 } else { 50_000_000 },
            nodes,
            values: Vec::with_capacity(link.count),
            pending,
            instances: vec![],
            state,
            error: None,
            last_updates: link.count,
        };
        for factory in link.factories {
            panel.workspace.compact_if_pending();
            let dispatch = panel.workspace.transaction(|session| {
                let handle: Dispatch<S> = session.call(
                    &factory.name,
                    (panel.state.clone(), factory.base as i64),
                    panel.fuel,
                )?;
                session.persist(handle)
            })?;
            panel.instances.push(Instance {
                dispatch,
                reads_host: factory.reads_host,
            });
        }
        for (i, value) in panel.pending.lock().unwrap().drain(..) {
            if i != panel.values.len() {
                return Err("unexpected initial binding order".into());
            }
            panel.values.push(value);
        }
        if panel.values.len() != link.count {
            return Err("incomplete initial bindings".into());
        }
        Ok(panel)
    }
    pub fn state(&self) -> &S {
        &self.state
    }
    pub fn last_updates(&self) -> usize {
        self.last_updates
    }
    pub fn set_state(&mut self, next: S) -> Result<(), Error> {
        self.update(None, next, |_, _| Ok(()))
    }
    fn update(
        &mut self,
        action: Option<Action>,
        next: S,
        commit: impl FnOnce(&S, &S) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.last_updates = 0;
        self.workspace.compact_if_pending();
        let result = self.workspace.transaction(|session| -> Result<S, Error> {
            session.call::<()>("plicoBatch", (true,), self.fuel)?;
            let next = if let Some(a) = action {
                session.invoke(
                    &self.instances[a.instance].dispatch,
                    (a.id, next),
                    self.fuel,
                )?
            } else {
                next
            };
            if next != self.state {
                for item in &self.instances {
                    if item.reads_host {
                        session.invoke(&item.dispatch, (-1i64, next.clone()), self.fuel)?;
                    }
                }
            }
            session.call::<()>("plicoBatch", (false,), self.fuel)?;
            commit(&self.state, &next)?;
            Ok(next)
        });
        let mut patches = self.pending.lock().unwrap();
        if result.is_err() {
            patches.clear();
        }
        self.state = result?;
        self.last_updates = patches.len();
        for (i, value) in patches.drain(..) {
            if let Some(rows) = &mut self.rows {
                rows.invalidate(i);
            }
            self.values[i] = value;
        }
        self.error = None;
        Ok(())
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        commit: impl FnOnce(Event, &S, &S) -> Result<(), Error>,
    ) {
        let mut action = None;
        if let (Some(cache), [Node::Group(_, gap, rows)]) = (&self.rows, self.nodes.as_slice()) {
            cache.draw(ui, *gap, rows, &self.values, &mut action);
        } else {
            show(ui, &self.nodes, &self.values, &mut action, &mut 0);
        }
        if let Some((a, event)) = action {
            let had_error = self.error.is_some();
            self.error = self
                .update(Some(a), self.state.clone(), |old, next| {
                    commit(event, old, next)
                })
                .err()
                .map(|e| e.to_string());
            if self.last_updates > 0 || had_error || self.error.is_some() {
                ui.request_rebuild();
            }
        }
        if let Some(error) = &self.error {
            text(error.as_str()).show(ui);
        }
    }
    fn teardown(&mut self) -> Result<(), Error> {
        let mut error = None;
        while let Some(item) = self.instances.pop() {
            self.workspace.compact_if_pending();
            let result = self.workspace.transaction(|session| {
                session.invoke(&item.dispatch, (-2i64, self.state.clone()), self.fuel)
            });
            if let Err(e) = result {
                error.get_or_insert(e);
            }
        }
        if let Some(e) = error {
            return Err(e.into());
        }
        Ok(())
    }
    pub fn unmount(mut self) -> Result<(), Error> {
        self.teardown()
    }
}
impl<S: Tyle + Clone + PartialEq + for<'h> Read<'h>> Drop for Panel<S> {
    fn drop(&mut self) {
        let _ = self.teardown();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use plico_tree::{Size, TreeTester};
    #[derive(Tyle, Clone, PartialEq)]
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
        Panel::compile(source, "root", |_| Ok(Counter { value: 2 }))
    }
    #[test]
    #[cfg(feature = "interactive-memo")]
    fn cached_rows_receive_clicks_and_host_changes() {
        let source = format!(
            r#"
            #[component] fn leaf(s:Counter){{row(2){{text("item ${{s.value}}");}};}}
            #[component] fn root(s:Counter){{
                let count = state(0);
                column(1){{
                    row(2){{
                        text("clicks ${{count.get()}}", style:.{{accent:count.get()==1}});
                        action("Up"){{count.set(count.get()+1);}};
                    }};
                    {}
                }};
            }}
        "#,
            "leaf(s);".repeat(70)
        );
        let panel = compile(&source).unwrap();
        assert!(panel.rows.is_some());
        let mut ui = TreeTester::with_viewport(Demo(panel), Size::new(600., 400.));
        ui.source.request_rebuild();
        ui.frame();
        for n in 1..=2 {
            ui.click_button("Up");
            ui.frame();
            assert!(ui.has_text(&format!("clicks {n}")));
            assert_eq!(ui.view().0.last_updates(), 2);
        }
        ui.view_mut().0.set_state(Counter { value: 17 }).unwrap();
        ui.source.request_rebuild();
        ui.frame();
        assert!(ui.has_text("item 17"));
        assert!(!ui.has_text("item 2"));
        assert!(ui.has_text("clicks 2"));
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
        for n in 1..13 {
            let m = n - 1;
            src.push_str(&format!(
                "\n#[component] fn child{n}(s:Counter){{child{m}(s);child{m}(s);}}"
            ));
        }
        src.push_str("\n#[component] fn root(s:Counter){child12(s);}");
        assert!(
            compile(&src)
                .err()
                .unwrap()
                .to_string()
                .contains("expansion exceeds limit")
        );
    }
    fn fire(panel: &mut Panel<Counter>, instance: usize, id: i64) -> Result<(), Error> {
        panel.update(
            Some(Action { instance, id }),
            panel.state.clone(),
            |_, _| Ok(()),
        )
    }

    #[test]
    fn local_state_is_per_occurrence_and_survives_host_rebinding() {
        let src = r#"
            #[component] fn child(s:Counter){
                let n=state(s.value);
                on_mount(){n.set(n.get()+1);};
                on_unmount(){n.set(0);};
                text("local ${n.get()}");
                text("host ${s.value}");
                action("Increase"){n.set(n.get()+1);n.set(n.get()+1);};
            }
            #[component] fn root(s:Counter){child(s);child(s);}
        "#;
        let mut p = compile(src).unwrap();
        assert_eq!(p.last_updates(), 4);
        assert_eq!(p.values[0].text(), "local 3");
        fire(&mut p, 1, 0).unwrap();
        assert_eq!(p.last_updates(), 1);
        assert_eq!(p.values[0].text(), "local 5");
        assert_eq!(p.values[2].text(), "local 3");
        p.set_state(Counter { value: 7 }).unwrap();
        assert_eq!(p.last_updates(), 2);
        assert_eq!(p.values[0].text(), "local 5");
        assert_eq!(p.values[3].text(), "host 7");
        p.set_state(Counter { value: 7 }).unwrap();
        assert_eq!(p.last_updates(), 0);
        p.unmount().unwrap();
        let fresh = compile(src).unwrap();
        assert_eq!(fresh.values[0].text(), "local 3");
    }

    #[test]
    fn style_tracks_only_its_inputs() {
        let mut p = compile(
            r#"#[component] fn root(s:Counter){
            let active=state_bool(false);
            text("Current", style:.{size:s.value, accent:active.get()});
            action("Change"){active.set(true);};
        }"#,
        )
        .unwrap();
        let Property::Style(style) = &p.values[1] else {
            panic!()
        };
        assert_eq!((style.size, style.weight, style.accent), (2, 0, false));
        fire(&mut p, 0, 0).unwrap();
        assert_eq!(p.last_updates(), 1);
        p.set_state(Counter { value: 17 }).unwrap();
        assert_eq!(p.last_updates(), 1);
        let Property::Style(style) = &p.values[1] else {
            panic!()
        };
        assert_eq!((style.size, style.accent), (17, true));
        assert!(
            compile(r#"#[component] fn root(s:Counter){text("bad",style:.{size:true});}"#).is_err()
        );
    }

    #[test]
    fn computed_branches_and_rollback() {
        let mut p = compile(
            r#"
            #[component] fn root(s:Counter){
                let left=state(1);
                let right=state(4);
                let active=state_bool(true);
                let picked=computed([left,right,active] || {
                    if active.get(){return left.get();}
                    right.get()
                });
                text("chosen ${picked.get()}");
                text("quotient ${24/right.get()}");
                action("switch"){active.set(!active.get());};
                action("left"){left.set(left.get()+1);};
                action("right"){right.set(right.get()+2);};
                action("trap"){right.set(0);};
            }
        "#,
        )
        .unwrap();
        fire(&mut p, 0, 2).unwrap();
        assert_eq!(p.last_updates(), 1);
        assert_eq!(p.values[0].text(), "chosen 1");
        fire(&mut p, 0, 0).unwrap();
        assert_eq!(p.values[0].text(), "chosen 6");
        fire(&mut p, 0, 1).unwrap();
        assert_eq!(p.last_updates(), 0);
        assert!(fire(&mut p, 0, 3).is_err());
        assert_eq!(p.last_updates(), 0);
        assert_eq!(p.values[0].text(), "chosen 6");
        assert_eq!(p.values[1].text(), "quotient 4");
        assert!(
            p.update(
                Some(Action { instance: 0, id: 2 }),
                p.state.clone(),
                |_, _| Err("reject".into())
            )
            .is_err()
        );
        fire(&mut p, 0, 2).unwrap();
        assert_eq!(p.last_updates(), 2);
        assert_eq!(p.values[0].text(), "chosen 8");
        assert_eq!(p.values[1].text(), "quotient 3");
    }

    #[test]
    fn lifecycle_errors_are_reported() {
        assert!(compile("#[component] fn root(s:Counter){on_mount(){let _=1/0;};}").is_err());
        let p = compile("#[component] fn root(s:Counter){on_unmount(){let _=1/0;};}").unwrap();
        assert!(p.unmount().is_err());
        for src in [
            "#[component] fn root(s:Counter){on_mount(){};on_mount(){};}",
            "#[component] fn root(s:Counter){text(\"x\");let n=state(1);}",
            "#[component] fn root(s:Counter){let mut n=state(1);}",
        ] {
            assert!(compile(src).is_err(), "{src}");
        }
    }

    #[test]
    fn granular_host_fields_and_opaque_snapshot() {
        #[derive(Tyle, Clone, PartialEq)]
        struct Pair {
            a: i64,
            b: i64,
        }
        let mut panel = Panel::compile(
            r#"
            fn total(s:Pair)->i64{s.a+s.b}
            #[component] fn root(s:Pair){
                text("a ${s.a}"); text("b ${s.b}"); text("sum ${total(s)}");text("unchanged");
            }
        "#,
            "root",
            |_| Ok(Pair { a: 1, b: 2 }),
        )
        .unwrap();
        panel.set_state(Pair { a: 1, b: 8 }).unwrap();
        assert_eq!(panel.last_updates(), 2);
        assert_eq!(panel.values[1].text(), "b 8");
        assert_eq!(panel.values[2].text(), "sum 9");
    }

    #[test]
    fn one_change_in_a_repeated_layout_updates_one_binding() {
        let src = format!(
            r#"
            #[component] fn child(s:Counter){{
                let n=state(0);
                text("value ${{n.get()}}");
                action("increase"){{ n.set(n.get()+1); }};
            }}
            #[component] fn root(s:Counter){{ {} }}
        "#,
            "child(s);".repeat(100)
        );
        let mut p = compile(&src).unwrap();
        assert_eq!(p.last_updates(), 100);
        for _ in 0..500 {
            fire(&mut p, 57, 0).unwrap();
            assert_eq!(p.last_updates(), 1);
        }
        for (i, value) in p.values.iter().enumerate() {
            assert_eq!(value.text(), if i == 56 { "value 500" } else { "value 0" });
        }
        p.unmount().unwrap();
    }

    #[test]
    fn hooks_follow_instance_order_and_unwind_partial_mounts() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let host = || {
            let events = log.clone();
            Host::new().bind("observe", 1, move |id: i64| events.lock().unwrap().push(id))
        };
        let src = r#"
            #[component] fn leaf(){
                on_mount(){observe(2);};
                on_unmount(){observe(-2);};
                text("leaf");
            }
            #[component] fn root(){
                on_mount(){observe(1);};
                on_unmount(){observe(-1);};
                leaf(); leaf();
            }
        "#;
        let mut p = Panel::compile_with(src, "root", host, |_| Ok(Counter { value: 0 })).unwrap();
        p.set_state(Counter { value: 8 }).unwrap();
        p.unmount().unwrap();
        assert_eq!(*log.lock().unwrap(), [1, 2, 2, -2, -2, -1]);
        log.lock().unwrap().clear();
        let failing = src.replace("observe(2);", "let _=1/0;");
        assert!(Panel::compile_with(&failing, "root", host, |_| Ok(Counter { value: 1 })).is_err());
        assert_eq!(*log.lock().unwrap(), [1, -1]);
    }

    #[test]
    fn standalone_counter_uses_no_host_model() {
        let mut p = Panel::compile(
            r#"
            #[component] fn counter(){
                let n=state(0);
                let label=state_str("clicks");
                let rate=state_f64(1.0);
                text("${label.get()} ${n.get()}");
                action("Click"){n.update([] |v| v+1);};
            }
        "#,
            "counter",
            |_| Ok(()),
        )
        .unwrap();
        p.update(Some(Action { instance: 0, id: 0 }), (), |_, _| Ok(()))
            .unwrap();
        assert_eq!(p.values[0].text(), "clicks 1");
        assert_eq!(p.last_updates(), 1);
    }
}

#[cfg(feature = "window-probe")]
mod panel_window;
#[cfg(feature = "window-probe")]
fn main() -> Result<(), Error> {
    panel_window::run()
}
