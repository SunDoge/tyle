use tyle_compiler::compile;
use tyle_vm::*;

fn run(module: &VerifiedModule, n: i64) -> Result<Value, Trap> {
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    Vm::new(module, &mut slots, &mut [Frame::default(); 8])
        .call("main", &[Value::I64(n)], 10000)
        .map_err(|e| e.trap)
}

#[test]
fn nested_constructors_forward_fields_inside_loops() {
    let m = compile(
        br#"
        struct Point { x:i64, y:i64 }
        struct Wrapper { point:Point }
        fn wrap(x:i64)->Wrapper { Wrapper{point:point(x)} }
        fn point(x:i64)->Point { Point{x:x, y:2} }
        fn main(n:i64)->i64 {
            let mut sum=0;
            for i in 0..n {
                let p=wrap(i+1);
                sum=sum+p.point.x+p.point.y;
            }
            sum
        }
    "#,
    )
    .unwrap();
    let f = m.function("main").unwrap();
    assert!(
        f.code
            .iter()
            .all(|i| !matches!(i.op, Op::Call(..) | Op::Pack(..) | Op::Read(..))),
        "{f:?}"
    );
    assert_eq!(run(&m, 0), Ok(Value::I64(0)));
    assert_eq!(run(&m, 4), Ok(Value::I64(18)));
}

#[test]
fn snapshot_survives_mutation_and_branch_join() {
    let m = compile(
        br#"
        struct Snapshot { value:i64 }
        fn save(x:i64)->Snapshot { Snapshot{value:x} }
        fn main(n:i64)->i64 {
            let mut x=0;
            let mut sum=0;
            while x<n {
                let old=save(x);
                x=x+1;
                if x==2 { continue; }
                sum=sum+old.value;
            }
            sum
        }
    "#,
    )
    .unwrap();
    assert!(
        !m.function("main")
            .unwrap()
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Call(..)))
    );
    assert_eq!(run(&m, 5), Ok(Value::I64(9)));
}

#[test]
fn unused_result_keeps_checked_arguments_and_zero_trip_guard() {
    let m = compile(
        br#"
        struct Pair { a:i64,b:i64 }
        fn pair(a:i64,b:i64)->Pair { Pair{a:a,b:b} }
        fn main(n:i64)->i64 {
            for i in 0..n {
                let unused=pair(1/i,9223372036854775807+n);
            }
            42
        }
    "#,
    )
    .unwrap();
    assert_eq!(run(&m, 0), Ok(Value::I64(42)));
    assert_eq!(run(&m, 1), Err(Trap::DivisionByZero));
}

#[test]
fn recursive_constructor_stays_a_call() {
    let m = compile(
        br#"
        struct Item { x:i64 }
        fn recur()->Item { Item{x:recur().x} }
        fn main(n:i64)->i64 {
            for i in 0..n { let unused=recur(); }
            0
        }
    "#,
    )
    .unwrap();
    assert_eq!(run(&m, 0), Ok(Value::I64(0)));
    assert_eq!(run(&m, 1), Err(Trap::StackLimit));
}

#[test]
fn rejected_rewrite_retains_original_module() {
    let m = compile(b"fn main(n:i64)->i64{n}").unwrap();
    let invalid = Function {
        name: "main".into(),
        params: 0,
        result: Type::I64,
        regs: Box::new([]),
        code: Box::new([Instruction {
            op: Op::Jump(1),
            span: Span::default(),
        }]),
    };
    assert_eq!(
        run(&m.try_rewrite(Box::new([invalid])), 42),
        Ok(Value::I64(42))
    );
}

#[test]
fn shared_array_keeps_its_independent_snapshot() {
    let m = compile(
        br#"
        struct List { items:Vec<i64> }
        fn empty()->List { List{items:Vec<i64>()} }
        fn add(list:List,x:i64)->List { List{items:list.items.push(x)} }
        fn main(n:i64)->i64 {
            let mut sum=0;
            for i in 0..n {
                let a=add(empty(),i);
                let b=add(a,10);
                sum=sum+a.items.len()+b.items.get(0)+b.items.get(1);
            }
            sum
        }
    "#,
    )
    .unwrap();
    let f = m.function("main").unwrap();
    assert!(!f.code.iter().any(|i| matches!(i.op, Op::Call(..))));
    assert_eq!(
        f.code
            .iter()
            .filter(|i| matches!(i.op, Op::Native(_, Native::Push, _)))
            .count(),
        1
    );
    assert_eq!(run(&m, 4), Ok(Value::I64(50)));
}

