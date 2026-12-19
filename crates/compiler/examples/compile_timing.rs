//! Measure one source-to-VerifiedModule compilation per sample. Run once per
//! input in a fresh process to separate first-call and warmed-up timings.
use std::{hint::black_box, time::Instant};

mod support;
fn main() {
    let (input, src, compact) = support::source();
    let sample = || {
        let start = Instant::now();
        let module = tyle_compiler::compile(black_box(&src)).unwrap();
        let module = if compact { module.compact_ir() } else { module };
        let elapsed = start.elapsed();
        black_box(&module);
        elapsed.as_nanos() as f64 / 1000.0
    };
    let first = sample();
    for _ in 0..5 {
        sample();
    }
    let mut samples = [0.0; 101];
    for t in &mut samples {
        *t = sample();
    }
    samples.sort_unstable_by(f64::total_cmp);
    println!(
        "{input} {} {} {first:.2} {:.2} {:.2}",
        src.len(),
        src.split_inclusive(|&b| b == b'\n').count(),
        samples[50],
        samples[95]
    );
}
