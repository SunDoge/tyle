use tyle_vm::*;

#[test]
fn recursive_sendability_propagates_in_both_directions_of_a_cycle() {
    let mut types = Registry::default();
    let safe = types.declare("Safe").unwrap();
    let left = types.declare("Left").unwrap();
    let right = types.declare("Right").unwrap();
    let local = types.declare("Local").unwrap();
    types.define(safe, Kind::Array(safe)).unwrap();
    types.define(left, Kind::Array(right)).unwrap();
    types
        .define(
            right,
            Kind::Struct(Variant {
                name: "Right".into(),
                shape: Shape::Named,
                fields: vec![("left".into(), left), ("local".into(), local)],
            }),
        )
        .unwrap();
    types.define(local, Kind::Cell(Type::Bool)).unwrap();
    types.validate().unwrap();
    assert!(types.is_sendable(safe));
    assert!(!types.is_sendable(left));
    assert!(!types.is_sendable(right));
    assert!(!Registry::default().is_sendable(safe));

    // Immutable data may form a DAG. Bound the expanded copy, not just
    // the small number of objects in the sender's heap.
    let mut src = Runtime::default();
    let mut node = src.heap.array(&types, safe, &[]).unwrap();
    for _ in 0..10 {
        node = src.heap.array(&types, safe, &[node, node]).unwrap();
    }
    assert_eq!(
        MessagePayload::capture(
            &types,
            &src.heap,
            node,
            MessageLimits {
                nodes: 1024,
                bytes: 0
            }
        )
        .unwrap_err(),
        Trap::HeapLimit
    );
    for _ in 0..64 {
        node = src.heap.array(&types, safe, &[node]).unwrap();
    }
    assert_eq!(
        MessagePayload::capture(&types, &src.heap, node, MessageLimits::default()).unwrap_err(),
        Trap::HeapLimit
    );
}

#[test]
fn no_shared_handles_after_transfer_and_full_collection() {
    let limits = MessageLimits::default();
    let mut types = Registry::default();
    let ty = types.declare("Strings").unwrap();
    types.define(ty, Kind::Array(Type::Str)).unwrap();
    types.validate().unwrap();
    let mut src = Runtime::default();
    let mut dst = Runtime::default();
    let text = src.heap.borrow_text("source").unwrap();
    let data = src.heap.array(&types, ty, &[text, text]).unwrap();
    let msg = MessagePayload::capture(&types, &src.heap, data, limits).unwrap();
    src.collect(&[]);
    assert_eq!(
        MessagePayload::capture(&types, &src.heap, data, limits).unwrap_err(),
        Trap::InvalidHandle
    );
    let copy = msg.restore(&types, &mut dst.heap, limits).unwrap();
    dst.collect(&[copy]);
    assert_eq!(src.heap.values(copy), Err(Trap::InvalidHandle));
    assert_eq!(dst.heap.values(data), Err(Trap::InvalidHandle));
    for &s in dst.heap.values(copy).unwrap() {
        assert_eq!(dst.heap.as_str(s), Ok("source"));
    }
    dst.collect(&[]);
    assert_eq!(dst.heap.live(), 0);
}

#[test]
fn bounded_restore_preserves_host_roots_and_recovers_from_failure() {
    let limits = MessageLimits::default();
    let mut types = Registry::default();
    let strings = types.declare("Strings").unwrap();
    types.define(strings, Kind::Array(Type::Str)).unwrap();
    types.validate().unwrap();
    let mut src = Runtime::default();
    let text = src.heap.text("value").unwrap();
    let mut message = |n| {
        let v = src.heap.array(&types, strings, &vec![text; n]).unwrap();
        MessagePayload::capture(&types, &src.heap, v, limits).unwrap()
    };
    let mut dst = Runtime::new(Limits {
        objects: 5,
        ..Default::default()
    });
    let root = dst.heap.text("keep").unwrap();
    let before = dst.heap.collections();
    message(2)
        .restore_between_calls(&types, &mut dst, limits, &[root])
        .unwrap();
    assert_eq!(dst.heap.collections(), before);
    let restored = message(3)
        .restore_between_calls(&types, &mut dst, limits, &[root])
        .unwrap();
    assert_eq!(dst.heap.collections(), before + 1);
    assert_eq!(dst.heap.values(restored).unwrap().len(), 3);
    assert_eq!(
        message(4).restore_between_calls(&types, &mut dst, limits, &[root]),
        Err(Trap::HeapLimit)
    );
    assert_eq!(dst.heap.live(), 1);
    assert_eq!(dst.heap.as_str(root), Ok("keep"));
    message(3)
        .restore_between_calls(&types, &mut dst, limits, &[root])
        .unwrap();
}
