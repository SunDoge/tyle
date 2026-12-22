use tyle_vm::*;

#[test]
fn disabled_operations_refuse_linking_even_in_dead_code() {
    let location = Span { start: 8, end: 11 };
    let mut registry = Registry::default();
    let map = registry.declare("Table").unwrap();
    registry
        .define(map, Kind::Map(Type::I64, Type::I64))
        .unwrap();
    let ops = [
        (
            Op::Native(1, Native::Name, Box::new([0])),
            "reflection",
            cfg!(feature = "reflection"),
        ),
        (
            Op::Native(2, Native::Library(Library::BitNot), Box::new([2])),
            "stdlib",
            cfg!(feature = "stdlib"),
        ),
        (
            Op::Native(2, Native::Get, Box::new([3, 2])),
            "collections",
            cfg!(feature = "collections"),
        ),
        (Op::Yield(None), "tasks", cfg!(feature = "tasks")),
    ];
    for (op, name, enabled) in ops {
        let f = Function {
            name: "main".into(),
            params: 1,
            result: Type::Type,
            regs: Box::new([Type::Type, Type::Str, Type::I64, map]),
            code: [Op::Return(0), op, Op::Return(0)]
                .into_iter()
                .map(|op| Instruction { op, span: location })
                .collect(),
        };
        let module = verify_with(registry, Box::new([f])).unwrap().compact_ir();
        let mut slots = [Slot::default(); 8];
        let mut frames = [Frame::default(); 1];
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        let arg = Value::Type(Type::I64);
        if enabled {
            assert_eq!(module.missing_feature(), None);
            assert_eq!(vm.call("main", &[arg], 8), Ok(arg));
        } else {
            assert_eq!(module.missing_feature(), Some((name, location)));
            assert_eq!(vm.runtime.link(&module), Err(Trap::PermissionDenied));
            assert_eq!(
                vm.call_index(0, &[arg], 8),
                Err(Failure {
                    trap: Trap::PermissionDenied,
                    span: location
                })
            );
        }
        (registry, _) = module.into_ir();
    }
}

#[test]
fn native_entry_also_checks_feature_policy() {
    let mut rt = Runtime::default();
    let mut registry = Registry::default();
    let map = registry.declare("Table").unwrap();
    registry
        .define(map, Kind::Map(Type::I64, Type::I64))
        .unwrap();
    registry.validate().unwrap();
    let object = rt
        .heap
        .map(&registry, map, &[Value::I64(1), Value::I64(42)])
        .unwrap();
    let read = rt.invoke(&registry, &Native::Get, &[object, Value::I64(1)], &mut 10);
    assert_eq!(
        read,
        if cfg!(feature = "collections") {
            Ok(Value::I64(42))
        } else {
            Err(Trap::PermissionDenied)
        }
    );
}
