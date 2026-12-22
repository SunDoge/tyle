// Keep this binary single-test so other tests cannot pollute global counts.
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use std::alloc::System;
use tyle_vm::{Op::*, *};
#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn code(ops: impl IntoIterator<Item = Op>) -> Box<[Instruction]> {
    ops.into_iter()
        .map(|op| Instruction {
            op,
            span: Span::default(),
        })
        .collect()
}

#[test]
fn no_allocations_during_calls() {
    use Type::{Bool, I64};
    let recursive = Function {
        name: "go".into(),
        params: 1,
        result: Bool,
        regs: Box::new([Bool, Bool]),
        code: code([JumpIfFalse(0, 2), Call(1, 0, Box::new([0])), Return(0)]),
    };
    let divide = Function {
        name: "div".into(),
        params: 2,
        result: I64,
        regs: Box::new([I64, I64, I64]),
        code: code([Binary(2, Bin::Div, 0, 1), Return(2)]),
    };
    let caller = Function {
        name: "caller".into(),
        params: 2,
        result: Type::Type,
        regs: Box::new([I64, I64, I64, Type::Type]),
        code: code([Call(2, 1, Box::new([0, 1])), TypeOf(3, 2), Return(3)]),
    };
    let narrow = Function {
        name: "narrow".into(),
        params: 2,
        result: Type::F32,
        regs: Box::new([Type::U8, Type::U8, Type::U8, Type::F32]),
        code: code([Binary(2, Bin::Add, 0, 1), Convert(3, 2), Return(3)]),
    };
    let m = verify(Box::new([recursive, divide, caller, narrow])).unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut short_slots = [Slot::default(); 6];
    let mut short_frames = [Frame::default(); 2];
    let mut short = Vm::new(&m, &mut short_slots, &mut short_frames);
    let mut types = Registry::default();
    let void = types.declare("void").unwrap();
    types
        .define(
            void,
            Kind::Struct(Variant {
                name: "void".into(),
                shape: Shape::Named,
                fields: vec![],
            }),
        )
        .unwrap();
    let worker = Function {
        name: "work".into(),
        params: 1,
        result: void,
        regs: Box::new([I64, void]),
        code: code([Yield(Some(0)), Pack(1, 0, Box::new([])), Return(1)]),
    };
    let parent = Function {
        name: "start".into(),
        params: 1,
        result: I64,
        regs: Box::new([I64]),
        code: code([Spawn(0, Box::new([0])), Yield(None), Return(0)]),
    };
    let group = verify_with(types, Box::new([worker, parent])).unwrap();
    let mut task_slots = [Slot::default(); 32];
    let mut task_frames = [Frame::default(); 8];
    let mut tasks = Vm::new(&group, &mut task_slots, &mut task_frames);
    let region = Region::new(ALLOC);
    for _ in 0..100 {
        let mut task = tasks.task("start", &[Value::I64(7)], 100);
        if cfg!(feature = "tasks") {
            assert_eq!(task.resume(1), Some(Ok(Step::TimeSliceExpired)));
            assert_eq!(task.resume(1), Some(Ok(Step::Yielded(None))));
            assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(7))))));
            assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(7)))));
        } else {
            assert_eq!(group.missing_feature().unwrap().0, "tasks");
            assert_eq!(
                task.resume(1).unwrap().unwrap_err().trap,
                Trap::PermissionDenied
            );
        }
        assert_eq!(
            vm.call("narrow", &[Value::U8(1), Value::U8(2)], 3),
            Ok(Value::F32(3.0))
        );
        for (name, args, fuel, trap) in [
            (
                "narrow",
                &[Value::U8(255), Value::U8(1)][..],
                3,
                Trap::Overflow,
            ),
            ("go", &[Value::Bool(true)][..], 100, Trap::StackLimit),
            ("go", &[Value::Bool(true)], 3, Trap::OutOfFuel),
            ("go", &[], 2, Trap::SignatureMismatch),
            ("absent", &[], 2, Trap::UnknownFunction),
            (
                "caller",
                &[Value::I64(1), Value::I64(0)],
                5,
                Trap::DivisionByZero,
            ),
            (
                "caller",
                &[Value::I64(i64::MIN), Value::I64(-1)],
                5,
                Trap::Overflow,
            ),
        ] {
            assert_eq!(vm.call(name, args, fuel).unwrap_err().trap, trap);
        }
        let args = [Value::I64(4), Value::I64(2)];
        assert_eq!(
            short.call("caller", &args, 5).unwrap_err().trap,
            Trap::SlotLimit
        );
        assert_eq!(short.call("div", &args, 2), Ok(Value::I64(2)));
        assert_eq!(vm.call("caller", &args, 5), Ok(Value::Type(I64)));
        assert_eq!(
            vm.call("go", &[Value::Bool(false)], 2),
            Ok(Value::Bool(false))
        );
    }
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );

    // Once the pools have warmed up, reclaiming and reusing the same ranges
    // requires neither a temporary root list nor any new allocator calls.
    let mut rt = Runtime::default();
    rt.heap.enable_incremental_gc();
    let mut registry = Registry::new("allocation", 1);
    let row = registry.declare("Row").unwrap();
    registry.define(row, Kind::Array(Type::Str)).unwrap();
    registry.validate().unwrap();
    let mut batch = || {
        for _ in 0..96 {
            let s = rt.heap.text("allocation").unwrap();
            rt.heap.array(&registry, row, &[s; 4]).unwrap();
        }
        assert!(rt.collect_if_needed(&[]));
    };
    batch();
    let region = Region::new(ALLOC);
    for _ in 0..100 {
        batch();
    }
    assert_eq!(rt.heap.incremental_steps(), 101);
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations, stats.deallocations),
        (0, 0, 0)
    );
}
