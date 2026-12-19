//! Run as a plico-tyle desktop example with plico-desktop/profiling.
use plico_tree::prelude::*;
use plico_tyle::{FrameScript, desktop};
use std::time::Instant;

const BODY: &str = r#"
    column().gap(2.0).show() {
        for item in 0..rows {
            keyed("${item}") {
                row().gap(4.0).height(24.0).show() {
                    let mut value=0;
                    if item==0 { value=revision; }
                    text("Item ${item}: ${value}").show();
                    button("Open","open").show();
                };
            };
        }
    };
"#;

struct Probe {
    view: FrameScript,
    start: Instant,
    samples: Vec<(u128, u128, u64)>,
}

impl TreeView for Probe {
    fn show(&mut self, ui: &mut Ui<'_>) {
        let start = Instant::now();
        self.view.show(ui);
        let end = Instant::now();
        assert!(self.view.error().is_none(), "{:?}", self.view.error());
        self.samples.push((
            (start - self.start).as_micros(),
            (end - start).as_micros(),
            self.view.committed_frames(),
        ));
        // Leave extra redraws for the asynchronous recorder to flush.
        if self.samples.len() == 450 {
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
    let source = format!(
        "pub fn animate()->void{{let rows=1000;let mut revision=0;loop{{{BODY} revision=revision+1;raf();}}}}"
    );
    let view = FrameScript::compile(&source)?;
    let probe = Probe {
        view,
        start: Instant::now(),
        samples: Vec::with_capacity(450),
    };
    desktop::run_tree(
        probe,
        desktop::WindowOptions::new()
            .title("Plico · 1000 rows · frame probe")
            .initial_inner_size(800, 600),
    )?;
    Ok(())
}
