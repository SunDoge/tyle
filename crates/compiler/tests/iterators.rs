use tyle_compiler::compile;
use tyle_vm::*;

fn run(body: &str) -> i64 {
    let src = format!("fn main()->i64{{{body}}}");
    run_module(&src)
}
fn run_module(src: &str) -> i64 {
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let Value::I64(v) = vm.call("main", &[], 10000).unwrap() else {
        panic!()
    };
    v
}

#[test]
fn ranges() {
    assert_eq!(run("let mut s=0;for i in -3..3{s=s+i;}return s;"), -3);
    assert_eq!(run("return (1..=10).sum();"), 55);
    assert_eq!(run("return (9..=1).sum();"), 0);
    assert_eq!(
        run("let mut s=0;for i in (1..4).rev(){s=s*10+i;}return s;"),
        321
    );
    assert_eq!(
        run("return (9223372036854775807..=9223372036854775807).sum();"),
        i64::MAX
    );
    assert_eq!(
        run("return (-9223372036854775808..=-9223372036854775808).rev().sum();"),
        i64::MIN
    );
    assert_eq!(
        run("let mut n=4;let mut s=0;for i in 0..n{n=0;s=s+i;}return s;"),
        6
    );
}
#[test]
fn containers_and_chains() {
    let src = include_str!("../../../examples/iterators.tyl");
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 128];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("main", &[], 10000), Ok(Value::I64(18)));
    assert_eq!(
        run("let mut xs=Vec::<i64>(1,2,3);let mut s=0;for x in xs{xs=xs.push(4);s=s+x;}return s;"),
        6
    );
    assert_eq!(
        run("let mut s=0;for x in b\"abc\"{s=s+i64(x);}return s;"),
        294
    );
    assert_eq!(
        run(
            "let m=Map::<i64,i64>().put(3,4).put(1,2);let mut s=0;for (k,v) in m.iter(){s=s*100+k*10+v;}return s;"
        ),
        3412
    );
    assert_eq!(
        run("let mut s=0;for i in 0..3{for j in 0..i{s=s+1;}}return s;"),
        3
    );
    assert_eq!(run("return i64(Vec::<f64>(1.5,2.5).iter().sum());"), 4);
}
#[test]
fn reject_bad_iterators() {
    for body in [
        "for i in 0..1{i=2;}",
        "for i in 0..true{}",
        "for x in 123{}",
        "for x in 0..1{}return x;",
        "for (i,x) in 0..1{}",
        "for (let mut i=0;i<4;i=i+1){}",
        "for x in 1.0..2.0{}",
        "for x in (0..3).filter(f){}",
    ] {
        let src = format!("fn f(i:i64)->i64{{return i;}}fn main()->i64{{{body}return 0;}}");
        assert!(compile(src.as_bytes()).is_err(), "{body}");
    }
}
#[test]
fn loop_edges() {
    assert_eq!(
        run("let mut s=0;for i in 1..=8{if i==2{continue;}if i==5{break;}s=s+i;}return s;"),
        8
    );
    assert_eq!(
        run("let mut s=0;for i in 0..3{for j in 0..4{if j==2{break;}s=s+1;}}return s;"),
        6
    );
    assert_eq!(
        run("let mut n=0;while true{n=n+1;if n<4{continue;}break;continue;}return n;"),
        4
    );
    assert_eq!(
        run(
            "let mut s=0;for (i,v) in (0..=3).rev().enumerate(){if v==2{continue;}s=s+i;}return s;"
        ),
        5
    );
    for kw in ["break", "continue"] {
        assert_eq!(
            compile(format!("fn f()->i64{{{kw};return 0;}}").as_bytes())
                .unwrap_err()
                .code,
            "E227"
        );
    }
}
#[test]
fn evaluate_bounds_once_in_order() {
    let m=compile(b"import fn bound(x:i64)->i64;fn main()->i64{let mut s=0;for i in bound(1)..bound(5){s=s+i;}return s;}").unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let mut expected = [1, 5].into_iter();
    vm.runtime
        .grant("bound", &[Type::I64], Type::I64, 1, move |_, a| {
            assert_eq!(a[0], Value::I64(expected.next().unwrap()));
            Ok(a[0])
        });
    assert_eq!(vm.call("main", &[], 1000), Ok(Value::I64(10)));
}

#[test]
fn closures_capture_and_fuse() {
    assert_eq!(
        run("let n=3;return (0..6).filter(|x| x<n).map(|x|x*x).sum();"),
        5
    );
    assert_eq!(run("return (1..4).fold(0,|acc,x|acc*10+x);"), 123);
    assert_eq!(run("return (4..4).fold(42,|acc,x|acc/x);"), 42);
    assert_eq!(run("return i64((1..5).map(|i|f64(i)*0.5).sum());"), 5);
    assert_eq!(run("return (0..3).filter(|x|x!=0).map(|x|6/x).sum();"), 9);
}