#[test]
fn private_append_chain_fuses_and_only_constant_fields_leave_loop() {
    let m = compile(
        br#"
        struct Property { value:i64 }
        fn property(x:i64)->Property { Property{value:x} }
        fn main(n:i64)->i64 {
            let mut sum=0;
            for i in 0..n {
                let xs=Vec<Property>().push(property(7)).push(property(i));
                sum=sum+xs.get(0).value+xs.get(1).value;
            }
            sum
        }
    "#,
    )
    .unwrap();
    let f = m.function("main").unwrap();
    let header = f
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, i)| match i.op {
            Op::Jump(t) if t < pc => Some(t),
            _ => None,
        })
        .unwrap();
    assert!(
        f.code[..header]
            .iter()
            .any(|i| matches!(i.op, Op::Pack(..)))
    );
    assert!(
        f.code[header..]
            .iter()
            .any(|i| matches!(i.op, Op::Pack(..)))
    );
    assert!(
        !f.code
            .iter()
            .any(|i| matches!(i.op, Op::Native(_, Native::Push, _)))
    );
    assert_eq!(
        f.code
            .iter()
            .enumerate()
            .filter_map(|(pc, i)| match &i.op {
                Op::Native(_, Native::Array(_), a) => Some((pc >= header, a.len())),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [(true, 2)]
    );
    assert_eq!(run(&m, 0), Ok(Value::I64(0)));
    assert_eq!(run(&m, 4), Ok(Value::I64(34)));
}

#[test]
fn append_does_not_cross_a_checked_expression() {
    let m = compile(
        br#"
        fn main(n:i64)->i64 {
            let mut sum=0;
            for i in 0..n {
                let xs=Vec<i64>(5).push(4/i);
                sum=sum+xs.get(0);
            }
            sum
        }
    "#,
    )
    .unwrap();
    assert!(
        m.function("main")
            .unwrap()
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Native(_, Native::Push, _)))
    );
    assert_eq!(run(&m, 0), Ok(Value::I64(0)));
    assert_eq!(run(&m, 1), Err(Trap::DivisionByZero));
}

#[test]
fn nested_and_sequential_loops_keep_dynamic_values_local() {
    let m = compile(
        br#"
        struct Pair { a:i64, b:i64 }
        fn main(n:i64)->i64 {
            let mut sum=0;
            for i in 0..n {
                if i==1 {continue;}
                for j in 0..n {
                    let xs=Vec<Pair>().push(Pair{a:2,b:3}).push(Pair{a:i,b:j});
                    sum=sum+xs.get(0).a+xs.get(1).a+xs.get(1).b;
                }
            }
            for i in 0..n {
                let ys=Vec<Pair>().push(Pair{a:4,b:5});
                sum=sum+ys.get(0).b;
            }
            sum
        }
    "#,
    )
    .unwrap();
    for n in 0..6 {
        let mut expected = 5 * n;
        for i in (0..n).filter(|&i| i != 1) {
            for j in 0..n {
                expected += 2 + i + j;
            }
        }
        assert_eq!(run(&m, n), Ok(Value::I64(expected)));
    }
}

#[test]
fn update_evaluates_in_source_order_and_preserves_the_original() {
    let m = compile(
        br#"
        struct Point { x:i64, y:i64, z:i64 }
        fn tick(c:Cell<i64>)->i64 { c.set(c.get()+1); c.get() }
        fn base(c:Cell<i64>,p:Point)->Point { Point { z:tick(c), ..p } }
        fn main(n:i64)->i64 {
            let x=n;
            let p=Point { x, y:0, z:0 };
            let c=Cell<i64>(0);
            let q=Point { y:tick(c), x:tick(c), ..base(c,p), };
            let _=Point {x,y:0,z:0,..base(c,p)};
            c.get()*10000+p.x*1000+q.x*100+q.y*10+q.z
        }"#,
    )
    .unwrap();
    assert_eq!(run(&m, 5), Ok(Value::I64(45213)));
}

#[test]
fn named_variant_shorthand_and_struct_update_are_checked() {
    let m = compile(
        br#"
        enum Event { Move { x:i64, y:i64 } }
        fn main(n:i64)->i64 {
            let x=n;
            let e:Event=.Move{x,y:2};
            match e { .Move{x,y}=>x+y }
        }"#,
    )
    .unwrap();
    assert_eq!(run(&m, 40), Ok(Value::I64(42)));
    for expr in [
        "P{x, ..other}",
        "P{x, x, ..p}",
        "P{a:x,..p}",
        "P{..p,x}",
        "P{..}",
        "P{x:true,..p}",
        "P{x}",
        "E::V{x,..p}",
    ] {
        let src = format!(
            "struct P{{x:i64,y:i64}} struct Q{{x:i64,y:i64}} enum E{{V{{x:i64,y:i64}}}} fn f(x:i64,p:P,other:Q){{let _={expr};}}"
        );
        assert!(compile(src.as_bytes()).is_err(), "{expr}");
    }
}
