// Include inside plico-tyle's content module in an isolated benchmark build.
// The script declares the complete tree once. Each effect then replaces only
// its text payload. Plico's normal Content::show still visits every node.
use std::{
    cell::RefCell,
    future::{Future, poll_fn},
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use tyle::{
    Trap, Type, Value, Vm,
    signals::ReactiveVm,
    vm::{Frame, Slot},
};

const SOURCE: &str = r#"
import fn replace_label(index:i64,label:str)->bool;
fn observe(index:i64,value:Signal<i64>){
    let _=effect([index,value] || {
        let _=replace_label(index,"Item ${index}: ${value.get()}");
    });
}
fn row_value(first:Signal<i64>,i:i64)->Signal<i64>{
    if i==0{return first;}
    signal(0)
}
fn mount()->Signal<i64>{
    let first=signal(0);
    column().gap(2.0).show() {
        for item in 0..1000 {
            keyed("${item}") {
                row().gap(4.0).height(24.0).show() {
                    observe(item,row_value(first,item));
                    text("").show();
                    button("Open","open").show();
                };
            };
        }
    };
    first
}
fn change(first:Signal<i64>)->i64{
    first.update([] |v| v+1);
    first.get()
}
"#;

pub struct SignalView {
    runner: Pin<Box<dyn Future<Output = ()>>>,
    content: Rc<RefCell<Content>>,
    committed: u64,
}

impl SignalView {
    pub fn mount() -> Result<Self, ScriptError> {
        let module = crate::compile_module(SOURCE, "")?;
        let content = Rc::new(RefCell::new(Content::default()));
        let target = content.clone();
        let runner = Box::pin(async move {
            let mut slots = vec![Slot::default(); module.slots_for_depth(MAX_DEPTH).unwrap()];
            let mut frames = vec![Frame::default(); MAX_DEPTH];
            let mut vm = Vm::new(&module, &mut slots, &mut frames);
            vm.runtime.heap.enable_incremental_gc();
            vm.set_auto_gc(true);
            let bindings = crate::bindings::Bindings::new(&module, &mut vm.runtime).unwrap();
            let patches = Arc::new(Mutex::new(Vec::new()));
            let out = patches.clone();
            vm.runtime.grant(
                "replace_label",
                &[Type::I64, Type::Str],
                Type::Bool,
                10,
                move |h, a| {
                    let Value::I64(index) = a[0] else {
                        return Err(Trap::SignatureMismatch);
                    };
                    if !(0..1000).contains(&index) {
                        return Err(Trap::Bounds);
                    }
                    out.lock()
                        .unwrap()
                        .push((index as usize, h.as_str(a[1])?.to_owned()));
                    Ok(Value::Bool(true))
                },
            );
            let mut vm = ReactiveVm::new(vm, 2048).unwrap();
            bindings.begin().unwrap();
            let first = module
                .with_schema_cache(|| vm.call("mount", &[], 50_000_000))
                .unwrap();
            let first = vm.persist(first).unwrap();
            let tree = bindings.finish().unwrap();
            let labels: Vec<_> = tree
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| matches!(n.declaration.kind, UiKind::Text { .. }).then_some(i))
                .collect();
            assert_eq!(labels.len(), 1000);
            *target.borrow_mut() = tree;
            for revision in 0.. {
                // Include maintenance in show time. The first signal is persisted,
                // and ReactiveVm holds all registered nodes through GC roots.
                if vm.heap().compaction_pending() {
                    vm.collect(&[]).unwrap();
                }
                if revision > 0 {
                    assert_eq!(
                        vm.call("change", &[*first], 1_000_000),
                        Ok(Value::I64(revision))
                    );
                }
                {
                    let mut content = target.borrow_mut();
                    let mut edits = patches.lock().unwrap();
                    assert_eq!(edits.len(), if revision == 0 { 1000 } else { 1 });
                    for (row, text) in edits.drain(..) {
                        if revision > 0 {
                            assert_eq!(row, 0);
                        }
                        assert_eq!(
                            text,
                            format!("Item {row}: {}", if row == 0 { revision } else { 0 })
                        );
                        content.nodes[labels[row]].declaration.kind =
                            UiKind::Text { content: text };
                    }
                }
                let mut once = true;
                poll_fn(|_| {
                    if std::mem::take(&mut once) {
                        Poll::Pending
                    } else {
                        Poll::Ready(())
                    }
                })
                .await;
            }
        });
        Ok(Self {
            runner,
            content,
            committed: 0,
        })
    }
    pub fn committed_frames(&self) -> u64 {
        self.committed
    }
}

impl TreeView for SignalView {
    fn show(&mut self, ui: &mut Ui<'_>) {
        assert!(
            self.runner
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        self.committed += 1;
        self.content.borrow().show(ui, &mut None);
        ui.request_animation_frame();
    }
}
