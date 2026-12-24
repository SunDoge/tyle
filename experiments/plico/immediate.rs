// Fixed-layout Plico extension. UI declarations are type-checked, not replayed
// as calls to the stubs below. Only numeric bindings and click bodies run.
use super::*;
use std::fmt::Write;
use tyle::Trap;

const API: &str = r#"
#[trailing] fn column(gap:i64, #[noescape] body:fn()) { body(); }
#[trailing] fn row(gap:i64, height:i64, #[noescape] body:fn()) { body(); }
struct Label {}
struct Button {}
struct Response {}
fn text(label:str)->Label {Label{}}
fn button(label:str)->Button {Button{}}
impl Label {fn show(self) {}}
impl Button {fn show(self)->Response {Response{}}}
impl Response {fn clicked(self)->bool {false}}
import fn selected(item:i64);
"#;
const SELECTED: u32 = 1;

pub(super) fn receiver<'a>(e: &'a Expr<'a>, method: &str) -> Check<&'a Expr<'a>> {
    if let E::Method(src, n, args) = &e.kind
        && n.text == method
        && args.is_empty()
    {
        return Ok(src);
    }
    Err(invalid(
        e.span,
        "expected an Immediate show()/clicked() chain",
    ))
}

pub(super) fn interaction<'a>(
    s: &'a Stmt<'a>,
    index: &str,
) -> Check<(&'a Expr<'a>, Option<String>)> {
    let S::If(test, yes, no) = &s.kind else {
        return Err(invalid(s.span, "expected an if clicked() block"));
    };
    let call = one(yes, s.span)?;
    if no.is_empty()
        && let E::Call(name, args) = &call.kind
        && let [arg] = args.as_slice()
    {
        named(arg, index)?;
        return Ok((
            receiver(receiver(test, "clicked")?, "show")?,
            Some(name.to_string()),
        ));
    }
    Err(invalid(
        s.span,
        "expected one click action taking the row index",
    ))
}

// Slot index is implicit in the flat binding array. Each entry is a
// specialized TEXT patch; no tag tests or property-name lookups at runtime.
struct TextI64 {
    row: u32,
}
enum Kernel {
    Scalar(Callback<(i64, i64), i64>),
    Dense,
}

pub(crate) struct Immediate {
    module: Module,
    runtime: Option<tyle::Runtime<'static>>,
    style: Style,
    kernel: Kernel,
    action: Callback<(i64,), ()>,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
    bindings: Vec<TextI64>,
    current: Vec<i64>,
    previous: Vec<i64>,
    labels: Vec<String>,
    clicks: Vec<u32>,
    pub selected: Option<i64>,
    versions: Vec<u64>,
}

impl Immediate {
    pub fn compile(source: &str, rows: usize) -> Result<Self, Box<dyn std::error::Error>> {
        if !(1..=10000).contains(&rows) {
            return Err("row limit".into());
        }
        let mut compiler = Compiler::default();
        compiler.register(Component::new(move |f| extract(f, rows, true)))?;
        let src = format!("{source}\n{API}");
        let (mut module, mut artifacts) = compiler.compile(&src)?;
        let Layout {
            style,
            dynamic,
            binding,
            action,
        } = artifacts
            .take::<Component<Layout>>("list")
            .ok_or("missing list")?;
        let count = dynamic.len();
        // Specialize a scalar return for one binding. For a dynamic prefix
        // compile one Tyle loop instead of crossing into the VM per row.
        if count > 1 {
            let loop_fn = format!(
                "pub fn collect_values(revision:i64)->Vec<i64>{{(0..{count}).map(|i| {binding}(i,revision)).collect()}}"
            );
            module = compiler.compile(format!("{src}\n{loop_fn}"))?.0;
        }
        let module = Module::from_verified(module);
        let kernel = if count == 1 {
            Kernel::Scalar(module.function(&binding)?)
        } else {
            Kernel::Dense
        };
        let action = module.function(&action.ok_or("missing handler")?)?;
        let mut runtime = tyle::Runtime::default();
        runtime.grant_batched(module.registry(), "selected", &[Type::I64], 1, SELECTED)?;
        Ok(Self {
            runtime: Some(runtime),
            action,
            style,
            kernel,
            slots: vec![Slot::default(); module.slots_for_depth(64).ok_or("slot limit")?],
            frames: vec![Frame::default(); 64],
            module,
            bindings: dynamic.map(|row| TextI64 { row: row as u32 }).collect(),
            current: vec![0; count],
            previous: vec![0; count],
            labels: Vec::with_capacity(rows),
            clicks: Vec::with_capacity(rows),
            selected: None,
            versions: vec![0; rows.div_ceil(BLOCK)],
        })
    }

