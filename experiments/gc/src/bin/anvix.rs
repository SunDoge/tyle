//! Execute real BUILD.tyl entry points without invoking any build actions.
use std::{env, fs, hint::black_box, path::PathBuf, time::Instant};
use tyle_compiler::{Loader, Project, Sources};
use tyle_vm::{Frame, Limits, Runtime, Slot, Vm};

struct Inputs {
    repo: PathBuf,
    sdk: PathBuf,
    entry: &'static str,
}

impl Loader for Inputs {
    fn resolve(&mut self, _: &str, spec: &str) -> Result<String, String> {
        Ok(spec.to_owned())
    }

    fn load(&mut self, id: &str) -> Result<Sources, String> {
        let path = match id {
            "anvix" => self.sdk.clone(),
            "build" => self.repo.join(self.entry),
            "local/build_rules/distribution" => {
                self.repo.join("build_rules/distribution/bundle.tyl")
            }
            _ => return Err(format!("unexpected import {id}")),
        };
        let mut bytes = fs::read(&path).map_err(|e| e.to_string())?;
        if id == "build" {
            bytes.extend_from_slice(
                br#"
pub fn workload() -> Array<Rule> {
    build(BuildContext {
        package: ".", host: "x86_64-unknown-linux-gnu", target: "x86_64-unknown-linux-gnu",
        host_os: "linux", target_os: "linux", target_arch: "x86_64", target_abi: "gnu",
        target_env_key: "X86_64_UNKNOWN_LINUX_GNU", cross: false, release: true, zig: false,
    })
}
"#,
            );
        }
        Ok(vec![(path.display().to_string(), bytes)])
    }
}

fn main() {
    let mut files = Inputs {
        repo: env::args().nth(1).unwrap().into(),
        sdk: env::args().nth(2).unwrap().into(),
        entry: "",
    };
    println!("file,mode,rules,objects,reserved_bytes,collections,steps,p50_ns,p99_ns");
    for file in ["examples/tyle/BUILD.tyl", "release/BUILD.tyl", "BUILD.tyl"] {
        files.entry = file;
        let module = Project::default()
            .compile_with_prelude("build", &mut files, false, "anvix")
            .unwrap();
        let mut frames = [Frame::default(); 64];
        let mut slots = vec![Slot::default(); module.slots_for_depth(64).unwrap().min(1 << 20)];
        let mut count = None;
        for mode in ["off", "current", "incremental"] {
            let mut samples = Vec::with_capacity(1000);
            let mut stats = (0, 0, 0, 0);
            for i in 0..1100 {
                let start = Instant::now();
                let runtime = Runtime::new(Limits {
                    bytes: 64 << 20,
                    objects: 1 << 19,
                    ..Limits::default()
                });
                let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, runtime);
                if mode == "incremental" {
                    vm.runtime.heap.enable_incremental_gc();
                }
                vm.set_auto_gc(mode != "off");
                let rules = vm.call("workload", &[], 16_000_000).unwrap();
                let heap = &vm.runtime.heap;
                let n = black_box(heap.values(rules).unwrap()).len();
                assert!(n > 0);
                assert_eq!(*count.get_or_insert(n), n);
                stats = (
                    heap.live(),
                    heap.reserved(),
                    heap.collections(),
                    heap.incremental_steps(),
                );
                drop(vm);
                if i >= 100 {
                    samples.push(start.elapsed().as_nanos());
                }
            }
            samples.sort_unstable();
            let (live, reserved, gc, steps) = stats;
            println!(
                "{file},{mode},{},{live},{reserved},{gc},{steps},{},{}",
                count.unwrap(),
                samples[499],
                samples[989]
            );
        }
    }
}
