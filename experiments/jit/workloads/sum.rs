#[inline(never)]
pub fn run(n: i64, seed: i64, step: i64) -> i64 {
    let mut x = seed;
    let mut i = 0;
    while i < n {
        x += i;
        i += step;
    }
    x
}
