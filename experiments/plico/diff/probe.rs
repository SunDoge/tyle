// Experimental TreeTester driver, included only in the private build.
use crate::{Bindings, Content, FUEL, MAX_DEPTH, NativeComponents};
use plico_tree::{TreeTester, TreeView, prelude::*};
use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering::Relaxed},
    },
    time::Instant,
};
use tyle::{
    Module, Tyle, Value, Vm,
    vm::{Frame, Slot, Step, Type},
};

#[derive(Clone, Tyle)]
enum Action {
    Refresh,
    Select(i64),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    RustFull,
    TyleFull,
    TyleAll,
    RustDiff,
    TyleDiff,
    Exchange,
    Element,
}
impl Mode {
    fn exchanges(self) -> bool {
        matches!(self, Self::Exchange | Self::Element)
    }
    fn full(self) -> bool {
        matches!(self, Self::RustFull | Self::TyleFull)
    }
    fn local(self) -> bool {
        matches!(self, Self::TyleFull | Self::TyleAll | Self::TyleDiff)
    }
    fn compile(self, n: usize) -> Module {
        if self == Self::Element {
            let source = include_str!("element.tyl");
            return surface().panel::<i64>(source).unwrap();
        }
        let (input, init, update) = if self == Self::Exchange {
            ("", "", "")
        } else if self.local() {
            (
                "import fn read_event()->i64;",
                "let mut selected=0; let mut refreshed=0;",
                "let ev=read_event(); if ev == -1 { refreshed+=1; } else { selected=ev; }",
            )
        } else {
            (
                "import fn read_selected()->i64; import fn read_refreshed()->i64;",
                "let mut selected=read_selected(); let mut refreshed=read_refreshed();",
                "selected=read_selected(); refreshed=read_refreshed();",
            )
        };
        let commit = if self.full() {
            "build_page(selected, refreshed);"
        } else if self == Self::TyleAll {
            r#"for j in 0..ROWS { patch(j,row_caption(j,refreshed)); }
               patch(ROWS,"Selected ${selected}");"#
        } else {
            r#"if refreshed!=old_refreshed { patch(0,row_caption(0,refreshed)); }
               if selected!=old_selected { patch(ROWS,"Selected ${selected}"); }"#
        };
        let patch = if self.full() {
            ""
        } else {
            "import fn patch(binding:i64,value:str);"
        };
        let template = include_str!("health.tyl");
        let source = if self == Self::Exchange {
            let (page, _) = template.split_once("pub fn view()").unwrap();
            format!("{page}{}", include_str!("exchange.tyl"))
        } else {
            template.to_owned()
        }
        .replace("INPUT", &format!("{input} {patch}"))
        .replace("INITIAL", init)
        .replace("UPDATE", update)
        .replace("COMMIT", commit)
        .replace("ROWS", &n.to_string());
        components(self)
            .compile_module::<()>(&source)
            .unwrap_or_else(|e| panic!("{self:?} {e}\n{source}"))
    }
}
#[derive(Tyle)]
struct RefreshButton {
    label: String,
}
fn surface() -> crate::content::surface::Surface<Action> {
    crate::content::surface::Surface::new()
        .button("refresh_button", |ui, p: &RefreshButton| {
            button(&p.label).show(ui).clicked()
        })
        .unwrap()
}
fn components(mode: Mode) -> NativeComponents {
    if mode == Mode::Element {
        return surface().take_native();
    }
    let mut native = NativeComponents::default()
        .with_events::<Action>()
        .unwrap()
        .without_auto_memo();
    native
        .register("refresh_button", |ui, token: &String| {
            button("Refresh").show(ui).clicked().then(|| token.clone())
        })
        .unwrap();
    native
}
#[cfg(feature = "memory")]
#[global_allocator]
static ALLOC: &stats_alloc::StatsAlloc<std::alloc::System> = &stats_alloc::INSTRUMENTED_SYSTEM;
#[derive(Default, Clone, Copy)]
struct Mark {
    allocated: i64,
    live: i64,
}
fn memory() -> Mark {
    #[cfg(feature = "memory")]
    {
        let stats = ALLOC.stats();
        Mark {
            allocated: stats.bytes_allocated as i64,
            live: stats.bytes_allocated as i64 - stats.bytes_deallocated as i64,
        }
    }
    #[cfg(not(feature = "memory"))]
    Mark::default()
}

