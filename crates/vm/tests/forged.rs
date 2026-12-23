use tyle_vm::{Op::*, *};

fn function(ops: Vec<Op>) -> Function {
    Function {
        name: "f".into(),
        params: 1,
        result: Type::I64,
        regs: Box::new([Type::Bool, Type::I64, Type::I64]),
        code: ops
            .into_iter()
            .map(|op| Instruction {
                op,
                span: Span::default(),
            })
            .collect(),
    }
}
fn reject(f: Function) -> &'static str {
    verify(Box::new([f])).unwrap_err().message
}
fn one() -> Op {
    Const(1, Value::I64(1))
}

#[test]
fn structural_errors_even_in_dead_code() {
    for op in [
        Jump(usize::MAX),
        JumpIfFalse(1, 0),
        JumpIfFalse(0, 3),
        Call(1, 1, Box::new([0])),
        Call(1, 0, Box::new([])),
        Call(1, 0, Box::new([1])),
        Call(0, 0, Box::new([0])),
        Call(1, 0, Box::new([usize::MAX])),
        Move(42, 42),
        Convert(1, 0),
        Convert(2, 1),
        Const(2, Value::F64(1.0)),
        Move(1, 0),
        Neg(1, 0),
        Binary(0, Bin::Eq, 1, 0),
        Binary(1, Bin::Lt, 1, 2),
        TypeOf(1, 2),
        Return(0),
        Const(0, Value::I64(2)),
    ] {
        assert_eq!(
            reject(function(vec![one(), Return(1), op])),
            "invalid instruction"
        )
    }
    assert_eq!(reject(function(vec![one()])), "reachable fallthrough");
}
#[test]
fn intersection_and_entry_boundary() {
    for ops in [
        vec![JumpIfFalse(0, 3), one(), Jump(4), Jump(4), Return(1)],
        vec![Move(2, 1), one(), JumpIfFalse(0, 0), Return(2)],
        vec![
            JumpIfFalse(0, 3),
            Move(2, 1),
            Jump(4),
            one(),
            JumpIfFalse(0, 1),
            Return(1),
        ],
        // First visit to return has a value. Revisit after the longer path removes it.
        vec![
            JumpIfFalse(0, 4),
            Jump(2),
            Jump(3),
            Jump(5),
            one(),
            Return(1),
        ],
        vec![Neg(1, 1), Return(1)],
    ] {
        assert_eq!(reject(function(ops)), "uninitialized register")
    }
    verify(Box::new([function(vec![
        JumpIfFalse(0, 3),
        one(),
        Jump(4),
        one(),
        Return(1),
    ])]))
    .unwrap();
}
#[test]
fn hostile_counts() {
    let mut f = function(vec![Jump(0)]);
    f.params = usize::MAX;
    assert_eq!(reject(f), "invalid function metadata");
    let mut f = function(vec![Jump(0)]);
    f.regs = vec![Type::Bool; MAX_REGS + 1].into();
    assert_eq!(reject(f), "module limit exceeded");
    assert_eq!(
        reject(function((0..=MAX_CODE).map(|_| Jump(0)).collect())),
        "module limit exceeded"
    );
    assert_eq!(
        reject(function(vec![Call(1, 0, vec![0; MAX_CODE * 4 + 1].into())])),
        "module limit exceeded"
    );
    // The budget is shared across functions, even for many tiny bodies.
    let funcs = (0..=MAX_CODE / 8)
        .map(|i| Function {
            name: format!("f{i}").into(),
            ..function(vec![Jump(0); 8])
        })
        .collect();
    assert_eq!(verify(funcs).unwrap_err().message, "module limit exceeded");
}

#[test]
fn fixed_point_budget() {
    // Each delayed branch skips a different definition. Each loss forces
    // another pass down a long common tail, despite a small instruction count.
    let mut ops = vec![];
    for r in 1..=20 {
        let branch = ops.len();
        ops.push(JumpIfFalse(0, branch + 3));
        ops.push(Const(r, Value::I64(0)));
        let next = branch + 4 + r * 4;
        ops.push(Jump(next));
        for _ in 0..=r * 4 {
            ops.push(Move(0, 0))
        }
    }
    for _ in 0..40000 {
        ops.push(Move(0, 0))
    }
    ops.push(one());
    ops.push(Return(1));
    let mut f = function(ops);
    let mut regs = vec![Type::I64; 21];
    regs[0] = Type::Bool;
    f.regs = regs.into();
    assert_eq!(reject(f), "verification budget exceeded");
}

#[test]
fn every_read_requires_initialization() {
    for op in [
        Move(2, 1),
        Neg(2, 1),
        Binary(2, Bin::Add, 2, 1),
        Binary(0, Bin::Lt, 1, 2),
        Binary(0, Bin::Ne, 2, 1),
        Return(1),
    ] {
        assert_eq!(
            reject(function(vec![op, one(), Return(1)])),
            "uninitialized register"
        );
    }
    let mut f = function(vec![TypeOf(2, 1), one(), Return(1)]);
    f.regs[2] = Type::Type;
    assert_eq!(reject(f), "uninitialized register");
    for op in [JumpIfFalse(2, 1), Call(1, 0, Box::new([2]))] {
        let mut f = function(vec![op, one(), Return(1)]);
        f.regs[2] = Type::Bool;
        assert_eq!(reject(f), "uninitialized register");
    }
}

#[test]
fn metadata_and_unreachable_fallthrough() {
    assert_eq!(reject(function(vec![])), "invalid function metadata");
    let mut f = function(vec![one(), Return(1)]);
    f.code[0].span = Span { start: 1, end: 0 };
    assert_eq!(reject(f), "invalid instruction");
    assert_eq!(
        verify(Box::new([function(vec![Jump(0)]), function(vec![Jump(0)])]))
            .unwrap_err()
            .message,
        "invalid function metadata"
    );
    verify(Box::new([function(vec![one(), Return(1), Move(1, 2)])])).unwrap();
    assert_eq!(
        reject(function(vec![one(), JumpIfFalse(0, 0)])),
        "reachable fallthrough"
    );
}

