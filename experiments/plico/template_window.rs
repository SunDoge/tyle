use plico_desktop as desktop;
use plico_tree::prelude::*;
use std::time::Instant;

mod template;
#[derive(Debug, PartialEq)]
pub struct Style {
    pub column: f32,
    pub gap: f32,
    pub height: f32,
    pub prefix: String,
    pub separator: String,
    pub button: String,
}

struct List<'a, 'ui> {
    ui: &'a mut Ui<'ui>,
    next: i64,
    revision: i64,
}

impl List<'_, '_> {
    fn emit(&mut self, item: i64, value: i64) {
        self.emit_with(item, value, None);
    }
    fn emit_with(&mut self, item: i64, value: i64, style: Option<&Style>) {
        assert_eq!(item, self.next);
        assert_eq!(value, if item == 0 { self.revision } else { 0 });
        self.next += 1;
        row()
            .gap(style.map_or(4., |s| s.gap))
            .height(style.map_or(24., |s| s.height))
            .key(3 * item + 1)
            .show(self.ui, |ui| {
                text(match style {
                    Some(s) => format!("{}{item}{}{value}", s.prefix, s.separator),
                    None => format!("Item {item}: {value}"),
                })
                .key(3 * item + 2)
                .show(ui);
                button(style.map_or("Open", |s| s.button.as_str()))
                    .key(3 * item + 3)
                    .show(ui);
            });
    }
}

const BLOCK: usize = 64;
struct Retained {
    values: Vec<i64>,
    versions: Vec<i64>,
}

impl Retained {
    fn new(rows: usize) -> Self {
        Self {
            values: vec![-1; rows],
            versions: vec![-1; rows.div_ceil(BLOCK)],
        }
    }
    fn show(&self, ui: &mut Ui<'_>, revision: i64, mode: &Presentation, style: Option<&Style>) {
        if matches!(mode, Presentation::Visible) {
            let mut updated = false;
            each(0..self.values.len())
                .item_height(style.map_or(26., |s| s.height + s.column))
                .height(600.)
                .show(ui, |ui, i| {
                    List {
                        ui,
                        next: i as i64,
                        revision,
                    }
                    .emit_with(i as i64, self.values[i], style);
                    updated |= i == 0;
                });
            assert!(updated);
        } else {
            column()
                .gap(style.map_or(2., |s| s.column))
                .key(0i64)
                .show(ui, |ui| {
                    let mut emitted = 0;
                    for (block, values) in self.values.chunks(BLOCK).enumerate() {
                        let mut draw = |ui: &mut Ui<'_>| {
                            let base = (block * BLOCK) as i64;
                            let mut list = List {
                                ui,
                                next: base,
                                revision,
                            };
                            for (offset, &value) in values.iter().enumerate() {
                                list.emit_with(base + offset as i64, value, style);
                                emitted += 1;
                            }
                        };
                        if matches!(mode, Presentation::Memo) {
                            ui.memo(self.versions[block], draw);
                        } else {
                            draw(ui);
                        }
                    }
                    assert!(emitted > 0);
                    if revision == 0 || matches!(mode, Presentation::Full) {
                        assert_eq!(emitted, self.values.len());
                    }
                });
        }
        ui.request_animation_frame();
    }
}

enum Presentation {
    Full,
    Memo,
    Visible,
}

use template::component::immediate::Immediate;
enum Mode {
    Immediate(Box<Immediate>, bool),
    RustMemo,
    Template(Box<template::Template>, Presentation),
    Live(template::Signals, bool),
    Rust,
}

struct Probe {
    mode: Mode,
    retained: Retained,
    rows: i64,
    start: Instant,
    samples: Vec<(u128, u128, i64)>,
    limit: usize,
    warmup: usize,
}

