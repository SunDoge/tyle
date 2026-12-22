use tyle_vm::*;

fn arrays() -> (Registry, Type, Type) {
    let mut types = Registry::new("gc", 1);
    let row = types.declare("Row").unwrap();
    types.define(row, Kind::Array(Type::Str)).unwrap();
    let table = types.declare("Table").unwrap();
    types.define(table, Kind::Array(row)).unwrap();
    types.validate().unwrap();
    (types, row, table)
}

#[test]
fn a_late_parent_protects_an_earlier_window_and_duplicate_edges() {
    let (types, row, table) = arrays();
    let mut rt = Runtime::default();
    rt.heap.disable_incremental_gc();
    let s = rt.heap.text("shared payload").unwrap();
    let r = rt.heap.array(&types, row, &[s, s]).unwrap();
    for _ in 0..600 {
        rt.heap.text("garbage").unwrap();
    }
    let outer = rt.heap.array(&types, table, &[r, r]).unwrap();
    rt.heap.enable_incremental_gc();
    rt.heap.enable_incremental_gc();
    let root = rt.heap.persist(outer).unwrap();
    assert!(rt.collect_if_needed(&[]));
    assert!(rt.heap.live() > 3); // One window, not a full trace.
    for cycle in 0..16 {
        for _ in 0..96 {
            rt.heap.text("more garbage").unwrap();
        }
        assert!(rt.collect_if_needed(&[]));
        if cycle == 7 {
            rt.collect(&[]);
            assert_eq!(rt.heap.live(), 3);
        }
        assert_eq!(rt.heap.values(*root).unwrap(), &[r, r]);
        assert_eq!(rt.heap.values(r).unwrap(), &[s, s]);
        assert_eq!(rt.heap.as_str(s), Ok("shared payload"));
    }
    drop(root);
    for _ in 0..20 {
        for _ in 0..96 {
            rt.heap.text("garbage").unwrap();
        }
        rt.collect_if_needed(&[]);
    }
    assert_eq!(rt.heap.as_str(s), Err(Trap::InvalidHandle));
    assert_eq!(rt.heap.values(outer), Err(Trap::InvalidHandle));
}

#[test]
fn reuse_is_generational_and_preserves_unequal_payload_sizes() {
    let (types, row, _) = arrays();
    let mut rt = Runtime::default();
    rt.heap.enable_incremental_gc();
    let mut roots = [Value::Bool(false); 257];
    let mut expected = vec![String::new(); roots.len()];
    let mut seed = 123456u32;
    let mut stale = Vec::new();
    for i in 0..24000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let slot = (seed as usize) % roots.len();
        let text = format!("{i:08}-{}", "x".repeat((seed >> 24) as usize));
        let v = rt.heap.text(&text).unwrap();
        let a = rt.heap.array(&types, row, &[v, v]).unwrap();
        if matches!(roots[slot], Value::Ref(_)) {
            stale.push(roots[slot]);
        }
        roots[slot] = a;
        expected[slot] = text;
        if rt.collect_if_needed(&roots) {
            for (&root, want) in roots.iter().zip(&expected) {
                if want.is_empty() {
                    continue;
                }
                let fields = rt.heap.values(root).unwrap();
                assert_eq!(fields[0], fields[1]);
                assert_eq!(rt.heap.as_str(fields[0]).unwrap(), want);
            }
        }
        if i % 3001 == 0 {
            rt.collect(&roots);
        }
    }
    rt.collect(&roots);
    for old in stale {
        assert_eq!(rt.heap.values(old), Err(Trap::InvalidHandle));
    }
    assert_eq!(rt.heap.live(), 2 * roots.len());
}

#[test]
fn oversized_edges_and_saturation_fall_back_to_a_full_trace() {
    let (types, row, _) = arrays();
    let mut rt = Runtime::new(Limits {
        bytes: 16 << 20,
        ..Limits::default()
    });
    rt.heap.enable_incremental_gc();
    let text = rt.heap.text("still rooted").unwrap();
    let wide = rt.heap.array(&types, row, &vec![text; 65537]).unwrap();
    assert!(rt.collect_if_needed(&[]));
    assert_eq!(rt.heap.values(wide).unwrap().len(), 65537);
    for _ in 0..96 {
        rt.heap.text("discard").unwrap();
    }
    assert!(rt.collect_if_needed(&[text]));
    assert_eq!(rt.heap.live(), 1);
    assert_eq!(rt.heap.as_str(text), Ok("still rooted"));
    assert_eq!(rt.heap.values(wide), Err(Trap::InvalidHandle));
}

