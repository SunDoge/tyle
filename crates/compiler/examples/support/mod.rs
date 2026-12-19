use std::fmt::Write;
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

pub fn source() -> (String, Vec<u8>, bool) {
    let mut args = std::env::args().skip(1);
    let input = args.next().expect("expected path or --functions N");
    let src = if input == "--functions" {
        generated(args.next().unwrap().parse().unwrap()).into_bytes()
    } else {
        std::fs::read(&input).unwrap()
    };
    (input, src, args.any(|arg| arg == "--compact-ir"))
}
