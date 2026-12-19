//! Drive the first row through the same dispatcher as a real button.
//! All rows stay mounted, including retained memo chunks.
use super::*;
use std::{
    io::Write,
    sync::atomic::{AtomicI64, Ordering},
    time::Instant,
};

#[cfg(feature = "live")]
#[path = "live.rs"]
mod live;
#[cfg(feature = "live")]
use live::State;
#[cfg(not(feature = "live"))]
type State = ();

struct Probe {
    #[cfg(feature = "live")]
    network: live::Network,
    panel: Panel<State>,
    action: Action,
    start: Instant,
    samples: Vec<(u128, u128, u128)>,
    warmup: usize,
    limit: usize,
    styled: bool,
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
        let revision = self.samples.len();
        #[cfg(feature = "live")]
        self.network.tick(revision, &mut self.panel);
        if revision > 0 {
            #[cfg(feature = "live")]
            let state = self.panel.state().clone();
            #[cfg(not(feature = "live"))]
            let state = ();
            self.panel
                .update(Some(self.action), state, |_, _| Ok(()))
                .unwrap();
            assert_eq!(self.panel.last_updates(), 1 + usize::from(self.styled));
        }
        let update = start.elapsed().as_micros();
        let offset = usize::from(cfg!(feature = "live"));
        assert_eq!(
            self.panel.values[offset].text(),
            format!("Item 0: {revision}")
        );
        if self.styled {
            let Property::Style(x) = &self.panel.values[offset + 1] else {
                unreachable!()
            };
            assert_eq!(x.accent, revision % 2 == 1);
        }
        self.panel.show(ui, |_, _, _| Ok(()));
        ui.request_animation_frame();
        self.samples.push((
            (start - self.start).as_micros(),
            start.elapsed().as_micros(),
            update,
        ));
        if self.samples.len() == self.limit {
            #[cfg(feature = "live")]
            self.network.finish(self.limit);
            let mut out = std::io::stdout().lock();
            writeln!(out, "start_us,show_us,committed,update_us").unwrap();
            for (i, (t, dt, u)) in self.samples.iter().enumerate() {
                writeln!(out, "{t},{dt},{},{u}", i + 1).unwrap();
            }
            out.flush().unwrap();
            std::process::exit(0);
        }
    }
}
pub(super) fn run() -> Result<(), Error> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing_subscriber::filter::LevelFilter::INFO)
        .init();
    let limit = std::env::args().nth(1).unwrap_or("450".into()).parse()?;
    #[cfg(feature = "live")]
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    #[cfg(feature = "live")]
    let _enter = rt.enter();
    let styled = cfg!(feature = "live") || std::env::var_os("PLICO_STYLED").is_some();
    let style = if styled {
        ", style: .{size: 15, weight: 500, accent: isOdd(count.get())}"
    } else {
        ""
    };
    let (arg, header) = if cfg!(feature = "live") {
        ("s:State", "heading(s.message);")
    } else {
        ("", "")
    };
    let source = format!(
        r#"
        #[component] fn item(){{
            let index=state(nextIndex());
            let count=state(0);
            row(4){{
                text("Item ${{index.get()}}: ${{count.get()}}"{style});
                action("Open"){{count.set(count.get()+1);}};
            }};
        }}
        #[component] fn block(){{ {} }}
        #[component] fn root({arg}){{ column(2){{ {header} {} }}; }}
    "#,
        "item();".repeat(100),
        "block();".repeat(10)
    );
    let index = Arc::new(AtomicI64::new(0));
    let start = Instant::now();
    #[cfg(feature = "live")]
    let network = live::Network::new()?;
    let panel = Panel::compile_with(
        &source,
        "root",
        || {
            let seq = index.clone();
            Host::new()
                .bind("isOdd", 1, |value: i64| value % 2 == 1)
                .bind("nextIndex", 1, move || seq.fetch_add(1, Ordering::Relaxed))
        },
        #[cfg(feature = "live")]
        |_| Ok(State::default()),
        #[cfg(not(feature = "live"))]
        |_| Ok(()),
    )
    .inspect_err(|_| eprintln!("rows started: {}", index.load(Ordering::Relaxed)))?;
    eprintln!("prepare_us={}", start.elapsed().as_micros());
    let stride = 1 + usize::from(styled);
    let offset = usize::from(cfg!(feature = "live"));
    assert_eq!(panel.last_updates(), offset + 1000 * stride);
    for (i, v) in panel.values.iter().skip(offset).step_by(stride).enumerate() {
        assert_eq!(v.text(), format!("Item {i}: 0"));
    }
    let Node::Group(_, _, rows) = &panel.nodes[0] else {
        unreachable!()
    };
    assert_eq!(rows.len(), 1000 + offset);
    let Node::Group(_, _, first) = &rows[offset] else {
        unreachable!()
    };
    let Node::Button(_, _, action) = first[1] else {
        unreachable!()
    };
    plico_desktop::run_tree(
        Probe {
            #[cfg(feature = "live")]
            network,
            panel,
            action,
            start: Instant::now(),
            samples: Vec::with_capacity(limit),
            limit,
            styled,
            warmup: if std::env::var_os("PLICO_WARM_MOUNT").is_some() {
                30
            } else {
                0
            },
        },
        plico_desktop::WindowOptions::new()
            .title("Plico reactive panel probe")
            .initial_inner_size(800, 600),
    )?;
    Ok(())
}
