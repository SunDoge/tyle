use super::*;
use serde_json::{Value as Json, json};
use std::time::Instant;
use tyle_compiler::TestCase;

fn site(opt: &Options, bytes: &[u8], span: Span) -> Json {
    let fallback = opt.path.to_string_lossy();
    let (path, bytes, local) = opt.project.locate(span).unwrap_or((&fallback, bytes, span));
    let (line, column) = location(bytes, local.start);
    json!({"file":path,"line":line,"column":column,"start":local.start,"end":local.end})
}

pub(super) fn describe(opt: &Options, bytes: &[u8], case: &TestCase) -> Json {
    let mut item = site(opt, bytes, case.span);
    item["id"] = json!(case.id);
    item["function"] = json!(case.function);
    item["case"] = json!(case.case);
    item["ignored"] = json!(case.ignored);
    item["arguments"] = Json::Array(
        case.arguments
            .iter()
            .map(|a| {
                // Preserve non-JSON expressions as source, never execute them to list a case.
                let value = match serde_json::from_str::<Json>(&a.source) {
                    Ok(v @ (Json::Number(_) | Json::String(_) | Json::Bool(_))) => v,
                    _ => json!({"source":a.source}),
                };
                if let Some(name) = &a.name {
                    json!({"name":name,"value":value})
                } else {
                    value
                }
            })
            .collect(),
    );
    item
}

pub(super) fn run(
    opt: &Options,
    args: &cli::Test,
    bytes: &[u8],
    module: &VerifiedModule,
) -> ExitCode {
    let cases: Vec<_> = opt
        .project
        .test_cases()
        .iter()
        .filter(|case| {
            (!args.ignored || case.ignored)
                && args.filter.as_ref().is_none_or(|s| case.id.contains(s))
                && args.exact.as_ref().is_none_or(|s| case.id == *s)
        })
        .collect();
    if cases.is_empty() && (!args.list || args.exact.is_some()) {
        return report(
            opt,
            bytes,
            Diagnostic {
                code: "E402",
                message: "no matching #[test] cases".into(),
                span: Span::default(),
            },
        );
    }
    if args.list {
        if args.json {
            let tests: Vec<_> = cases.iter().map(|c| describe(opt, bytes, c)).collect();
            println!("{}", json!({"version":1,"tests":tests}));
        } else {
            for c in cases {
                println!("{}{}", c.id, if c.ignored { " (ignored)" } else { "" });
            }
        }
        return ExitCode::SUCCESS;
    }
    let Some(mut slots) = module.slots_for_depth(128).and_then(workspace) else {
        eprintln!("T000 cannot allocate workspace");
        return ExitCode::from(2);
    };
    let mut frames = [Frame::default(); 128];
    let (mut passed, mut failed, mut ignored) = (0, 0, 0);
    let mut trapped = false;
    let mut results = vec![];
    for case in cases {
        let name = &case.id;
        let mut item = if args.json {
            describe(opt, bytes, case)
        } else {
            Json::Null
        };
        if case.ignored && !args.ignored {
            ignored += 1;
            if args.json {
                item["status"] = json!("ignored");
                results.push(item);
            } else {
                println!("ignored {name}");
            }
            continue;
        }
        let mut vm = Vm::new(module, &mut slots, &mut frames);
        grant_stdio(&mut vm.runtime, module);
        if args.json {
            vm.runtime.grant_output(
                module.registry(),
                OutputStream::Stdout,
                std::sync::Arc::new(std::sync::Mutex::new(std::io::stderr())),
            );
        }
        vm.set_profiling(opt.profile);
        let start = Instant::now();
        let result = vm.call(name, &[], opt.fuel);
        let elapsed = start.elapsed();
        print_profile(name, &vm);
        let error = match result {
            Ok(Value::Bool(true)) => None,
            Ok(_) => Some(Diagnostic {
                code: "E403",
                message: format!("test {name} returned false").into(),
                span: case.span,
            }),
            Err(e) => {
                trapped = true;
                Some(Diagnostic {
                    code: e.trap.code(),
                    message: e.trap.to_string().into(),
                    span: e.span,
                })
            }
        };
        let ok = error.is_none();
        if ok {
            passed += 1;
        } else {
            failed += 1;
        }
        if args.json {
            item["status"] = json!(if ok { "passed" } else { "failed" });
            item["duration_ns"] = json!(elapsed.as_nanos());
            if let Some(d) = error {
                let mut info = site(opt, bytes, d.span);
                info["code"] = json!(d.code);
                info["message"] = json!(d.message);
                item["error"] = info;
            }
            results.push(item);
        } else {
            if let Some(d) = error {
                let _ = report(opt, bytes, d);
            }
            println!("{} {name}", if ok { "ok" } else { "FAILED" });
        }
    }
    if args.json {
        println!(
            "{}",
            json!({"version":1,"tests":results,"passed":passed,"failed":failed,"ignored":ignored})
        );
    } else {
        println!("{passed} passed, {failed} failed, {ignored} ignored");
    }
    if trapped {
        ExitCode::from(2)
    } else if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