impl TreeView for Probe {
    fn show(&mut self, ui: &mut Ui<'_>) {
        if self.warmup > 0 {
            self.warmup -= 1;
            row().key(-1i64).show(ui, |ui| {
                text("Item 0123456789: 0").show(ui);
                button("Open").show(ui);
            });
            ui.request_animation_frame();
            return;
        }
        let start = Instant::now();
        let revision = self.samples.len() as i64;
        match &mut self.mode {
            Mode::Template(plan, presentation) => {
                plan.update(&mut self.retained, revision);
                self.retained
                    .show(ui, revision, presentation, Some(&plan.style));
            }
            Mode::Live(signals, memo) => {
                signals.update(&mut self.retained, revision);
                self.retained.show(
                    ui,
                    revision,
                    if *memo {
                        &Presentation::Memo
                    } else {
                        &Presentation::Full
                    },
                    None,
                );
            }
            Mode::Immediate(plan, memo) => {
                plan.show(ui, self.rows as usize, revision, *memo);
                ui.request_animation_frame();
            }
            Mode::RustMemo => {
                if revision == 0 {
                    self.retained.values.fill(0);
                    self.retained.versions.fill(0);
                }
                self.retained.values[0] = revision;
                self.retained.versions[0] = revision;
                self.retained.show(ui, revision, &Presentation::Memo, None);
            }
            Mode::Rust => {
                column().gap(2.0).key(0i64).show(ui, |ui| {
                    let mut list = List {
                        ui,
                        next: 0,
                        revision,
                    };
                    for item in 0..self.rows {
                        list.emit(item, if item == 0 { revision } else { 0 });
                    }
                    assert_eq!(list.next, self.rows);
                });
                ui.request_animation_frame();
            }
        }
        self.samples.push((
            (start - self.start).as_micros(),
            start.elapsed().as_micros(),
            revision + 1,
        ));
        if self.samples.len() == self.limit {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            writeln!(out, "start_us,show_us,committed").unwrap();
            for (t, dt, n) in &self.samples {
                writeln!(out, "{t},{dt},{n}").unwrap();
            }
            out.flush().unwrap();
            std::process::exit(0);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing_subscriber::filter::LevelFilter::INFO)
        .init();
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap();
    let rows = args.next().unwrap().parse()?;
    assert!(matches!(rows, 1000 | 10000));
    if name == "compare-load" {
        template::component::compare_load(rows as usize);
        return Ok(());
    }
    let prep = Instant::now();
    let mode = match name.as_str() {
        "auto" | "auto-full" | "auto-windowed" => Mode::Template(
            Box::new(template::component::compile(
                include_str!("component.tyl"),
                rows as usize,
            )?),
            match name.as_str() {
                "auto" => Presentation::Memo,
                "auto-windowed" => Presentation::Visible,
                _ => Presentation::Full,
            },
        ),
        "template" | "template-full" | "template-windowed" => Mode::Template(
            Box::new(template::Template::compile(
                include_str!("template.tyl"),
                rows as usize,
            )?),
            match name.as_str() {
                "template" => Presentation::Memo,
                "template-windowed" => Presentation::Visible,
                _ => Presentation::Full,
            },
        ),
        "live" | "live-memo" => Mode::Live(template::Signals::compile(rows)?, name == "live-memo"),
        "rust" => Mode::Rust,
        "rust-memo" => Mode::RustMemo,
        "immediate" | "immediate-memo" | "dense" | "dense-memo" => {
            if name.ends_with("-memo") && !cfg!(feature = "interactive-memo") {
                return Err("interactive memo needs prepare-memo.sh and PLICO_MEMO=1".into());
            }
            let mut source = include_str!("immediate.tyl").to_string();
            if name.starts_with("dense") {
                source =
                    source.replace("item == 0 { counter", &format!("item < {rows} {{ counter"));
            }
            Mode::Immediate(
                Box::new(Immediate::compile(&source, rows as usize)?),
                name.ends_with("-memo"),
            )
        }
        _ => panic!("unknown mode"),
    };
    eprintln!("prepare_us={}", prep.elapsed().as_micros());
    let limit = args.next().unwrap_or("450".into()).parse()?;
    desktop::run_tree(
        Probe {
            mode,
            retained: Retained::new(rows as usize),
            rows,
            limit,
            warmup: if std::env::var_os("PLICO_WARM_MOUNT").is_some() {
                30
            } else {
                0
            },
            start: Instant::now(),
            samples: Vec::with_capacity(limit),
        },
        desktop::WindowOptions::new()
            .title("Plico list probe")
            .initial_inner_size(800, 600),
    )?;
    Ok(())
}
