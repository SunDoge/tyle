//! Compare last-name lookup, isolated calls and repeated calls on a warm VM.
use std::{hint::black_box, time::Instant};
use tyle::Host;
fn main() {
    println!("functions,lookup_ns,isolated_ns,session_ns");
    for n in [8, 256] {
        let src = (0..n)
            .map(|i| format!("pub fn entry{i}(n:i64)->i64{{ n+1 }}\n"))
            .collect::<String>();
        let script = Host::new().compile(&src).unwrap();
        let name = format!("entry{}", n - 1);
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..200000 {
                black_box(
                    script
                        .module()
                        .function::<(i64,), i64>(black_box(&name))
                        .unwrap(),
                );
            }
            let lookup = start.elapsed().as_nanos() / 200000;
            let start = Instant::now();
            for i in 0..20000i64 {
                assert_eq!(script.call::<i64>(&name, (i,), 100).unwrap(), i + 1);
            }
            let one = start.elapsed().as_nanos() / 20000;
            let mut workspace = script.workspace().unwrap();
            let mut session = workspace.session().unwrap();
            let start = Instant::now();
            for i in 0..20000i64 {
                assert_eq!(session.call::<i64>(&name, (i,), 100).unwrap(), i + 1);
            }
            let reused = start.elapsed().as_nanos() / 20000;
            println!("{n},{lookup},{one},{reused}");
        }
    }
}