    fn update(&mut self, rows: usize, revision: i64) -> Result<usize, Trap> {
        let mut vm = Vm::with_runtime(
            &self.module,
            &mut self.slots,
            &mut self.frames,
            self.runtime.take().unwrap(),
        );
        let result = (|| {
            match &self.kernel {
                Kernel::Scalar(f) => {
                    self.current[0] = f
                        .call(&mut vm, (self.bindings[0].row as i64, revision), 1000)
                        .map_err(|e| e.trap)?
                }
                Kernel::Dense => {
                    let vector = vm
                        .call("collect_values", &[Value::I64(revision)], 1_000_000)
                        .map_err(|e| e.trap)?;
                    let values = vm.runtime.heap.values(vector)?;
                    if values.len() != self.current.len() {
                        return Err(Trap::Bounds);
                    }
                    for (slot, value) in self.current.iter_mut().zip(values) {
                        let Value::I64(n) = value else {
                            return Err(Trap::SignatureMismatch);
                        };
                        *slot = *n;
                    }
                }
            }
            Ok(())
        })();
        self.runtime = Some(vm.runtime);
        result?;
        let mount = self.labels.is_empty();
        if mount {
            let mut dynamic = self.bindings.iter().peekable();
            for i in 0..rows {
                let mut label = String::new();
                if dynamic.next_if(|b| b.row as usize == i).is_none() {
                    format_label(&mut label, &self.style, i, 0);
                }
                self.labels.push(label);
            }
        }
        let mut patches = 0;
        for (slot, b) in self.bindings.iter().enumerate() {
            if mount || self.current[slot] != self.previous[slot] {
                let row = b.row as usize;
                format_label(&mut self.labels[row], &self.style, row, self.current[slot]);
                self.versions[row / BLOCK] += 1;
                patches += 1;
            }
        }
        std::mem::swap(&mut self.current, &mut self.previous);
        Ok(patches)
    }