#[test]
fn small_budgets_keep_the_full_collection_path() {
    let mut rt = Runtime::new(Limits {
        objects: 16,
        ..Limits::default()
    });
    rt.heap.enable_incremental_gc();
    for _ in 0..100 {
        for _ in 0..8 {
            rt.heap.text("temporary").unwrap();
        }
        assert!(rt.collect_if_needed(&[]));
        assert_eq!(rt.heap.live(), 0);
    }
}

#[test]
fn fragmentation_triggers_compaction_then_steps_resume() {
    let mut rt = Runtime::default();
    rt.heap.enable_incremental_gc();
    let keep = rt.heap.text("keep").unwrap();
    let mut full = 0;
    for n in 0..40 {
        rt.heap.bytes(&vec![n; 16384 + usize::from(n)]).unwrap();
        assert!(rt.collect_if_needed(&[keep]));
        assert_eq!(rt.heap.as_str(keep), Ok("keep"));
        full = rt.heap.collections() - rt.heap.incremental_steps();
    }
    assert!((1..4).contains(&full));
    assert!(rt.heap.incremental_steps() > 30);
}

#[test]
fn host_can_compact_between_calls_before_the_next_scheduled_collection() {
    let mut rt = Runtime::default();
    assert!(!rt.heap.compaction_pending());
    rt.heap.enable_incremental_gc();
    let keep = rt.heap.text("keep").unwrap();
    let mut compactions = 0;
    for n in 0..40 {
        rt.heap.bytes(&vec![n; 16384 + usize::from(n)]).unwrap();
        assert!(rt.collect_if_needed(&[keep]));
        if rt.heap.compaction_pending() {
            rt.collect(&[keep]);
            compactions += 1;
            assert!(!rt.heap.compaction_pending());
        }
        assert_eq!(rt.heap.as_str(keep), Ok("keep"));
    }
    assert!(compactions > 0);
    assert_eq!(rt.heap.incremental_steps(), 40);
    assert_eq!(rt.heap.collections(), 40 + compactions);
}

#[test]
fn short_byte_classes_preserve_lengths_across_compaction() {
    let mut rt = Runtime::default();
    rt.heap.enable_incremental_gc();
    let mut roots = Vec::new();
    for cycle in 0..20 {
        roots.clear();
        for n in 0..=128 {
            let len = (n + cycle * 13) % 129;
            let s = rt.heap.text(&"z".repeat(len)).unwrap();
            roots.push(s);
        }
        assert!(rt.collect_if_needed(&roots));
        if cycle % 4 == 1 {
            rt.collect(&roots);
        }
        for (n, &s) in roots.iter().enumerate() {
            assert_eq!(
                rt.heap.as_str(s).unwrap(),
                "z".repeat((n + cycle * 13) % 129)
            );
        }
    }
    assert_eq!(rt.heap.incremental_steps(), 20);
}

#[test]
fn fixed_partitions_reuse_space_and_compact_under_pressure() {
    let buffer = &FixedBuffer::<131072>::new();
    let mut rt = Runtime::from_buffer(
        Limits {
            objects: 1024,
            atoms: 0,
            ..Limits::default()
        },
        &buffer,
    )
    .unwrap();
    let reserved = buffer.current_offset();
    rt.heap.enable_incremental_gc();
    let keep = rt.heap.text("retained").unwrap();
    let batch = |rt: &mut Runtime| {
        for _ in 0..96 {
            rt.heap.text("short").unwrap();
        }
        assert!(rt.collect_if_needed(&[keep]));
    };
    for _ in 0..50 {
        batch(&mut rt);
    }
    assert_eq!(rt.heap.incremental_steps(), 50);
    // Fill the byte partition past the pressure threshold. The values
    // partition still has room, but cannot satisfy a byte allocation.
    let mut roots = vec![keep];
    for _ in 0..64 {
        roots.push(rt.heap.bytes(&[42; 1024]).unwrap());
        if rt.collect_if_needed(&roots) && rt.heap.collections() > rt.heap.incremental_steps() {
            break;
        }
    }
    assert_eq!(rt.heap.collections(), rt.heap.incremental_steps() + 1);
    rt.collect(&[keep]);
    let steps = rt.heap.incremental_steps();
    batch(&mut rt);
    assert_eq!(rt.heap.incremental_steps(), steps + 1);
    assert_eq!(rt.heap.as_str(keep), Ok("retained"));
    assert_eq!(buffer.current_offset(), reserved);
}

