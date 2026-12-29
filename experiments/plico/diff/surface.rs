// Included in the temporary Plico checkout as content::surface.
use super::{Content, ContentBuilder, Declaration, UiBuilder, UiKind, UiProperty};
use crate::{NativeComponents, ScriptError};
use std::collections::HashMap;
use tyle::{Heap, Host, Input, Module, Read, Trap, Value, vm::HostBatch};

type Decode = fn(Input<'_>, String) -> Result<crate::native::Props, Trap>;
struct Leaf {
    index: usize,
    name: String,
    props: String,
    decode: Decode,
}

/// The registration order defines the script union and its Rust decoders together.
pub(crate) struct Surface<A> {
    host: Host,
    leaves: Vec<Leaf>,
    native: NativeComponents,
    action: std::marker::PhantomData<A>,
}

impl<A: for<'a> Read<'a> + Clone + Send + 'static> Surface<A> {
    pub fn new() -> Self {
        Self {
            host: Host::new().ty::<A>(),
            leaves: Vec::new(),
            native: NativeComponents::default(),
            action: std::marker::PhantomData,
        }
    }

    pub fn button<P: for<'a> Read<'a> + Send + 'static>(
        mut self,
        name: &str,
        render: impl FnMut(&mut plico_tree::prelude::Ui<'_>, &P) -> bool + 'static,
    ) -> Result<Self, ScriptError> {
        let index = self.native.element_leaf(name, render)?;
        self.host = self.host.ty::<P>();
        self.leaves.push(Leaf {
            index,
            name: name.into(),
            props: P::name(),
            decode: |input, token| Ok(Box::new((input.field::<P>(0)?, token))),
        });
        Ok(self)
    }

    /// The page defines init, view and update. init determines the local state type.
    pub fn panel<I: tyle::Tyle>(&mut self, source: &str) -> Result<Module, String> {
        self.host = std::mem::take(&mut self.host).ty::<I>();
        let input = I::name();
        let action = A::name();
        self.compile(&format!(
            r#"
{source}
pub fn session(input: {input}) {{
    let mut state = init();
    let mut pending: {action} = yield view(input, state);
    loop {{
        state = update(state, pending);
        let incoming: {action} = yield;
        pending = incoming;
    }}
}}
"#
        ))
    }

    fn compile(&self, source: &str) -> Result<Module, String> {
        let mut sdk = self.host.sdk().map_err(|e| e.to_string())?;
        let action = A::name();
        sdk.push_str(&format!("\nenum Element {{ Column(f32,Vec<Element>), Row(f32,Vec<Element>), Text(str,str), Button(str,str,{action}), Group(Vec<Element>),"));
        for (i, leaf) in self.leaves.iter().enumerate() {
            sdk.push_str(&format!("Native{i}({},{action}),", leaf.props));
        }
        sdk.push_str("}\nimport fn patch(binding:str,value:str);\n");
        for (i, leaf) in self.leaves.iter().enumerate() {
            sdk.push_str(&format!(
                "fn {}(props:{},action:{action})->Element{{.Native{i}(props,action)}}\n",
                leaf.name, leaf.props
            ));
        }
        Module::compile(format!("{sdk}\n{source}")).map_err(|e| format!("{e}\n{sdk}"))
    }

    pub fn take_native(&mut self) -> NativeComponents {
        std::mem::take(&mut self.native)
    }

    pub fn mount(
        &self,
        module: &Module,
        heap: &Heap<'_>,
        root: Value,
    ) -> Result<(Content, Bindings), ScriptError> {
        let mut tree = ContentBuilder::default();
        let mut bindings = Bindings::default();
        module
            .with_schema_cache(|| self.append(module, heap, root, &mut tree, &mut bindings, 0))?;
        Ok((tree.finish()?, bindings))
    }

    fn append(
        &self,
        module: &Module,
        heap: &Heap<'_>,
        v: Value,
        tree: &mut ContentBuilder,
        bindings: &mut Bindings,
        depth: usize,
    ) -> Result<(), ScriptError> {
        if depth >= crate::MAX_DEPTH || tree.count >= crate::MAX_NODES {
            return Err(ScriptError::invalid("element tree limit"));
        }
        let registry = module.registry();
        if Some(v.ty()) != registry.lookup("Element") {
            return Err(ScriptError::invalid("expected Element"));
        }
        let input = Input::new(module, heap, v);
        let tag = input.tag().map_err(ScriptError::entry)?;
        let index = tree.content.tree.nodes.len();
        let site = index as u64;
        let spec = |kind| UiBuilder {
            kind,
            properties: vec![],
        };
        match tag {
            0 | 1 | 4 => {
                if tag != 4 {
                    let gap = input.field::<f32>(0).map_err(ScriptError::entry)?;
                    let mut layout = spec(if tag == 0 {
                        UiKind::Column
                    } else {
                        UiKind::Row
                    });
                    layout.properties.push(UiProperty::Gap(gap));
                    tree.declare(site, layout, true)?;
                } else {
                    tree.count += 1;
                }
                // Resolve the child vector from the verified field layout. Walk
                // borrowed values only during this yield, bounded by ContentBuilder.
                let (offset, ty) = registry
                    .field(v.ty(), tag, usize::from(tag != 4))
                    .ok_or_else(|| ScriptError::invalid("missing children"))?;
                let children = heap
                    .values(v)
                    .map_err(ScriptError::entry)?
                    .get(offset)
                    .filter(|x| x.ty() == ty)
                    .ok_or_else(|| ScriptError::invalid("invalid children"))?;
                for child in heap.values(*children).map_err(ScriptError::entry)? {
                    self.append(module, heap, *child, tree, bindings, depth + 1)?;
                }
                if tag != 4 {
                    tree.close()?
                }
                Ok(())
            }
            2 | 3 => {
                let key = input.field::<&str>(0).map_err(ScriptError::entry)?;
                let label = input.field::<String>(1).map_err(ScriptError::entry)?;
                if !key.is_empty()
                    && (key.len() > 128 || bindings.0.insert(key.into(), index).is_some())
                {
                    return Err(ScriptError::invalid("invalid or duplicate label binding"));
                }
                let kind = if tag == 2 {
                    UiKind::Text { content: label }
                } else {
                    let action =
                        tree.event(Box::new(input.field::<A>(2).map_err(ScriptError::entry)?))?;
                    UiKind::Button { label, action }
                };
                tree.declare(site, spec(kind), false)
            }
            id => {
                let leaf = self
                    .leaves
                    .get(id - 5)
                    .ok_or_else(|| ScriptError::invalid("unknown widget"))?;
                let token =
                    tree.event(Box::new(input.field::<A>(1).map_err(ScriptError::entry)?))?;
                let props = (leaf.decode)(input, token).map_err(ScriptError::entry)?;
                tree.native(false, site, leaf.index, "", props)
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Bindings(HashMap<String, usize>);
impl Bindings {
    pub fn apply(
        &self,
        content: &mut Content,
        heap: &Heap<'_>,
        batch: &HostBatch,
    ) -> Result<usize, Trap> {
        let mut edits = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for command in batch.iter() {
            let [key, value] = command.args else {
                return Err(Trap::SignatureMismatch);
            };
            let index = *self.0.get(heap.as_str(*key)?).ok_or(Trap::Bounds)?;
            let text = heap.as_str(*value)?;
            if command.tag != 1 || !seen.insert(index) || text.len() > 128 {
                return Err(Trap::Bounds);
            }
            label(content, index)?;
            edits.push((index, text));
        }
        let mut changed = 0;
        for (index, text) in edits {
            let target = label(content, index)?;
            if target != text {
                target.clear();
                target.push_str(text);
                changed += 1;
            }
        }
        Ok(changed)
    }
}
fn label(content: &mut Content, index: usize) -> Result<&mut String, Trap> {
    let node = content.tree.nodes.get_mut(index).ok_or(Trap::Bounds)?;
    let Declaration::Builtin(spec, false, None) = &mut node.declaration else {
        return Err(Trap::SignatureMismatch);
    };
    match &mut spec.kind {
        UiKind::Button { label, .. } => Ok(label),
        UiKind::Text { content } => Ok(content),
        _ => Err(Trap::SignatureMismatch),
    }
}

// Exercise the adapter independently of the health page's fixed shape.
#[cfg(feature = "desktop")]
pub(crate) fn check() {
    use tyle::{
        Type, Vm,
        vm::{Frame, Slot, Step},
    };
    #[derive(tyle::Tyle, Clone)]
    enum Choice {
        Accept,
        Reject,
    }
    #[derive(tyle::Tyle)]
    struct Settings {
        title: String,
    }
    Surface::<Choice>::new()
        .panel::<Settings>(
            r#"
        fn init()->bool{false}
        fn view(input:Settings, enabled:bool)->Element{.Text("",input.title)}
        fn update(enabled:bool, choice:Choice)->bool{match choice{.Accept=>true,.Reject=>false}}
    "#,
        )
        .unwrap();
    let surface = Surface::<Choice>::new()
        .button("confirm", |_, _: &String| false)
        .unwrap();
    for invalid in [
        r#"fn view()->Element{confirm(42,.Accept)}"#,
        r#"fn view()->Element{confirm("ok",.Missing)}"#,
        r#"fn view()->Element{.Row(4.0,Vec::<i64>(1))}"#,
    ] {
        assert!(surface.compile(invalid).is_err())
    }
    let module = surface
        .compile(
            r#"
        fn child(k:str)->Element{.Text(k,"before")}
        pub fn view(duplicate:bool)->Element {
            let key=if duplicate {"first"}else{"second"};
            let row:Element=.Row(2.0,Vec::<Element>(child("first"),child(key)));
            .Column(1.0,Vec::<Element>(confirm("OK",.Accept),row))
        }
        pub fn edits(key:str){
            patch("second","updated");
            patch(key,"also updated");
            yield;
        }
    "#,
        )
        .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime
        .grant_batched(module.registry(), "patch", &[Type::Str, Type::Str], 1, 1)
        .unwrap();
    let duplicate = vm.call("view", &[Value::Bool(true)], 1000).unwrap();
    assert!(surface.mount(&module, &vm.runtime.heap, duplicate).is_err());
    let root = vm.call("view", &[Value::Bool(false)], 1000).unwrap();
    let (mut tree, bindings) = surface.mount(&module, &vm.runtime.heap, root).unwrap();
    for (name, expected) in [
        ("unknown", Err(Trap::Bounds)),
        ("second", Err(Trap::Bounds)),
        ("first", Ok(2)),
    ] {
        let args = [vm.runtime.heap.text(name).unwrap()];
        let mut task = vm.task("edits", &args, 1000);
        task.begin_batch(2, 4).unwrap();
        assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
        let result = task
            .finish_batch(|heap, batch| bindings.apply(&mut tree, heap, batch))
            .unwrap();
        assert_eq!(result, expected);
        assert_eq!(
            label(&mut tree, bindings.0["second"]).unwrap(),
            if result.is_ok() { "updated" } else { "before" }
        );
        assert_eq!(
            label(&mut tree, bindings.0["first"]).unwrap(),
            if result.is_ok() {
                "also updated"
            } else {
                "before"
            }
        );
    }
}