#[test]
fn labels_select_outer_exit_or_iteration_step() {
    assert_eq!(run_module(include_str!("../../../examples/loops.tyl")), 42);
    assert_eq!(
        run("
        let mut n=0;
        'again: while n<10 {
            n=n+1;
            loop { if n<4 { continue 'again; } break 'again; }
        }
        n
    "),
        4
    );
    assert_eq!(
        run("
        let mut n=0;
        'outer: for (index, value) in (1..=4).rev().enumerate() {
            for j in 0..3 {
                if value==3 { continue 'outer; }
                if j==1 { break; }
                n=n+index*10+value;
            }
        }
        n
    "),
        57
    );
    assert_eq!(run("'a: loop { break 'a; } 'a: loop {break;} 9"), 9);
}

#[test]
fn diverging_loop_counts_as_no_fallthrough_and_consumes_fuel() {
    let m = compile(b"fn spin()->i64{'top: loop {loop {continue 'top; break 'top;}}} fn done()->i64{loop{return 42;}}").unwrap();
    let mut slots = [Slot::default(); 16];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    assert_eq!(vm.call("spin", &[], 40).unwrap_err().trap, Trap::OutOfFuel);
    assert_eq!(vm.call("done", &[], 40), Ok(Value::I64(42)));
}

#[test]
fn labels_are_lexical_and_never_cross_callback_boundaries() {
    for src in [
        "fn f(){loop {break 'missing;}}",
        "fn f(){'a: loop {break;} continue 'a;}",
        "fn f(){'a: loop {'a: while true {break;}}}",
        "fn f(){'a: if true {return;}}",
        "fn f(){'a: loop {let _=[] || {break 'a;};}}",
        "#[trailing] fn visit(#[noescape] b:fn()){b();} fn f(){'a: loop {visit(){continue 'a;};}}",
    ] {
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E227", "{src}");
    }
    for src in [
        "fn f()->i64{loop{break;}}",
        "fn f(){loop{break 1;}}",
        "fn f(){'1:loop{}}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn loop_values_flow_through_bindings_calls_and_tail_expressions() {
    assert_eq!(run_module(include_str!("../../../examples/search.tyl")), 67);
    assert_eq!(
        run_module(
            "
        fn plus(x:i64) -> i64 { x+1 }
        fn result(b:bool)->u8 { loop {if b {break 41;} break 0;} }
        fn main()->i64{
            let x = loop {break i64(result(true));};
            plus(loop { break x; })
        }
    "
        ),
        42
    );
    assert_eq!(run("loop {break 21;} * 2"), 42);
    assert_eq!(run("let n = 'a: loop {loop {break 'a 40;}}; n+2"), 42);
    assert_eq!(
        run("let mut n=0; let v=loop{n=n+1;if n<3{continue;}break n;};v"),
        3
    );
    assert_eq!(run("let f=[] || {loop {break 42;}}; f()"), 42);
    assert_eq!(run("let _=loop{break;}; let _=loop{break 1;}; 42"), 42);
}

#[test]
fn loop_break_values_are_lazy_and_evaluated_once() {
    assert_eq!(
        run_module(
            "
        #[trailing] fn eval(#[noescape] f:fn()->i64)->i64 { f() }
        fn main()->i64 {
            let mut n=0;
            let x=loop {
                if false {break 1/0;}
                break eval(){n=n+1;n};
            };
            x*10+n
        }"
        ),
        11
    );
    assert_eq!(run("let mut n=1; let r=n + loop { n=41;break n; };r"), 42);
}

#[test]
fn invalid_loop_results_are_rejected() {
    for src in [
        "fn f()->i64{while true{break 42;} 0}",
        "fn f()->i64{'a:for x in 0..1{loop{break 'a x;}}0}",
        "fn f()->i64{loop {if true{break 1;} break;}}",
        "fn f(){let x=loop {if true{break true;} break 1;};}",
        "fn f()->u8{loop{break 256;}}",
        "fn f()->bool{loop{break 1;}}",
        "fn f(){loop{break 42;} return;}",
        "fn f()->i64{loop{continue 42;}}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn returns_inside_a_loop_constrain_the_enclosing_closure() {
    assert_eq!(run("let f=[] || {loop{return 42;}}; f()"), 42);
    let bad = b"fn main()->i64{let f=[] || {loop{if true{return true;} break 12;}}; f()}";
    assert_eq!(compile(bad).unwrap_err().code, "E202");
}

#[test]
fn collect_propagates_element_type_to_last_map_only() {
    assert_eq!(
        run_module(
            r#"
        struct Row { name:str, n:u8 }
        fn main()->i64{
            let rows:Vec<Row> = ["","ok"].map(|x|x.trim())
                .filter(|x|x!="").map(|x|.{name:x,n:42}).filter(|r|r.n>0).collect();
            i64(rows[0].n)
        }"#
        ),
        42
    );
    assert!(compile(b"fn f(){let xs:Vec<u8>=(0..0).map(|x|256).collect();}").is_err());
}