#[derive(Clone, Copy)]
struct Sample {
    wall: u128,
    declaration: u128,
    bytes: i64,
    live: i64,
}
struct View<F> {
    prepare: F,
    content: Content,
    native: NativeComponents,
    pending: Option<Action>,
    commits: usize,
    mounts: usize,
    clicks: usize,
    ns: u128,
}
impl<F: FnMut(&mut Content, Option<Action>)> TreeView for View<F> {
    fn show(&mut self, ui: &mut Ui<'_>) {
        self.mounts += 1;
        if self.commits == 0 || self.pending.is_some() {
            let t = Instant::now();
            (self.prepare)(&mut self.content, self.pending.take());
            self.ns += t.elapsed().as_nanos();
            self.commits += 1;
        }
        let mut events = vec![];
        self.content.show(ui, &mut self.native, &mut events);
        for key in events {
            assert!(
                self.pending
                    .replace(self.content.resolve(&key).unwrap())
                    .is_none()
            );
            self.clicks += 1;
        }
        if self.pending.is_some() || !cfg!(feature = "desktop") {
            ui.request_animation_frame();
        }
    }
}

fn driver<'a>(
    module: &'a Module,
    vm: &'a mut Vm<'_, '_>,
    native: &NativeComponents,
    mode: Mode,
    args: &'a [Value; 1],
    reps: usize,
) -> impl FnMut(&mut Content, Option<Action>) + 'a {
    let [Value::I64(rows)] = *args else {
        unreachable!()
    };
    let rows = usize::try_from(rows).unwrap();
    vm.runtime.heap.enable_incremental_gc();
    vm.set_auto_gc(true);
    // Single UI thread; only one writer, no concurrent model mutation.
    let selected = Arc::new(AtomicI64::new(0));
    let refreshed = Arc::new(AtomicI64::new(0));
    let inbox = Arc::new(AtomicI64::new(-2));
    let mut read = |name: &str, cell: &Arc<AtomicI64>| {
        let value = cell.clone();
        vm.runtime.grant(name, &[], Type::I64, 1, move |_, _| {
            Ok(Value::I64(value.load(Relaxed)))
        });
    };
    let action_type = Action::ty(module.registry()).unwrap();
    let mut counts = if mode.exchanges() {
        (0..rows as i64).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if mode.local() {
        read("read_event", &inbox)
    } else if !mode.exchanges() {
        read("read_selected", &selected);
        read("read_refreshed", &refreshed);
    }
    let elements = (mode == Mode::Element).then(surface);
    let mut labels = crate::content::surface::Bindings::default();
    if !mode.full() {
        vm.runtime
            .grant_batched(
                module.registry(),
                "patch",
                &[
                    if elements.is_some() {
                        Type::Str
                    } else {
                        Type::I64
                    },
                    Type::Str,
                ],
                1,
                1,
            )
            .unwrap();
    }
    let bindings = elements
        .is_none()
        .then(|| Bindings::new(module, &mut vm.runtime, native).unwrap());
    let mut cache = crate::memo::MemoCache::default();
    let mut task = vm.task(
        if elements.is_some() {
            "session"
        } else {
            "view"
        },
        if elements.is_some() { args } else { &[] },
        FUEL,
    );
    let mut transaction = 0;
    let prepare = move |content: &mut Content, event: Option<Action>| {
        // Audit only the discarded warm-up in the allocator build. A full
        // declaration always carries every button caption and the summary.
        let audit = if cfg!(feature = "memory") && reps == 2 {
            let phase = match transaction {
                1 => Some("update"),
                5 => Some("select"),
                7 => Some("repeat"),
                _ => None,
            };
            transaction += 1;
            phase
        } else {
            None
        };
        let full = event.is_none() || mode.full();
        let mut needs_count = false;
        if mode.exchanges() {
            if let Some(action) = event {
                assert_eq!(task.input_type(), Some(action_type));
                // Action::ty checks variant order and payloads against the derived schema.
                let fields = match action {
                    Action::Refresh => {
                        counts[0] += 1;
                        needs_count = true;
                        [0, 0]
                    }
                    Action::Select(i) if (0..rows as i64).contains(&i) => [1, i],
                    _ => panic!("invalid category"),
                };
                let reply = task
                    .import_inline(action_type, |slot, _| Ok(Value::I64(fields[slot])))
                    .unwrap();
                task.send(reply).unwrap();
            }
        } else if let Some(ev) = event {
            let code = match ev {
                Action::Refresh => -1,
                Action::Select(i) if (0..rows as i64).contains(&i) => i,
                _ => panic!("invalid category"),
            };
            if mode.local() {
                inbox.store(code, Relaxed)
            } else if code == -1 {
                refreshed.fetch_add(1, Relaxed);
            } else {
                selected.store(code, Relaxed)
            }
        }
        if full {
            if let Some(bindings) = &bindings {
                bindings.begin(&cache).unwrap()
            }
        } else {
            task.begin_batch(rows + 1, 2 * (rows + 1)).unwrap()
        }
        // The request is an intermediate suspension. Keep the batch open
        // and share one fuel allowance with the rest of this update.
        let mut step = module
            .with_schema_cache(|| task.resume(FUEL))
            .unwrap()
            .unwrap();
        let mut reads = 0;
        if mode.exchanges() {
            while let Step::Yielded(Some(Value::I64(index))) = step {
                assert_eq!(task.input_type(), Some(Type::I64));
                let index = usize::try_from(index).expect("negative count index");
                let count = counts.get(index).expect("unknown count");
                task.send(Value::I64(*count)).unwrap();
                reads += 1;
                step = module
                    .with_schema_cache(|| task.resume(FUEL))
                    .unwrap()
                    .unwrap();
            }
            assert_eq!(reads, usize::from(needs_count));
        }
        if let (Some(surface), true) = (&elements, full) {
            let Step::Yielded(Some(root)) = step else {
                panic!("expected Element")
            };
            (*content, labels) = surface.mount(module, &task.runtime().heap, root).unwrap();
        } else {
            assert_eq!(step, Step::Yielded(None));
        }
        assert_eq!(task.input_type(), mode.exchanges().then_some(action_type));
        if full {
            if let Some(bindings) = &bindings {
                *content = bindings.finish(&mut cache).unwrap();
            }
            if let Some(phase) = audit {
                let bytes = content.caption_bytes(rows);
                println!("transfer,{rows},{mode:?},{phase},{},{bytes}", rows + 1);
            }
        } else {
            let changed = task
                .finish_batch(|heap, commands| {
                    if let Some(phase) = audit {
                        let count = commands.iter().count();
                        let bytes: usize = commands
                            .iter()
                            .map(|c| heap.as_str(c.args[1]).unwrap().len())
                            .sum();
                        assert_eq!(
                            count,
                            if mode == Mode::TyleAll {
                                rows + 1
                            } else {
                                usize::from(phase != "repeat")
                            }
                        );
                        println!("transfer,{rows},{mode:?},{phase},{count},{bytes}");
                    }
                    if elements.is_some() {
                        labels.apply(content, heap, commands)
                    } else {
                        content.apply_labels(rows, heap, commands)
                    }
                })
                .unwrap()
                .unwrap();
            assert!(changed <= 1);
        }
        task.reset_fuel_at_yield(FUEL).unwrap();
    };
    prepare
}

