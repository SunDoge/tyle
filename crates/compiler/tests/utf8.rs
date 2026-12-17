use tyle_compiler::compile;
use tyle_vm::*;

#[test]
fn utf8_example_and_checked_conversion() {
    let module = compile(include_bytes!("../../../examples/utf8.tyl")).unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(3)));

    let module = compile(
        br#"
        fn read(b:bytes)->str {
            let result = str.from_utf8(b);
            return match result { .Ok(s) => s, .Err(e) => e, };
        }
        fn view(s:str)->bytes { return s.bytes(); }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    for invalid in [
        &[255][..],
        &[0xc0, 0x80],
        &[0xed, 0xa0, 0x80],
        &[0xf0, 0x9f],
    ] {
        let input = vm.runtime.heap.bytes(invalid).unwrap();
        let output = vm.call("read", &[input], 1000).unwrap();
        assert_eq!(vm.runtime.heap.as_str(output), Ok("invalid UTF-8"));
    }
    let input = vm.runtime.heap.bytes("a\0🦀".as_bytes()).unwrap();
    let ptr = vm.runtime.heap.as_bytes(input).unwrap().as_ptr();
    let text = vm.call("read", &[input], 1000).unwrap();
    assert_eq!(vm.runtime.heap.as_str(text).unwrap().as_ptr(), ptr);
    let live = vm.runtime.heap.live();
    let view = vm.call("view", &[text], 1000).unwrap();
    assert_eq!(vm.runtime.heap.live(), live);
    vm.runtime.collect(&[view]);
    assert_eq!(vm.runtime.heap.as_str(text), Ok("a\0🦀"));
    assert_eq!(vm.runtime.heap.as_bytes(view).unwrap(), "a\0🦀".as_bytes());
    vm.runtime.collect(&[]);
    assert_eq!(vm.runtime.heap.as_str(text), Err(Trap::InvalidHandle));
}

#[test]
fn iterators_match_rust_and_do_linear_work() {
    let module = compile(
        br#"
        fn forward(s:str)->u32 {return s.chars().sum();}
        fn reverse(s:str)->u32 {
            let mut total:u32 = 0;
            for (i, c) in s.chars().rev().filter(|x| x != 0).enumerate() {
                if i == 1 {continue;}
                total = total * 2 + c;
            }
            return total;
        }
        fn length(s:str)->i64 {return s.len();}
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    for s in ["", "a", "aé界🦀", "\0e\u{301}", "\u{10ffff}🦀x"] {
        let input = vm.runtime.heap.text(s).unwrap();
        let expected = s
            .chars()
            .rev()
            .filter(|&x| x != '\0')
            .enumerate()
            .filter(|(i, _)| *i != 1)
            .fold(0, |a, (_, c)| a * 2 + c as u32);
        assert_eq!(
            vm.call("length", &[input], 100),
            Ok(Value::I64(s.len() as i64))
        );
        assert_eq!(vm.call("reverse", &[input], 1000), Ok(Value::U32(expected)));
        assert_eq!(
            vm.call("forward", &[input], 1000),
            Ok(Value::U32(s.chars().map(u32::from).sum()))
        );
    }
    let input = vm.runtime.heap.text(&"a".repeat(1000)).unwrap();
    let before = vm.runtime.heap.live();
    assert_eq!(vm.call("forward", &[input], 20_000), Ok(Value::U32(97000)));
    assert_eq!(vm.runtime.heap.live(), before);
}

#[test]
fn host_buffers_survive_gc_and_work_with_json_logs_and_concat() {
    let borrowed = String::from("\"你好\"");
    let owned = borrowed.clone();
    let pointers = [borrowed.as_ptr(), owned.as_ptr()];
    let module = compile(
        br#"
        fn view(s:str)->bytes{return s.bytes();}
        fn read(s:str)->str{
            let ok = build::action(s,s);
            return match json::decode(str,s) { .Ok(t) => s + t, .Err(e) => e, };
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime.allow_actions();
    let inputs = [
        vm.runtime.heap.borrow_text(&borrowed).unwrap(),
        vm.runtime.heap.take_text(owned).unwrap(),
    ];
    for (input, ptr) in inputs.into_iter().zip(pointers) {
        let view = vm.call("view", &[input], 100).unwrap();
        vm.runtime.collect(&[view, inputs[1]]);
        assert_eq!(vm.runtime.heap.as_bytes(view).unwrap().as_ptr(), ptr);
        let output = vm.call("read", &[input], 1000).unwrap();
        assert_eq!(vm.runtime.heap.as_str(output), Ok("\"你好\"你好"));
    }
    assert_eq!(
        vm.runtime.action_iter().collect::<Vec<_>>(),
        vec![(borrowed.as_str(), borrowed.as_str()); 2]
    );
}

#[test]
fn ownership_limits_and_untrusted_offsets() {
    let mut rt = Runtime::new(Limits {
        bytes: 8192,
        ..Limits::default()
    });
    rt.heap.borrow_text("x").unwrap();
    let initial = rt.heap.reserved();
    let text = String::with_capacity(1024);
    let capacity = text.capacity();
    rt.heap.take_text(text).unwrap();
    assert_eq!(rt.heap.reserved(), initial + capacity);
    rt.collect(&[]);
    assert_eq!(rt.heap.reserved(), initial);
    assert_eq!(
        rt.heap.take_text(String::with_capacity(9000)),
        Err(Trap::HeapLimit)
    );
    let mut fixed = Heap::new(Limits {
        storage: Storage::Fixed,
        ..Limits::default()
    });
    assert_eq!(fixed.take_text(String::from("x")), Err(Trap::HeapLimit));
    let v = rt.heap.borrow_text("🦀").unwrap();
    let types = Registry::new("main", 1);
    for reverse in [true, false] {
        for index in [-1, 1, 2, 3, i64::MAX] {
            assert_eq!(
                rt.invoke(
                    &types,
                    &Native::ScalarAt { reverse },
                    &[v, Value::I64(index)],
                    &mut 10
                ),
                Err(Trap::Bounds)
            );
        }
    }
}

#[test]
fn reject_ambiguous_indexing_and_wrong_receivers() {
    for expr in [
        "\"abc\".get(0)",
        "\"abc\"[0]",
        "str.from_utf8(\"abc\")",
        "b\"x\".chars().sum()",
        "42.bytes()",
    ] {
        assert!(
            compile(format!("fn main()->bool{{let x={expr};return true;}}").as_bytes()).is_err()
        );
    }
}

#[test]
fn raw_octets_keep_their_width_through_iteration() {
    let m = compile(
        br#"
        fn first(b:bytes)->u8{b.get(0)}
        fn last(b:bytes)->u8{for x in b.iter().rev(){return x;} 0}
        fn total(b:bytes)->i64{b.iter().fold(0, |n,x| n+i64(x))}
        fn zip(b:bytes)->u8{for (x,y) in b.iter().zip(b){return x+y;} 0}
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let data = vm.runtime.heap.bytes(&[0, 128, 255]).unwrap();
    for (name, expected) in [
        ("first", Value::U8(0)),
        ("last", Value::U8(255)),
        ("total", Value::I64(383)),
        ("zip", Value::U8(0)),
    ] {
        assert_eq!(vm.call(name, &[data], 10000), Ok(expected));
    }
}