#[test]
fn aborted_root_scan_restores_the_free_prefix() {
    let mut rt = Runtime::default();
    rt.heap.enable_incremental_gc();
    let keep = rt.heap.text("live").unwrap();
    rt.heap.text("discard").unwrap();
    rt.collect(&[keep]);
    let roots = std::iter::once(keep).chain(std::iter::from_fn(|| panic!("host iterator")));
    let failure =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.collect_roots(roots)));
    assert!(failure.is_err());
    assert_eq!(rt.heap.live(), 1);
    rt.heap.text("reuse").unwrap();
    assert_eq!(rt.heap.as_str(keep), Ok("live"));
    rt.collect(&[]);
    assert_eq!(rt.heap.live(), 0);
}

#[test]
fn rejected_array_never_retains_earlier_fields() {
    let (types, row, _) = arrays();
    let mut rt = Runtime::default();
    rt.heap.enable_incremental_gc();
    let stale = rt.heap.text("old").unwrap();
    rt.collect(&[]);
    let live = rt.heap.text("new").unwrap();
    let foreign = Runtime::default().heap.text("foreign").unwrap();
    for bad in [foreign, stale] {
        assert_eq!(
            rt.heap.array(&types, row, &[live, live, bad]),
            Err(Trap::InvalidHandle)
        );
    }
    assert_eq!(
        rt.heap.array(&types, row, &[live, Value::I64(4)]),
        Err(Trap::SignatureMismatch)
    );
    for _ in 0..96 {
        rt.heap.text("garbage").unwrap();
    }
    assert!(rt.collect_if_needed(&[]));
    assert_eq!(rt.heap.incremental_steps(), 1);
    assert_eq!(rt.heap.live(), 0);
}

#[test]
fn reverse_registration_duplicates_and_dropped_roots_across_windows() {
    let mut rt = Runtime::new(Limits {
        objects: 2048,
        ..Limits::default()
    });
    rt.heap.enable_incremental_gc();
    let values: Vec<_> = (0..1200).map(|_| rt.heap.text("root").unwrap()).collect();
    let mut guards = vec![];
    for &v in values.iter().rev() {
        guards.push(rt.heap.persist(v).unwrap());
    }
    for &v in &values[300..500] {
        guards.push(rt.heap.persist(v).unwrap());
    }
    guards.drain(..1200);
    for _ in 0..24 {
        for _ in 0..96 {
            rt.heap.text("unused").unwrap();
        }
        rt.collect_if_needed(&[]);
        for &v in &values[300..500] {
            assert_eq!(rt.heap.as_str(v), Ok("root"));
        }
    }
    assert!(rt.heap.incremental_steps() > 10);
    rt.collect(&[]);
    assert_eq!(rt.heap.live(), 200);
    for _ in 0..1848 {
        guards.push(rt.heap.persist(Value::Bool(false)).unwrap());
    }
    assert_eq!(rt.heap.persist(values[300]).unwrap_err(), Trap::HeapLimit);
    guards.clear();
    let _again = rt.heap.persist(values[300]).unwrap();
    rt.collect(&[]);
    assert_eq!(rt.heap.live(), 1);
}

