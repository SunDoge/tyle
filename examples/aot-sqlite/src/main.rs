mod report {
    include!(concat!(env!("OUT_DIR"), "/report.rs"));
}

#[derive(Default)]
struct Ledger(Vec<i64>);

impl report::Host for Ledger {
    fn record(&mut self, value: i64) -> Result<(), String> {
        self.0.push(value);
        Ok(())
    }
}

fn main() {
    assert!(report::version().unwrap() >= 3_000_000);
    let mut ledger = Ledger::default();
    let mut isolate = report::Isolate::default();
    // SQLITE_ERROR is a normal application error. The isolate remains usable.
    assert_eq!(isolate.missing_table().unwrap(), Err(1));
    assert_eq!(isolate.minimum().unwrap(), Ok(i64::MIN));
    let total = isolate.report(&mut ledger).unwrap().unwrap();
    assert_eq!(ledger.0, [42]);
    println!("{total}");
}
