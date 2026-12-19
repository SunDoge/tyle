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
    let mut script = Host::new().bind("score", 10, score).load_file(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/bindings.tyl"
    ))?;
    let req = Request {
        base: 40,
        label: "你好".into(),
    };
    let answer = script.call::<i64>("run", (req,))?;
    assert_eq!(answer, 42);
    println!("{answer}");
    Ok(())
}
