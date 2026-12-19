//! Keep cold-IR reconstruction and interpreter payload access in sync.
use tyle_compiler::compile;
use tyle_vm::*;

fn run(m: &VerifiedModule, fuel: u64) -> (Result<Value, Failure>, Vec<TraceFrame>) {
    let mut slots = vec![Slot::default(); m.slots_for_depth(64).unwrap()];
    let mut frames = [Frame::default(); 64];
    let mut trace = [TraceFrame::default(); 64];
    let mut vm = Vm::new(m, &mut slots, &mut frames);
    vm.set_trace_buffer(&mut trace);
    let result = vm.call("main", &[], fuel);
    (result, vm.trace().to_vec())
}

#[test]
fn archived_execution_spans_and_ir_roundtrip() {
    for src in [
        include_str!("../../../examples/sum.tyl"),
        include_str!("../../../examples/build.tyl"),
        include_str!("../../../examples/containers.tyl"),
        include_str!("../../../examples/tasks.tyl"),
        include_str!("../../../examples/closures.tyl"),
        include_str!("../../../examples/widths.tyl"),
        include_str!("../../../examples/utf8.tyl"),
        r#"fn sub(n:i64)->i64 {let x=n+3; if x<0{return x;} x/n}
           fn main()->i64{let mut n=0;while n<3 {n=n+1;} sub(n-3)}"#,
        r#"fn main()->bool{ let a="a"+"b"; let b="ab".to_lowercase(); a==b }"#,
        r#"import fn missing(n:i64)->i64; fn main()->i64{let mut n=0;while n<10{n=n+1;} missing(n)}"#,
        r#"#[suspend] import fn read()->i64; fn main()->i64{let mut n=0;while n<10{n=n+1;} select{x=read()=>x,else=>0}}"#,
    ] {
        for inspect in [false, true] {
            let m = compile(src.as_bytes()).unwrap();
            let original = format!("{:?}", m.functions());
            let budgets = [0, 1, 4, 8, 31, 1_000_000];
            let expected = budgets.map(|fuel| run(&m, fuel));
            let m = m.compact_ir().compact_ir();
            assert_eq!(budgets.map(|fuel| run(&m, fuel)), expected, "{src}");
            if inspect {
                assert_eq!(format!("{:?}", m.functions()), original);
                assert!(m.function("main").is_some());
            }
            let (registry, functions) = m.into_ir();
            assert_eq!(format!("{functions:?}"), original);
            verify_with(registry, functions).unwrap();
        }
    }
}

#[test]
fn spans_above_u32_remain_lossless() {
    let Some(big) = (u32::MAX as usize).checked_add(1) else {
        return;
    };
    let (registry, mut functions) = compile(include_bytes!("../../../examples/sum.tyl"))
        .unwrap()
        .into_ir();
    functions[0].code[0].span = Span {
        start: big,
        end: big,
    };
    let m = verify_with(registry, functions).unwrap().compact_ir();
    assert_eq!(run(&m, 0).0.unwrap_err().span.start, big);
}
