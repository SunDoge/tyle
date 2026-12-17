//! Measure one source-to-VerifiedModule compilation per sample. Run once per
//! input in a fresh process to separate first-call and warmed-up timings.
use std::{fmt::Write, hint::black_box, time::Instant};

fn generated(count: usize) -> String {
    assert!((1..=512).contains(&count));
    let mut source = String::new();
    for i in 0..count {
        writeln!(
            source,
            "fn rule{i}(limit: i64, weight: i64) -> i64 {{
    let mut i = 0;
    let mut total = 0;
    while i < limit {{
        if i < {i} {{
            total = total + i * weight;
        }}
        i = i + 1;
    }}
    return total;
}}"
        )
        .unwrap();
    }
    source
}

fn main() {
    let mut args = std::env::args().skip(1);
    let input = args.next().expect("expected path or --functions N");
    let src = if input == "--functions" {
        generated(args.next().unwrap().parse().unwrap()).into_bytes()
    } else {
        std::fs::read(&input).unwrap()
    };
    let sample = || {
        let start = Instant::now();
        let module = tyle_compiler::compile(black_box(&src)).unwrap();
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