#[test]
fn bypassed_variant_test_traps_before_payload_read() {
    let mut types = Registry::default();
    let ty = types.declare("Build").unwrap();
    types
        .define(
            ty,
            Kind::Enum(vec![
                Variant {
                    name: "Skip".into(),
                    shape: Shape::Unit,
                    fields: vec![],
                },
                Variant {
                    name: "Code".into(),
                    shape: Shape::Tuple,
                    fields: vec![("0".into(), Type::I64)],
                },
            ]),
        )
        .unwrap();
    let mut f = function(vec![Pack(0, 0, Box::new([])), Read(1, 0, 1, 0), Return(1)]);
    f.params = 0;
    f.regs = Box::new([ty, Type::I64]);
    let m = verify_with(types, Box::new([f])).unwrap();
    assert_eq!(m.frame_size(0), Some(3));
    let mut slots = [Slot::default(); 3];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(
        vm.call("f", &[], 20).unwrap_err().trap,
        Trap::InvalidVariant
    );
}

#[test]
fn jump_into_fused_move_and_charge_at_original_pc() {
    let mut f = function(vec![
        one(),
        JumpIfFalse(0, 3),
        Binary(1, Bin::Add, 1, 1),
        Move(2, 1),
        Return(2),
    ]);
    f.code[3].span = Span { start: 42, end: 44 };
    let m = verify(Box::new([f])).unwrap();
    let mut slots = [Slot::default(); 3];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    for (flag, budget, answer) in [(false, 4, 1), (true, 5, 2)] {
        let args = [Value::Bool(flag)];
        assert_eq!(
            vm.call("f", &args, budget - 2),
            Err(Failure {
                trap: Trap::OutOfFuel,
                span: Span { start: 42, end: 44 }
            })
        );
        assert_eq!(vm.call("f", &args, budget), Ok(Value::I64(answer)));
    }
}

#[test]
fn small_arrays_charge_for_referenced_payloads() {
    let mut types = Registry::default();
    let array = types.declare("Vec<str>").unwrap();
    types.define(array, Kind::Array(Type::Str)).unwrap();
    let payload = "hello";
    let functions = [0usize, 1, 4, 5].map(|count| {
        let mut f = function(vec![
            Native(1, tyle_vm::Native::Array(array), vec![0; count].into()),
            Return(1),
        ]);
        f.name = format!("array{count}").into();
        f.regs = Box::new([Type::Str, array]);
        f.result = array;
        f
    });
    let module = verify_with(types, Box::new(functions)).unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    if !cfg!(feature = "collections") {
        assert_eq!(module.missing_feature().unwrap().0, "collections");
        assert_eq!(vm.runtime.link(&module), Err(Trap::PermissionDenied));
        return;
    }
    let value = vm.runtime.heap.text(payload).unwrap();

    for count in [0, 1, 4, 5] {
        let name = format!("array{count}");
        let fuel = 3 + (count * payload.len()) as u64;
        assert_eq!(
            vm.call(&name, &[value], fuel - 1).unwrap_err().trap,
            Trap::OutOfFuel
        );
        let result = vm.call(&name, &[value], fuel).unwrap();
        assert_eq!(vm.runtime.heap.values(result).unwrap(), vec![value; count]);
    }
}

#[test]
#[cfg(feature = "collections")]
fn collecting_a_branch_preserves_the_shorter_snapshot() {
    use tyle_vm::Native::{Array, CollectFinish, CollectPush};
    let mut types = Registry::default();
    let array = types.declare("Vec<i64>").unwrap();
    types.define(array, Kind::Array(Type::I64)).unwrap();
    let mut f = function(vec![
        Native(1, Array(array), Box::new([])),
        Native(2, CollectPush, Box::new([1, 0])),
        Native(3, CollectPush, Box::new([2, 0])),
        Native(4, CollectFinish, Box::new([3])),
        Native(5, CollectFinish, Box::new([2])),
        Return(5),
    ]);
    f.regs = Box::new([Type::I64, array, array, array, array, array]);
    f.result = array;
    let module = verify_with(types, Box::new([f])).unwrap();
    let mut slots = [Slot::default(); 8];
    let mut frames = [Frame::default()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    let result = vm.call("f", &[Value::I64(42)], 100).unwrap();
    assert_eq!(vm.runtime.heap.values(result).unwrap(), &[Value::I64(42)]);
}

#[test]
fn projections_cannot_elevate_read_only_access() {
    let mut types = Registry::default();
    let read = types.declare("Read").unwrap();
    let write = types.declare("Write").unwrap();
    let vector = types.declare("Items").unwrap();
    let view = types.declare("View").unwrap();
    types.define(read, Kind::Ref(Type::I64)).unwrap();
    types.define(write, Kind::MutRef(Type::I64)).unwrap();
    types.define(vector, Kind::Array(Type::I64)).unwrap();
    types.define(view, Kind::Ref(vector)).unwrap();
    use tyle_vm::Native::{RefProject, RefPush, RefSet};
    assert_eq!(RefSet.signature(&types, &[read, Type::I64]), None);
    assert_eq!(RefPush.signature(&types, &[view, Type::I64]), None);
    assert_eq!(RefProject(write, None).signature(&types, &[read]), None);
    assert_eq!(
        RefProject(write, None).signature(&types, &[view, Type::I64]),
        None
    );
    assert_eq!(
        RefProject(read, None).signature(&types, &[view, Type::I64]),
        Some(read)
    );
}