type Data = [Vec<Sample>; 6];
fn trial(module: &Module, mode: Mode, rows: usize, samples: &mut Data, reps: usize) {
    let base = memory();
    let start = Instant::now();
    let mut slots = vec![Slot::default(); module.slots_for_depth(MAX_DEPTH).unwrap()];
    let mut frames = vec![Frame::default(); MAX_DEPTH];
    let mut vm = Vm::new(module, &mut slots, &mut frames);
    let native = components(mode);
    let args = [Value::I64(rows as i64)];
    let prepare = driver(module, &mut vm, &native, mode, &args, reps);
    let mut ui = TreeTester::new(View {
        prepare,
        native,
        content: Content::default(),
        pending: None,
        commits: 0,
        mounts: 0,
        clicks: 0,
        ns: 0,
    });
    let wall = start.elapsed().as_nanos();
    let end = memory();
    samples[0].push(Sample {
        wall,
        declaration: ui.view().ns,
        bytes: end.allocated - base.allocated,
        live: end.live - base.live,
    });
    ui.view_mut().content.check_labels(rows, 0, 0);
    assert!(ui.has_text("Selected 0"));
    if reps == 2 && mode == Mode::TyleDiff {
        reject_partial_commit(&mut ui.view_mut().content, rows);
    }
    for (phase, series) in samples.iter_mut().enumerate().skip(1) {
        for k in 0..reps {
            let before = memory();
            let v = ui.view();
            let (calls, ns, clicks, mounts) = (v.commits, v.ns, v.clicks, v.mounts);
            let t = Instant::now();
            match phase {
                1 => ui.frame(),
                2 => {
                    ui.view_mut().pending = Some(Action::Refresh);
                    ui.frame();
                }
                3 => ui.click_button("Refresh"),
                4 => ui.click_button(if k % 2 == 0 {
                    "Category 1: 1"
                } else {
                    "Category 2: 2"
                }),
                5 => ui.click_button("Category 2: 2"),
                _ => unreachable!(),
            }
            let wall = t.elapsed().as_nanos();
            let after = memory();
            let v = ui.view();
            assert_eq!(v.commits - calls, usize::from(phase > 1));
            assert_eq!(v.clicks - clicks, usize::from(phase >= 3));
            assert!(v.mounts > mounts);
            assert!(v.pending.is_none());
            series.push(Sample {
                wall,
                declaration: v.ns - ns,
                bytes: after.allocated - before.allocated,
                live: after.live - before.live,
            });
        }
        let count = match phase {
            1 => 0,
            2 => reps,
            _ => 2 * reps,
        };
        let choice = if phase >= 4 { 2 } else { 0 };
        ui.view_mut()
            .content
            .check_labels(rows, choice, count as i64);
        assert!(ui.has_text(&format!("Selected {choice}")));
    }
}

