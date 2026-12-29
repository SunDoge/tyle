//! cargo run -p tyle --example isolate
use tyle::Host;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Only the host decides which entry points can exchange a message.
    let script = Host::new().compile(
        r#"
        struct Update { label: str, rows: Vec<i64> }

        #[sendable]
        pub fn prepare(n: i64) -> Update {
            Update { label: "rows", rows: Vec::<i64>(n, n + 2) }
        }

        #[sendable]
        pub fn apply(update: Update) -> i64 {
            if update.label == "rows" {
                return update.rows[0] + update.rows[1];
            }
            0
        }
    "#,
    )?;
    let route = script.module().route("prepare", "apply")?;
    let mut ui = script.workspace()?;
    let mut receiver = ui.isolate()?;

    // Independent stacks and heaps, shared immutable code. A join handle can
    // transport the owned message even after the worker has exited.
    let worker = std::thread::spawn(move || {
        let mut workspace = script.workspace()?;
        workspace.isolate()?.send(&route, (20i64,))
    });
    let update = worker.join().expect("worker panicked")?;
    let total = receiver.receive::<i64>(update)?;
    println!("{total}");
    Ok(())
}
