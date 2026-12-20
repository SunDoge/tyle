//! Compare repeated end-of-file edits using the same full verification path.
use std::{hint::black_box, time::Instant};
use tyle_compiler::Project;

fn main() {
    let mut body = String::new();
    for i in 0..250 {
        body.push_str(&format!("fn helper{i}(x:i64)->i64 {{ x + {i} }}\n"));
    }
    let mut fresh = Project::default();
    let mut cached = Project::with_syntax_cache();
    let mut times = [Vec::new(), Vec::new()];
    for i in 0..110 {
        let source = format!("{body}fn main()->i64 {{ helper20({i}) }}");
        for j in [i % 2, 1 - i % 2] {
            let project = if j == 0 { &mut fresh } else { &mut cached };
            let start = Instant::now();
            let module = project
                .compile_file(black_box(source.as_bytes()), true)
                .unwrap();
            let elapsed = start.elapsed().as_secs_f64() * 1e6;
            black_box(module);
            if i >= 9 {
                times[j].push(elapsed);
            }
        }
    }
    for (name, mut samples) in ["fresh", "cached"].into_iter().zip(times) {
        samples.sort_unstable_by(f64::total_cmp);
        println!(
            "{name} median_us={:.2} p95_us={:.2}",
            samples[50], samples[95]
        );
    }
    println!("reused_tokens={}", cached.reused_tokens());
}
