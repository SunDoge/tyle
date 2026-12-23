//! Repeated edits in a long-lived process, including verification and VM lowering.
use std::{hint::black_box, time::Instant};
use tyle_compiler::Project;

struct Files<'a>(&'a str, &'a str, bool);
impl tyle_compiler::Loader for Files<'_> {
    fn load(&mut self, id: &str) -> Result<tyle_compiler::Sources, String> {
        if self.2 {
            let (path, src) = if id == "local" {
                ("main.tyl", self.1)
            } else {
                ("lib/helpers.tyl", self.0)
            };
            return Ok(vec![(path.into(), src.as_bytes().to_vec())]);
        }
        Ok(vec![
            ("helpers.tyl".into(), self.0.as_bytes().to_vec()),
            ("main.tyl".into(), self.1.as_bytes().to_vec()),
        ])
    }
    fn resolve(&mut self, _: &str, name: &str) -> Result<String, String> {
        Ok(name.into())
    }
}
fn main() {
    for layout in ["standalone", "one-package", "two-packages"] {
        let packages = layout == "two-packages";
        for n in [0, 8] {
            let mut prefix = String::new();
            for i in 0..250 {
                if packages && i == 20 {
                    prefix.push_str("pub ");
                }
                prefix.push_str(&format!("fn helper{i}(x:i64)->i64{{"));
                for j in 0..n {
                    let prev = if j == 0 {
                        "x".into()
                    } else {
                        format!("v{}", j - 1)
                    };
                    prefix.push_str(&format!("let v{j}={prev}+{i};"));
                }
                let last = if n == 0 {
                    "x".into()
                } else {
                    format!("v{}", n - 1)
                };
                prefix.push_str(&format!("{last}+{i}}}\n"));
            }
            let mut cases = vec![
                ("fresh", Project::default(), vec![]),
                ("syntax", Project::with_syntax_cache(), vec![]),
            ];
            #[cfg(feature = "incremental")]
            cases.push(("incremental", Project::incremental(), vec![]));
            for i in 0..110 {
                let entry = if packages {
                    format!(r#"import "local/lib";fn main()->i64{{lib::helper20({i})}}"#)
                } else {
                    format!("fn main()->i64{{helper20({i})}}")
                };
                let source = format!("{prefix}{entry}");
                for offset in 0..cases.len() {
                    let index = (i + offset) % cases.len();
                    let (_, project, times) = &mut cases[index];
                    let start = Instant::now();
                    let module = if layout != "standalone" {
                        project.compile("local", &mut Files(&prefix, &entry, packages), true)
                    } else {
                        project.compile_file(black_box(source.as_bytes()), true)
                    }
                    .unwrap();
                    let elapsed = start.elapsed().as_secs_f64() * 1e6;
                    black_box(module);
                    if i >= 9 {
                        times.push(elapsed);
                    }
                }
            }
            for (name, project, mut samples) in cases {
                samples.sort_unstable_by(f64::total_cmp);
                println!(
                    "layout={layout} lets={n} {name} median_us={:.2} p95_us={:.2} reused_tokens={}",
                    samples[50],
                    samples[95],
                    project.reused_tokens()
                );
                #[cfg(feature = "incremental")]
                if name == "incremental" {
                    println!("{:?}", project.incremental_stats());
                }
            }
        }
    }
}