fn report(mode: Mode, n: usize, data: &mut Data) {
    for (phase, s) in ["mount", "idle", "update", "refresh", "select", "repeat"]
        .into_iter()
        .zip(data)
    {
        let len = s.len();
        if cfg!(feature = "memory") {
            s.sort_unstable_by_key(|x| x.bytes);
            let bytes = s[len / 2].bytes;
            s.sort_unstable_by_key(|x| x.live);
            println!("{n},{mode:?},{phase},{len},{bytes},{}", s[len / 2].live);
        } else {
            s.sort_unstable_by_key(|x| x.wall);
            let median = s[len / 2].wall;
            let tail = s[(len * 95).div_ceil(100) - 1].wall;
            s.sort_unstable_by_key(|x| x.declaration);
            println!(
                "time,{n},{mode:?},{phase},{len},{median},{tail},{}",
                s[len / 2].declaration
            );
        }
    }
}

pub fn run() {
    let modes = [
        Mode::RustFull,
        Mode::TyleFull,
        Mode::TyleAll,
        Mode::RustDiff,
        Mode::TyleDiff,
        Mode::Exchange,
        Mode::Element,
    ];
    for (n, reps) in [(5, 40), (100, 20), (1000, 10)] {
        let modules = modes.map(|m| m.compile(n));
        let mut results = modes.map(|_| std::array::from_fn(|_| Vec::with_capacity(512)));
        let rounds = if cfg!(feature = "memory") { 3 } else { 10 };
        for round in 0..=rounds {
            for i in 0..modes.len() {
                let j = (i + round) % modes.len();
                trial(
                    &modules[j],
                    modes[j],
                    n,
                    &mut results[j],
                    if round == 0 { 2 } else { reps },
                );
            }
            if round == 0 {
                for set in &mut results {
                    for samples in set {
                        samples.clear()
                    }
                }
            }
        }
        for (mode, series) in modes.into_iter().zip(&mut results) {
            report(mode, n, series);
        }
    }
}

