#[inline(never)]
pub fn run(n: i64, seed: i64, cut: i64) -> i64 {
    let mut x = seed;
    let mut i = 0;
    while i < n {
        if x < cut {
            x = x * 3 + 7;
        } else {
            x -= 97;
        }
        i += 1;
    }
    x
}
