// Compiled as an internal module of a temporary plico-tyle checkout.
use crate::{Bindings, Content, FUEL, MAX_DEPTH, NativeComponents, ScriptPanel};
use plico_tree::{TreeTester, TreeView, prelude::*};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
use tyle::{
    Module, Tyle, Value, Vm,
    vm::{Frame, Slot, Step, Type},
};

#[cfg(feature = "memory")]
#[global_allocator]
static ALLOC: &stats_alloc::StatsAlloc<std::alloc::System> = &stats_alloc::INSTRUMENTED_SYSTEM;

#[derive(Clone, PartialEq, Tyle)]
struct Health {
    selected: i64,
    counts: Vec<i64>,
}
#[derive(Clone, Tyle)]
enum Action {
    Refresh,
    Select(i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Compare,
    Dirty,
    Projected,
    Reuse,
    Call,
    Yield,
}

impl Mode {
    fn snapshot(self) -> bool {
        matches!(self, Self::Compare | Self::Dirty | Self::Projected)
    }
    fn compile(self, components: &NativeComponents) -> Module {
        let body = include_str!("health.tyl");
        let source = if self.snapshot() || self == Self::Reuse {
            let body = body
                .replace("SELECTED", "page.selected")
                .replace("COUNT", "page.counts[i]");
            format!("pub fn view(page:Health) {{ {body} }}")
        } else {
            let body = body
                .replace("SELECTED", "read_selected()")
                .replace("COUNT", "read_count(i)");
            let inner = if self == Self::Yield {
                format!("let mut revision=0; loop {{ {body} revision+=1; yield revision; }}")
            } else {
                body
            };
            format!(
                "import fn read_selected()->i64; import fn read_count(i:i64)->i64; pub fn view() {{ {inner} }}"
            )
        };
        components.compile_module::<Health>(&source).unwrap()
    }
}

type State = Arc<Mutex<Health>>;
fn capture(state: &State, mode: Mode) -> Health {
    let s = state.lock().unwrap();
    if matches!(mode, Mode::Projected | Mode::Reuse) {
        Health {
            selected: s.selected,
            counts: s.counts[..5].to_vec(),
        }
    } else {
        s.clone()
    }
}

struct View<F> {
    mount: F,
    state: State,
    dirty: bool,
    calls: u64,
    shows: u64,
    actions: u64,
    declarations: u128,
}

impl<F: FnMut(&mut Ui, bool) -> (Vec<Action>, bool)> TreeView for View<F> {
    fn show(&mut self, ui: &mut Ui) {
        let t = Instant::now();
        let (events, ran) = (self.mount)(ui, self.dirty);
        self.declarations += t.elapsed().as_nanos();
        self.shows += 1;
        self.calls += u64::from(ran);
        self.dirty = false;
        for event in events {
            let mut s = self.state.lock().unwrap();
            match event {
                Action::Refresh => s.counts[0] += 1,
                Action::Select(i) if (0..5).contains(&i) => {
                    if i == s.selected {
                        continue;
                    }
                    s.selected = i
                }
                _ => panic!("untrusted index"),
            }
            self.actions += 1;
            self.dirty = true;
        }
        // Simulate an unrelated active sibling. Every sample must remount the panel.
        ui.request_animation_frame();
    }
}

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
struct Series {
    phases: [Vec<Sample>; 4],
    repeat_labels: bool,
}
impl Series {
    fn new() -> Self {
        Self {
            phases: std::array::from_fn(|_| Vec::with_capacity(2048)),
            repeat_labels: false,
        }
    }
    fn print(&mut self, mode: Mode, n: usize) {
        for (phase, samples) in ["mount", "idle", "update", "click"]
            .iter()
            .zip(&mut self.phases)
        {
            let len = samples.len();
            samples.sort_unstable_by_key(|v| v.wall);
            let median = samples[len / 2].wall;
            let tail = samples[(len * 95).div_ceil(100) - 1].wall;
            samples.sort_unstable_by_key(|v| v.declaration);
            let declaration = samples[len / 2].declaration;
            samples.sort_unstable_by_key(|v| v.bytes);
            let bytes = samples[len / 2].bytes;
            samples.sort_unstable_by_key(|v| v.live);
            let live = samples[len / 2].live;
            if cfg!(feature = "memory") {
                println!("alloc,{n},{mode:?},{phase},{len},{bytes},{live}");
            } else {
                // Snapshot panels prepare the first declaration before TreeTester::new.
                let declaration_ns = if *phase == "mount" {
                    String::new()
                } else {
                    declaration.to_string()
                };
                println!("time,{n},{mode:?},{phase},{len},{median},{tail},{declaration_ns}");
            }
        }
    }
}

fn exercise<F: FnMut(&mut Ui, bool) -> (Vec<Action>, bool)>(
    state: State,
    mount: F,
    begin: Instant,
    base: Mark,
    out: &mut Series,
    iters: usize,
) {
    let mut ui = TreeTester::new(View {
        mount,
        state: state.clone(),
        dirty: true,
        calls: 0,
        shows: 0,
        actions: 0,
        declarations: 0,
    });
    let elapsed = begin.elapsed().as_nanos();
    let end = memory();
    out.phases[0].push(Sample {
        wall: elapsed,
        declaration: ui.view().declarations,
        bytes: end.allocated - base.allocated,
        live: end.live - base.live,
    });
    assert!(ui.has_text("Selected 0"));
    assert_eq!(ui.view().calls, 1);
    // Long residency pass: no sample Vec growth in the measured window.
    if iters == 0 {
        let mut high = 0;
        for tick in 1..=10_000 {
            state.lock().unwrap().counts[0] = if out.repeat_labels { tick % 10 } else { tick };
            ui.view_mut().dirty = true;
            ui.frame();
            let live = memory().live - base.live;
            high = high.max(live);
            if matches!(tick, 1 | 100 | 1000 | 5000 | 10000) {
                print!(",{live}");
            }
        }
        println!(",{high}");
        assert_eq!(ui.view().calls, 10_001);
        ui.click_button(if out.repeat_labels {
            "Category 0: 0"
        } else {
            "Category 0: 10000"
        });
        assert_eq!(ui.view().calls, 10_001);
        return;
    }
    ui.click_button("Category 1: 1");
    ui.frame();
    assert!(ui.has_text("Selected 1"));
    assert_eq!(ui.view().actions, 1);
    for phase in 1..=3 {
        for _ in 0..iters {
            let before = memory();
            let view = ui.view();
            let (calls, shows, events, decl) =
                (view.calls, view.shows, view.actions, view.declarations);
            let start = Instant::now();
            match phase {
                1 => ui.frame(),
                2 => {
                    state.lock().unwrap().counts[0] += 1;
                    ui.view_mut().dirty = true;
                    ui.frame();
                }
                _ => {
                    ui.click_button("Refresh");
                }
            }
            let wall = start.elapsed().as_nanos();
            let after = memory();
            let v = ui.view();
            assert_eq!(v.shows - shows, if phase == 3 { 6 } else { 1 });
            assert_eq!(v.calls - calls, u64::from(phase != 1));
            assert_eq!(v.actions - events, u64::from(phase == 3));
            out.phases[phase].push(Sample {
                wall,
                declaration: v.declarations - decl,
                bytes: after.allocated - before.allocated,
                live: after.live - before.live,
            });
        }
    }
    assert_eq!(state.lock().unwrap().counts[0], 2 * iters as i64);
    ui.click_button(&format!("Category 0: {}", 2 * iters));
    ui.frame();
    assert!(ui.has_text("Selected 0"));
}

fn components() -> NativeComponents {
    NativeComponents::default()
        .with_events::<Action>()
        .unwrap()
        .without_auto_memo()
}

fn trial(mode: Mode, n: usize, module: &Module, out: &mut Series, iters: usize) {
    let state = Arc::new(Mutex::new(Health {
        selected: 0,
        counts: (0..n as i64).collect(),
    }));
    let base = memory();
    let begin = Instant::now();
    let mut native = components();
    let mut generation = 0;
    if mode.snapshot() {
        let mut last = capture(&state, mode);
        let mut panel = ScriptPanel::from_module(module.clone(), last.clone(), native).unwrap();
        let source = state.clone();
        let mut initial = true;
        exercise(
            state,
            move |ui, dirty| {
                let mut ran = std::mem::take(&mut initial);
                if mode == Mode::Compare || dirty && !ran {
                    let next = capture(&source, mode);
                    if next != last {
                        panel.set_snapshot(next.clone()).unwrap();
                        last = next;
                        generation += 1;
                        ran = true;
                    }
                }
                let events = ui.keyed(generation, |ui| panel.events::<Action>().show(ui).unwrap());
                (events, ran)
            },
            begin,
            base,
            out,
            iters,
        );
        return;
    }
    let mut slots = vec![Slot::default(); module.slots_for_depth(MAX_DEPTH).unwrap()];
    let mut frames = vec![Frame::default(); MAX_DEPTH];
    let mut vm = Vm::new(module, &mut slots, &mut frames);
    vm.runtime.heap.enable_incremental_gc();
    vm.set_auto_gc(true);
    if mode != Mode::Reuse {
        let source = state.clone();
        vm.runtime
            .grant("read_selected", &[], Type::I64, 1, move |_, _| {
                Ok(Value::I64(source.lock().unwrap().selected))
            });
        let source = state.clone();
        vm.runtime
            .grant("read_count", &[Type::I64], Type::I64, 1, move |_, args| {
                let Value::I64(i) = args[0] else {
                    return Err(tyle::Trap::SignatureMismatch);
                };
                if !(0..5).contains(&i) {
                    return Err(tyle::Trap::Bounds);
                }
                Ok(Value::I64(source.lock().unwrap().counts[i as usize]))
            });
    }
    let bindings = Bindings::new(module, &mut vm.runtime, &native).unwrap();
    let mut cache = crate::memo::MemoCache::default();
    let mut content = Content::default();
    macro_rules! drive {
        ($step:expr) => {
            exercise(
                state,
                move |ui, dirty| {
                    if dirty {
                        bindings.begin(&cache).unwrap();
                        module.with_schema_cache(|| $step);
                        content = bindings.finish(&mut cache).unwrap();
                        generation += 1;
                    }
                    let mut events = vec![];
                    ui.keyed(generation, |ui| content.show(ui, &mut native, &mut events));
                    (
                        events
                            .iter()
                            .map(|key| content.resolve(key).unwrap())
                            .collect(),
                        dirty,
                    )
                },
                begin,
                base,
                out,
                iters,
            )
        };
    }
    if mode == Mode::Reuse {
        let entry = module.function::<(Health,), ()>("view").unwrap();
        let source = state.clone();
        let mut last = None;
        drive!({
            let current = capture(&source, mode);
            assert!(last.as_ref() != Some(&current));
            entry.call(&mut vm, (current.clone(),), FUEL).unwrap();
            last = Some(current);
        });
    } else if mode == Mode::Yield {
        let mut task = vm.task("view", &[], FUEL);
        let mut revision = 0;
        drive!({
            revision += 1;
            assert_eq!(
                task.resume(FUEL).unwrap().unwrap(),
                Step::Yielded(Some(Value::I64(revision)))
            );
            task.reset_fuel_at_yield(FUEL).unwrap();
        });
    } else {
        let entry = module.function::<(), ()>("view").unwrap();
        drive!({
            entry.call(&mut vm, (), FUEL).unwrap();
        });
    }
}

pub fn run() {
    let modes = [
        Mode::Compare,
        Mode::Dirty,
        Mode::Projected,
        Mode::Reuse,
        Mode::Call,
        Mode::Yield,
    ];
    let modules = modes.map(|m| m.compile(&components()));
    let rounds = if cfg!(feature = "memory") { 5 } else { 21 };
    for n in [5, 1000] {
        let mut series = modes.map(|_| Series::new());
        for r in 0..rounds + 1 {
            for j in 0..modes.len() {
                let i = (j + r) % modes.len();
                trial(
                    modes[i],
                    n,
                    &modules[i],
                    &mut series[i],
                    if r == 0 { 10 } else { 50 },
                );
            }
            if r == 0 {
                series = modes.map(|_| Series::new());
            }
        }
        for (i, m) in modes.iter().enumerate() {
            series[i].print(*m, n);
            if cfg!(feature = "memory") && n == 1000 {
                print!("live,{n},{m:?}");
                trial(*m, n, &modules[i], &mut series[i], 0);
                series[i].repeat_labels = true;
                print!("repeat,{n},{m:?}");
                trial(*m, n, &modules[i], &mut series[i], 0);
            }
        }
    }
}
