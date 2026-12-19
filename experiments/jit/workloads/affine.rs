#[inline(never)]
pub fn run(n: i64, seed: f64, scale: f64) -> f64 {
    let mut x = seed;
    let mut i = 0;
    while i < n {
        x = x * scale + 1.0;
        i += 1;
    }
    x
}
