use plico_tyle::{FrameScript, ScriptView};
use std::{
    hint::black_box,
    time::{Duration, Instant},
};

#[derive(Clone, tyle::Tyle)]
struct BenchState {
    rows: i64,
    revision: i64,
}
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
fn stats(mut xs: Vec<f64>) -> (f64, f64, f64) {
    xs.sort_by(f64::total_cmp);
    let n = xs.len();
    (xs[n / 2], xs[(n * 95 / 100).min(n - 1)], xs[n - 1])
}
fn line(label: &str, rows: i64, samples: Vec<f64>) {
    let (p50, p95, max) = stats(samples);
    println!("{label},{rows},{p50:.4},{p95:.4},{max:.4}");
}
fn main() {
    let body = BODY;
    let src = format!(
        "pub fn view(state:BenchState) -> void {{ let rows=state.rows; let revision=state.revision; {} }} pub fn update(state:BenchState,action:str)->BenchState {{return BenchState{{rows:state.rows,revision:state.revision+1}};}}",
        body
    );
    for rows in [1, 100, 250, 500, 1000] {
        let mut app = ScriptView::compile(&src, BenchState { rows, revision: 0 }).unwrap();
        let mut ts = vec![];
        for i in 0..81 {
            let now = Instant::now();
            app.dispatch(black_box("update".into())).unwrap();
            if i >= 11 {
                ts.push(now.elapsed().as_secs_f64() * 1000.);
            }
        }
        assert_eq!(app.state().revision, 81);
        line("dispatch", rows, ts);

        let source = format!(
            "pub fn animate()->void{{let rows={rows};let mut revision=0;loop{{{} revision=revision+1;raf();}}}}",
            body
        );
        let mut frame = FrameScript::compile(&source).unwrap();
        let mut times = vec![];
        let mut durations = Vec::new();
        let mut tick = 0;
        let mut ticks = 0;
        let mut elapsed = 0.;
        while frame.committed_frames() < 81 && tick < 2000 {
            let t = Instant::now();
            let done = frame.advance_to(Duration::from_micros(tick * 8333));
            let dt = t.elapsed().as_secs_f64() * 1000.;
            elapsed += dt;
            tick += 1;
            ticks += 1;
            assert!(frame.error().is_none(), "{:?}", frame.error());
            if done {
                if frame.committed_frames() > 11 {
                    times.push(elapsed);
                    durations.push(ticks as f64);
                }
                ticks = 0;
                elapsed = 0.;
            }
        }
        assert_eq!(frame.committed_frames(), 81);
        line("raf_cpu", rows, times);
        line("ticks", rows, durations);
    }

    use plico_tree::{Size, TreeTester};
    for rows in [100, 500, 1000] {
        let source = format!(
            "pub fn animate()->void{{let rows={rows};let mut revision=0;loop{{{} revision=revision+1;raf();}}}}",
            body
        );
        let frame = FrameScript::compile(&source).unwrap();
        let mut t = TreeTester::with_viewport(frame, Size::new(800., 600.));
        let mut samples = vec![];
        let mut commits = 0;
        let mut per_commit = Vec::new();
        let mut elapsed = 0.;
        let mut aligned = false;
        for i in 0..72 {
            let prev = t.view().committed_frames();
            let now = Instant::now();
            t.advance(Duration::from_micros(8333));
            let dt = now.elapsed().as_secs_f64() * 1000.;
            assert!(t.view().error().is_none(), "{:?}", t.view().error());
            elapsed += dt;
            if t.view().committed_frames() > prev {
                if aligned {
                    per_commit.push(elapsed);
                }
                aligned = i >= 11;
                elapsed = 0.;
            }
            if i >= 12 {
                samples.push(dt);
                commits += t.view().committed_frames() - prev;
            }
        }
        assert!(t.has_text(&format!("Item 0: {}", t.view().committed_frames() - 1)));
        line("tree_commit", rows, per_commit);
        line(&format!("tree_{commits}_of_60"), rows, samples);
    }
}