#[test]
#[cfg(not(target_family = "wasm"))]
fn timed_sweep_resumes_and_clears_skipped_marks_before_full_trace() {
    let (types, row, _) = arrays();
    let mut rt = Runtime::default();
    rt.heap.set_gc_step_time(Some(std::time::Duration::ZERO));
    for _ in 0..40 {
        rt.heap.text("dead").unwrap();
    }
    let child = rt.heap.text("live").unwrap();
    let parent = rt.heap.array(&types, row, &[child]).unwrap();
    let pending = rt.heap.text("next").unwrap();
    for _ in 0..60 {
        rt.heap.text("dead").unwrap();
    }
    assert!(rt.collect_if_needed(&[parent]));
    assert_eq!(rt.heap.live(), 71);
    assert_eq!(rt.heap.as_str(pending), Ok("next"));
    for _ in 0..16 {
        rt.heap.text("dead").unwrap();
    }
    assert!(rt.collect_if_needed(&[parent]));
    assert_eq!(rt.heap.as_str(pending), Err(Trap::InvalidHandle));
    for _ in 0..16 {
        rt.heap.text("dead").unwrap();
    }
    let last = rt.heap.text("last").unwrap();
    rt.collect_if_needed(&[last, parent]);
    rt.collect(&[parent]);
    assert_eq!(rt.heap.live(), 2);
    assert_eq!(rt.heap.as_str(child), Ok("live"));
}

#[test]
fn large_numeric_buffers_need_no_edge_tracing() {
    let mut types = Registry::new("big", 1);
    let row = types.declare("Row").unwrap();
    types.define(row, Kind::Array(Type::I64)).unwrap();
    types.validate().unwrap();
    let mut rt = Runtime::default();
    let a = rt.heap.array(&types, row, &[Value::I64(0); 2048]).unwrap();
    assert!(rt.collect_if_needed(&[]));
    assert_eq!(rt.heap.incremental_steps(), 1);
    assert_eq!(rt.heap.values(a), Err(Trap::InvalidHandle));
    assert!(!rt.heap.compaction_pending());
}

#[test]
fn a_large_retained_set_cannot_force_a_maximal_sweep_on_every_small_burst() {
    let mut rt = Runtime::default();
    let roots: Vec<_> = (0..1024).map(|_| rt.heap.text("keep").unwrap()).collect();
    assert!(rt.collect_if_needed(&roots));
    assert_eq!(rt.heap.live(), 1024);

    // The first scan reclaimed nothing. Only one burst of that historical
    // debt may be added to the usual three bursts of work.
    for _ in 0..63 {
        rt.heap.text("discard").unwrap();
    }
    assert!(!rt.collect_if_needed(&[]));
    rt.heap.text("discard").unwrap();
    assert!(rt.collect_if_needed(&[]));
    assert_eq!(rt.heap.incremental_steps(), 2);
    assert_eq!(rt.heap.live(), 1024 + 64 - 4 * 64);
    rt.collect(&[]);
    assert_eq!(rt.heap.live(), 0);
}

#[test]
fn idle_step_respects_budget_roots_and_never_forces_full_gc() {
    let mut rt = Runtime::default();
    assert_eq!(rt.gc_step(&[], 1), GcStep::Idle);
    let root = rt.heap.text("keep").unwrap();
    for _ in 0..19 {
        rt.heap.text("temp").unwrap();
    }
    assert_eq!(rt.gc_step(&[root], 0), GcStep::Idle);
    assert_eq!(rt.gc_step(&[root], 5), GcStep::Swept { reclaimed: 4 });
    assert_eq!(rt.heap.as_str(root).unwrap(), "keep");
    assert_eq!(rt.gc_step(&[root], 1), GcStep::Swept { reclaimed: 1 });
    rt.heap.disable_incremental_gc();
    assert_eq!(rt.gc_step(&[root], 8), GcStep::Disabled);
    assert_eq!(rt.heap.collections(), 2);

    let mut rt = Runtime::new(Limits {
        objects: 16,
        ..Limits::default()
    });
    let root = rt.heap.text("keep").unwrap();
    assert_eq!(rt.gc_step(&[root], 8), GcStep::FullRequired);
    assert_eq!(rt.heap.collections(), 0);
    assert_eq!(rt.heap.as_str(root).unwrap(), "keep");
}