// A late invalid binding must not make the earlier write visible.
fn reject_partial_commit(content: &mut Content, rows: usize) {
    let module = Module::compile(
        r#"
        import fn patch(binding:i64,value:str);
        pub fn run(){patch(0,"wrong");patch(999999,"bad");yield;}
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime
        .grant_batched(module.registry(), "patch", &[Type::I64, Type::Str], 1, 1)
        .unwrap();
    let mut task = vm.task("run", &[], FUEL);
    task.begin_batch(2, 4).unwrap();
    assert_eq!(task.resume(FUEL).unwrap().unwrap(), Step::Yielded(None));
    let result = task
        .finish_batch(|heap, batch| content.apply_labels(rows, heap, batch))
        .unwrap();
    assert_eq!(result, Err(tyle::Trap::Bounds));
    content.check_labels(rows, 0, 0);
}

// The pinned future owns the VM, workspace and suspended task. The UI borrows
// none of them, and dropping the window cancels the task.
#[cfg(feature = "desktop")]
pub fn window() {
    use std::{
        cell::Cell,
        rc::Rc,
        task::{Context, Poll, Waker},
    };
    let mode = if std::env::var_os("TYLE_GUI_EXCHANGE").is_some() {
        Mode::Exchange
    } else {
        Mode::Element
    };
    let native = components(mode);
    let bridge = Rc::new(Cell::new(None::<(Content, Option<Action>)>));
    let port = bridge.clone();
    let mut session = Box::pin(async move {
        let module = mode.compile(5);
        let mut slots = vec![Slot::default(); module.slots_for_depth(MAX_DEPTH).unwrap()];
        let mut frames = vec![Frame::default(); MAX_DEPTH];
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        let schema = components(mode);
        let mut prepare = driver(&module, &mut vm, &schema, mode, &[Value::I64(5)], 0);
        std::future::poll_fn(|_| {
            let (mut content, event) = port.take().unwrap();
            prepare(&mut content, event);
            port.set(Some((content, None)));
            Poll::<()>::Pending
        })
        .await;
    });
    let prepare = move |content: &mut Content, event: Option<Action>| {
        bridge.set(Some((std::mem::take(content), event)));
        assert!(
            session
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        *content = bridge.take().unwrap().0;
    };
    let view = View {
        prepare,
        native,
        content: Content::default(),
        pending: None,
        commits: 0,
        mounts: 0,
        clicks: 0,
        ns: 0,
    };
    if std::env::var_os("TYLE_GUI_CHECK").is_some() {
        crate::content::surface::check();
        let mut ui = TreeTester::new(view);
        assert!(ui.has_text("Selected 0"));
        ui.click_button("Category 2: 2");
        ui.click_button("Refresh");
        ui.view_mut().content.check_labels(5, 2, 1);
        assert!(ui.has_text("Selected 2"));
        assert_eq!(ui.view().clicks, 2);
        return;
    }
    plico_desktop::run_tree(
        view,
        plico_desktop::WindowOptions::new()
            .title("Tyle · Vault health")
            .initial_inner_size(420, 440),
    )
    .unwrap();
}