    fn dispatch(&mut self) -> Result<(), Trap> {
        if self.clicks.is_empty() {
            return Ok(());
        }
        let mut vm = Vm::new(&self.module, &mut self.slots, &mut self.frames);
        vm.runtime.grant_batched(
            self.module.registry(),
            "selected",
            &[Type::I64],
            1,
            SELECTED,
        )?;
        vm.runtime
            .begin_batch(self.clicks.len(), self.clicks.len())?;
        for row in self.clicks.drain(..) {
            self.action
                .call(&mut vm, (row as i64,), 1000)
                .map_err(|e| e.trap)?;
        }
        vm.runtime.finish_batch(|_, batch| {
            for cmd in batch.iter() {
                let (SELECTED, [Value::I64(row)]) = (cmd.tag, cmd.args) else {
                    return Err(Trap::SignatureMismatch);
                };
                self.selected = Some(*row);
            }
            Ok(())
        })?
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, rows: usize, revision: i64, memo: bool) {
        self.update(rows, revision).unwrap();
        let style = &self.style;
        self.clicks.clear();
        column().gap(style.column).key(0i64).show(ui, |ui| {
            for (block, labels) in self.labels.chunks(BLOCK).enumerate() {
                let mut draw = |ui: &mut Ui<'_>| {
                    for (offset, label) in labels.iter().enumerate() {
                        let i = (block * BLOCK + offset) as i64;
                        row()
                            .gap(style.gap)
                            .height(style.height)
                            .key(3 * i + 1)
                            .show(ui, |ui| {
                                text(label.as_str()).key(3 * i + 2).show(ui);
                                if button(style.button.as_str())
                                    .key(3 * i + 3)
                                    .show(ui)
                                    .clicked()
                                {
                                    self.clicks.push(i as u32);
                                }
                            });
                    }
                };
                if memo {
                    ui.memo(self.versions[block], draw);
                } else {
                    draw(ui);
                }
            }
        });
        self.dispatch().unwrap();
    }
}
fn format_label(out: &mut String, s: &Style, i: usize, value: i64) {
    out.clear();
    write!(out, "{}{i}{}{value}", s.prefix, s.separator).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use plico_tree::TreeTester;
    const SRC: &str = include_str!("immediate.tyl");
    #[test]
    fn sparse_dense_and_static() {
        for (src, n) in [
            (SRC.to_owned(), 1),
            (
                SRC.replace("item == 0 { counter", "item < 1000 { counter"),
                1000,
            ),
        ] {
            let mut plan = Immediate::compile(&src, 1000).unwrap();
            assert_eq!(plan.update(1000, 0).unwrap(), n);
            assert_eq!(plan.update(1000, 0).unwrap(), 0);
            assert_eq!(plan.update(1000, 42).unwrap(), 1);
            for (i, label) in plan.labels.iter().enumerate() {
                assert_eq!(label, &format!("Item {i}: {}", if i == 0 { 42 } else { 0 }));
            }
            assert_eq!(plan.versions[0], if n == 1 { 2 } else { 65 });
        }
    }
    struct Test(Immediate, bool);
    impl TreeView for Test {
        fn show(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui, 1, 7, self.1);
        }
    }
    #[test]
    fn dense_rows_keep_their_own_values_and_only_dirty_changed_blocks() {
        let src = SRC
            .replace("item == 0 { counter", "item < 130 { counter")
            .replace(
                "if item == 0 { revision } else { 0 }",
                "if item < 64 { item } else { item + revision }",
            );
        let mut plan = Immediate::compile(&src, 200).unwrap();
        assert_eq!(plan.update(200, 1).unwrap(), 130);
        let versions = plan.versions.clone();
        assert_eq!(plan.update(200, 2).unwrap(), 66);
        assert_eq!(plan.versions[0], versions[0]);
        assert_eq!(plan.versions[3], versions[3]);
        assert_eq!(plan.labels[63], "Item 63: 63");
        assert_eq!(plan.labels[64], "Item 64: 66");
        assert_eq!(plan.labels[129], "Item 129: 131");
        assert_eq!(plan.labels[130], "Item 130: 0");
    }
    #[test]
    fn changed_binding_and_rejected_input() {
        let changed = SRC
            .replace("== 0", "== 65")
            .replace("Open", "Inspect")
            .replace("Item ", "Row ");
        let mut plan = Immediate::compile(&changed, 1000).unwrap();
        plan.update(1000, 5).unwrap();
        assert_eq!(plan.labels[65], "Row 65: 5");
        assert_eq!(plan.style.button, "Inspect");
        assert_eq!(plan.versions[0], 0);
        assert_eq!(plan.versions[1], 1);
        for invalid in [
            SRC.replace("open(item);", "open(item + 1);"),
            SRC.replace("column(2)", "column(rows)"),
            SRC.replace("== 0", "== 1000"),
        ] {
            assert!(Immediate::compile(&invalid, 1000).is_err());
        }
    }
    #[test]
    fn click_reaches_script_once() {
        for memo in [false, true]
            .into_iter()
            .filter(|m| !*m || cfg!(feature = "interactive-memo"))
        {
            let mut t = TreeTester::new(Test(Immediate::compile(SRC, 1).unwrap(), memo));
            assert!(t.find("Item 0: 7").is_some());
            t.frame();
            t.click_button("Open");
            assert_eq!(t.view().0.selected, Some(1), "memo={memo}");
            t.view_mut().0.selected = None;
            t.frame();
            assert_eq!(t.view().0.selected, None);
        }
    }
}
