// A restricted, staged compiler for one repeated Plico row. The verified
// template function has no imports or data inputs. Only the binding runs live.
use super::*;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Waker},
};
use tyle::{
    Callback, Module, Tyle, Type, Value, Vm, signals,
    vm::{Frame, Slot},
};

#[path = "component.rs"]
pub mod component;

#[derive(Tyle)]
enum Op {
    Column(i64),
    RepeatRow {
        gap: i64,
        height: i64,
    },
    Label {
        prefix: String,
        separator: String,
        dynamic_row: i64,
        binding: String,
    },
    Button(String),
}

pub struct Template {
    module: Module,
    binding: Callback<(i64,), i64>,
    row: usize,
    pub style: Style,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
}

impl Template {
    pub fn compile(source: &str, rows: usize) -> Result<Self, Box<dyn std::error::Error>> {
        let module = Module::compile([Op::declaration(), source.into()].join("\n"))?;
        let mut slots = vec![Slot::default(); module.slots_for_depth(64).unwrap()];
        let mut frames = vec![Frame::default(); 64];
        let ops = module.function::<(), Vec<Op>>("template")?.call(
            &mut Vm::new(&module, &mut slots, &mut frames),
            (),
            50_000,
        )?;
        Self::from_ops(module, ops, rows, slots, frames)
    }
    fn from_ops(
        module: Module,
        ops: Vec<Op>,
        rows: usize,
        slots: Vec<Slot>,
        frames: Vec<Frame>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let [
            Op::Column(column),
            Op::RepeatRow { gap, height },
            Op::Label {
                prefix,
                separator,
                dynamic_row,
                binding,
            },
            Op::Button(button),
        ] = ops.as_slice()
        else {
            return Err("expected Column, RepeatRow, Label, Button".into());
        };
        let row = usize::try_from(*dynamic_row)?;
        if row >= rows
            || !(1..=4096).contains(height)
            || ![column, gap].iter().all(|v| (0..=4096).contains(*v))
        {
            return Err("invalid template dimensions or binding index".into());
        }
        let binding = module.function::<(i64,), i64>(binding)?;
        let style = Style {
            column: *column as f32,
            gap: *gap as f32,
            height: *height as f32,
            prefix: prefix.clone(),
            separator: separator.clone(),
            button: button.clone(),
        };
        Ok(Self {
            module,
            binding,
            style,
            row,
            slots,
            frames,
        })
    }
    pub fn update(&mut self, list: &mut Retained, revision: i64) {
        if revision == 0 {
            list.values.fill(0);
            list.versions.fill(0);
        }
        let mut vm = Vm::new(&self.module, &mut self.slots, &mut self.frames);
        let value = self.binding.call(&mut vm, (revision,), 1000).unwrap();
        list.values[self.row] = value;
        list.versions[self.row / BLOCK] = revision;
    }
}

type Patches = Arc<Mutex<Vec<(usize, i64)>>>;
pub struct Signals {
    runner: Pin<Box<dyn Future<Output = ()>>>,
    patches: Patches,
}
impl Signals {
    pub fn compile(rows: i64) -> Result<Self, tyle::Diagnostic> {
        let module = signals::compile(include_str!("template_signal.tyl"))?;
        let patches = Patches::default();
        let sink = patches.clone();
        // Keep the VM and its borrowed workspace alive between frames.
        let runner = Box::pin(async move {
            let mut slots = vec![Slot::default(); module.slots_for_depth(64).unwrap()];
            let mut frames = vec![Frame::default(); 64];
            let runtime = tyle::Runtime::new(tyle::vm::Limits {
                bytes: 128 << 20,
                objects: 400000,
                ..Default::default()
            });
            let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, runtime);
            vm.runtime.heap.enable_incremental_gc();
            vm.set_auto_gc(true);
            vm.runtime.grant(
                "patch",
                &[Type::I64, Type::I64],
                Type::Bool,
                10,
                move |_, args| {
                    let [Value::I64(row), Value::I64(value)] = args else {
                        return Err(tyle::Trap::SignatureMismatch);
                    };
                    if !(0..rows).contains(row) {
                        return Err(tyle::Trap::Bounds);
                    }
                    sink.lock().unwrap().push((*row as usize, *value));
                    Ok(Value::Bool(true))
                },
            );
            let mut vm = signals::ReactiveVm::new(vm, 22000).unwrap();
            let handle = vm.call("mount", &[Value::I64(rows)], 500_000_000).unwrap();
            let first = vm.persist(handle).unwrap();
            for revision in 1.. {
                let mut pause = true;
                std::future::poll_fn(|_| {
                    if std::mem::take(&mut pause) {
                        std::task::Poll::Pending
                    } else {
                        std::task::Poll::Ready(())
                    }
                })
                .await;
                if vm.heap().compaction_pending() {
                    vm.collect(&[]).unwrap();
                }
                assert_eq!(
                    vm.call("change", &[*first, Value::I64(revision)], 1_000_000),
                    Ok(Value::I64(revision))
                );
            }
        });
        Ok(Self { runner, patches })
    }
    pub fn update(&mut self, list: &mut Retained, revision: i64) {
        assert!(
            self.runner
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        let mut edits = self.patches.lock().unwrap();
        assert_eq!(
            edits.len(),
            if revision == 0 { list.values.len() } else { 1 }
        );
        for (row, value) in edits.drain(..) {
            if revision != 0 {
                assert_eq!(row, 0);
            }
            list.values[row] = value;
            list.versions[row / BLOCK] = revision;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCRIPT: &str = include_str!("template.tyl");

    #[test]
    fn compile_static_styles_and_patch_only_the_bound_block() {
        let variant = SCRIPT
            .replace("Item ", "Task ")
            .replace("Open", "Edit")
            .replace("dynamic_row: 0", "dynamic_row: 65")
            .replace("    revision\n", "    revision + 7\n");
        let mut plan = Template::compile(&variant, 128).unwrap();
        assert_eq!(plan.style.prefix, "Task ");
        assert_eq!(plan.style.button, "Edit");
        let mut list = Retained::new(128);
        plan.update(&mut list, 0);
        plan.update(&mut list, 2);
        assert_eq!(list.values[65], 9);
        assert_eq!(list.values.iter().sum::<i64>(), 9);
        assert_eq!(list.versions, [0, 2]);
    }

    #[test]
    fn reject_bad_templates_before_the_window_opens() {
        for invalid in [
            SCRIPT.replace("Column(2)", "Button(\"wrong\")"),
            SCRIPT.replace("gap: 4", "gap: -1"),
            SCRIPT.replace("dynamic_row: 0", "dynamic_row: 1000"),
            SCRIPT.replace("\"counter\"", "\"missing\""),
            SCRIPT.replace("\"counter\"", "\"template\""),
        ] {
            assert!(Template::compile(&invalid, 1000).is_err());
        }
    }
}
