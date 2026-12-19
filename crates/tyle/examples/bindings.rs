//! cargo run -q -p tyle --example bindings
use tyle::{Host, Tyle};

#[derive(Tyle)]
struct Request {
    base: i64,
    label: String,
}

fn score(req: Request) -> i64 {
    req.base.saturating_add(req.label.chars().count() as i64)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let script = Host::new()
        .bind("score", 10, score)
        .compile(include_str!("../../../examples/bindings.tyl"))?;
    let req = Request {
        base: 40,
        label: "你好".into(),
    };
    let answer = script.call::<i64>("run", (req,), 1000)?;
    assert_eq!(answer, 42);
    println!("{answer}");
    Ok(())
}
