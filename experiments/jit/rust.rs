use std::{hint::black_box, time::Instant};
#[path = "workloads/affine.rs"]
mod affine;
#[path = "workloads/branch.rs"]
mod branch;
#[path = "workloads/sum.rs"]
mod sum;
fn main() {
    let name = std::env::args().nth(1).unwrap();
    let n: i64 = std::env::args().nth(2).unwrap().parse().unwrap();
    let call = || match name.as_str() {
        "branch" => branch::run(black_box(n), black_box(13), black_box(127)) as f64,
        "sum" => sum::run(black_box(n), black_box(13), black_box(1)) as f64,
        "affine" => affine::run(black_box(n), black_box(0.25), black_box(0.999_999)),
        _ => panic!("unknown workload"),
    };
    for _ in 0..31 {
        let start = Instant::now();
        let result = call();
        let first = start.elapsed().as_nanos();
        let t = Instant::now();
        for _ in 0..5 {
            assert_eq!(black_box(call()), result);
        }
        let warm = t.elapsed().as_nanos() / 5;
        println!("0,0,{first},{warm},0,{result:.17}");
    }
}
