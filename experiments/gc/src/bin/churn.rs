//! One round replaces one or eight rows in a ring. Every row owns four distinct strings.
//! GC safe points occur after a complete round. Retained rows never borrow input.
use std::{hint::black_box, time::Instant};

const FIELDS: usize = 4;
const ROUNDS: usize = 4096;

// Empty input selects a deterministic mixed-length trace (1..=127 bytes).
fn batch(text: &str, round: usize) -> &str {
    if text.is_empty() {
        const MIXED: &str = concat!(
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
        );
        &MIXED[..1 + (round * 53) % 127]
    } else {
        text
    }
}

fn expected(text: &str, index: usize, retain: usize, rows: usize) -> &str {
    batch(text, ROUNDS - retain / rows + index / rows)
}

struct Samples {
    steps: Vec<u64>,
    pauses: Vec<u64>,
    gc_ns: u64,
    peak_objects: usize,
}
impl Samples {
    fn new() -> Self {
        Self {
            steps: Vec::with_capacity(ROUNDS),
            pauses: Vec::with_capacity(ROUNDS),
            gc_ns: 0,
            peak_objects: 0,
        }
    }
    fn record(&mut self, start: Instant, gc: Instant, ran: bool, objects: usize) {
        let end = Instant::now();
        let pause = (end - gc).as_nanos() as u64;
        if ran {
            self.pauses.push(pause);
            self.gc_ns += pause;
        }
        self.steps.push((end - start).as_nanos() as u64);
        self.peak_objects = self.peak_objects.max(objects);
    }
}

fn run(mode: &str, retain: usize, rows: usize, text: &str, samples: &mut Samples) {
    use tyle_vm::{Kind, Limits, Registry, Runtime, Type, Value};
    let mut types = Registry::new("bench", 1);
    let row = types.declare("Row").unwrap();
    types.define(row, Kind::Array(Type::Str)).unwrap();
    types.validate().unwrap();
    let mut rt = Runtime::new(Limits {
        bytes: 64 << 20,
        objects: 1 << 19,
        ..Limits::default()
    });
    if mode != "incremental" {
        rt.heap.disable_incremental_gc();
    }
    let mut roots = vec![Value::Bool(false); retain];
    let adaptive = mode == "adaptive";
    let mut next = 256;
    let mut bytes_since_gc = 0;

    for round in 0..ROUNDS {
        let text = batch(text, round);
        let start = Instant::now();
        for i in 0..rows {
            let fields: [_; FIELDS] =
                std::array::from_fn(|_| rt.heap.text(black_box(text)).unwrap());
            let value = rt.heap.array(&types, row, &fields).unwrap();
            roots[(round * rows + i) % retain] = value;
        }
        bytes_since_gc += rows * FIELDS * (text.len() + size_of::<Value>());
        let objects = rt.heap.live();
        let gc = Instant::now();
        let ran = if !adaptive {
            rt.collect_if_needed(&roots)
        } else if objects >= next || bytes_since_gc >= 256 * 1024 {
            bytes_since_gc = 0;
            rt.collect(&roots);
            let live = rt.heap.live();
            // Host-only trial on bounded inputs. The VM still enforces hard heap limits.
            next = live + live.clamp(256, 4096);
            true
        } else {
            false
        };
        samples.record(start, gc, ran, objects);
    }
    rt.collect(&roots);
    assert_eq!(rt.heap.live(), retain * (FIELDS + 1));
    for (i, r) in roots.into_iter().enumerate() {
        let text = expected(text, i, retain, rows);
        for &field in rt.heap.values(r).unwrap() {
            assert_eq!(rt.heap.as_str(field).unwrap(), text);
        }
    }
}

#[cfg(feature = "arena")]
fn arena_run(_: &str, retain: usize, rows: usize, text: &str, samples: &mut Samples) {
    use gc_arena::{Arena, Gc, Rootable};
    type Row<'gc> = Gc<'gc, [Gc<'gc, Box<str>>; FIELDS]>;
    let mut arena = Arena::<Rootable![Vec<Option<Row<'_>>>]>::new(|_| vec![None; retain]);
    for round in 0..ROUNDS {
        let text = batch(text, round);
        let start = Instant::now();
        arena.mutate_root(|mc, roots| {
            for i in 0..rows {
                let fields =
                    std::array::from_fn(|_| Gc::new(mc, Box::<str>::from(black_box(text))));
                roots[(round * rows + i) % retain] = Some(Gc::new(mc, fields));
            }
        });
        let objects = arena.metrics().total_gc_count();
        let gc = Instant::now();
        let ran = arena.metrics().allocation_debt() > 0.0;
        if ran {
            arena.collect_debt();
        }
        samples.record(start, gc, ran, objects);
    }
    // Complete any in-progress cycle and trace the final root set afresh.
    arena.finish_cycle();
    arena.finish_cycle();
    assert_eq!(arena.metrics().total_gc_count(), retain * (FIELDS + 1));
    arena.mutate(|_, roots| {
        for (i, row) in roots.iter().enumerate() {
            let text = expected(text, i, retain, rows);
            for field in row.unwrap().iter() {
                assert_eq!(field.as_ref().as_ref(), text);
            }
        }
    });
}

fn p99(times: &mut [u64]) -> u64 {
    times.sort_unstable();
    if times.is_empty() {
        0
    } else {
        times[(times.len() * 99).div_ceil(100) - 1]
    }
}

fn main() {
    println!(
        "mode,roots,batch,string_bytes,rounds,total_ns,step_p99_ns,gc_steps,gc_ns,gc_p99_ns,gc_max_ns,peak_objects,peak_bytes,allocations"
    );
    type Bench = fn(&str, usize, usize, &str, &mut Samples);
    let modes: &[(&str, Bench)] = &[
        ("current", run),
        ("adaptive", run),
        ("incremental", run),
        #[cfg(feature = "arena")]
        ("gc-arena", arena_run),
    ];
    for &(retain, rows, len) in &[
        (8, 8, 64),
        (128, 1, 64),
        (128, 8, 64),
        (1024, 8, 64),
        (128, 8, 1024),
        (128, 8, 0),
    ] {
        assert_eq!((ROUNDS * rows) % retain, 0);
        let text = "x".repeat(len);
        for &(mode, run) in modes {
            let mut data = Samples::new();
            #[cfg(feature = "memory")]
            let (bytes, allocs) = {
                let stats =
                    allocation_counter::measure(|| run(mode, retain, rows, &text, &mut data));
                (stats.bytes_max, stats.count_total)
            };
            #[cfg(not(feature = "memory"))]
            let (bytes, allocs) = {
                run(mode, retain, rows, &text, &mut data);
                (0, 0)
            };
            let total: u64 = data.steps.iter().sum();
            let step = p99(&mut data.steps);
            let pause = p99(&mut data.pauses);
            println!(
                "{mode},{retain},{rows},{len},{ROUNDS},{total},{step},{},{},{pause},{},{},{bytes},{allocs}",
                data.pauses.len(),
                data.gc_ns,
                data.pauses.last().unwrap_or(&0),
                data.peak_objects
            );
        }
    }
}
