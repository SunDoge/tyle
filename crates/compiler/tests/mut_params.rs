mod support;
use tyle_compiler::compile;
use tyle_vm::{Frame, Slot, Value, Vm};

fn check(src: &str) {
    assert_eq!(support::run_main::<48>(src, 20000), Ok(Value::I64(42)));
}

#[test]
fn parameters_are_values_even_when_mutable() {
    check(include_str!("../../../examples/mut_params.tyl"));
    check("fn advance<T>(mut x:T,y:T)->T{x=y;x}fn main()->i64{let x=20;advance(y:22,x:x)+x}");
    check("fn f(mut n:i64=41)->i64{n+=1;n}fn main()->i64{let g:fn(i64)->i64=f;g(20)+f(20)}");
    let m = compile(b"pub fn f(mut x:i64)->i64{x+=1;x}").unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut frames).call("f", &[Value::I64(41)], 500),
        Ok(Value::I64(42))
    );
}
#[test]
fn escaped_references_share_storage_in_both_directions() {
    check(
        "fn make(mut n:i64)->&mut i64{let a=&mut n;n+=1;a}fn main()->i64{let n=20;let a=make(n);a.set(a.get()+1);a.get()+n}",
    );
    check(
        "fn make()->&mut i64{let mut n=0;let a=&mut n;let b=&mut n;b.set(41);n+=1;a}fn main()->i64{make().get()}",
    );
    check("fn main()->i64{let mut n=0;let f=[p=&mut n] || {p.set(40);};f();n+=2;(&mut n).get()}");
    check(
        "fn main()->i64{let mut n=1;let a=&mut n;{let mut n=0;let b=&mut n;b.set(10);}a.set(42);n}",
    );
}
#[test]
fn config_and_reference_observe_the_same_struct() {
    check(
        r#"
    struct Cfg { port:i64, debug:bool }
    impl Cfg { fn bump(&mut self){self.port+=1;} }
    fn load(out:&mut Cfg){out.port=39;}
    fn main()->i64{
        let mut config=Cfg{port:8080,debug:false};
        load(&mut config);
        let alias=&mut config;
        config.port+=1;
        alias.bump();
        config.bump();
        alias.port
    }"#,
    );
    check("struct P{x:i64}fn main()->i64{let mut p=P{x:1};let q=p;p.x=41;p.x+q.x}");
}
#[test]
fn reject_implicit_writeback_and_invalid_addresses() {
    for stmt in [
        "f(mut n);",
        "let _=&x; (&x).* = 1;",
        "let _=&1;",
        "let _=&missing;",
        "let _=&mut n.x;",
        "let _=&f(n);",
    ] {
        let src = format!("fn f(mut x:i64){{x+=1;}}fn main(){{let x=0;let mut n=1;{stmt}}}");
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
    assert!(compile(b"fn f(n:i64)->&mut i64{&mut n}").is_err());
    assert!(compile(b"#[pure] fn f(mut n:i64)->&mut i64{&mut n}").is_err());
}

#[test]
fn dereference_and_compound_assignment_evaluate_once() {
    check(
        r#"
        fn target(n:&mut i64,hits:&mut i64)->&mut i64{hits.*+=1;n}
        fn main()->i64{
            let mut n=0;
            let mut hits=0;
            let p=&mut n;
            p.*=40;
            target(p,&mut hits).*+=1;
            p.* += 1;
            if hits==1 && p.*==n {p.*} else {0}
        }
    "#,
    );
    check("fn main()->i64{let mut n=1;let mut p=&mut n;let q=&mut p;q.*.*=42;n}");
    check("fn main()->i64{let mut x=21;let p=&x;2 * p.*}");
    for src in [
        "fn f()->i64{*1}",
        "fn f(){let n=0;*n=1;}",
        "fn f(p:&mut i64){*p=false;}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn reference_receiver_observes_argument_effects_and_can_escape() {
    let prefix = r#"
        struct Counter { n:i64 }
        impl Counter {
            fn add(&mut self, k:i64) { self.n+=k; }
            fn plus(self, k:i64)->i64 { self.n+k }
            fn borrow(&mut self)->&mut Counter{self}
        }
        fn bump(c:&mut Counter)->i64{c.n+=10;1}
    "#;
    check(&format!(
        "{prefix} fn main()->i64{{let mut c=Counter{{n:1}};c.add(bump(&mut c));let a=c.plus(bump(&mut c));a+c.n+7}}"
    ));
    check(&format!(
        "{prefix} fn make()->&mut Counter{{let mut c=Counter{{n:1}};let p=c.borrow();c.add(40);p}}fn main()->i64{{let p=make();p.add(1);p.n}}"
    ));
    assert!(compile(format!("{prefix} fn f(c:Counter){{c.add(1);}}").as_bytes()).is_err());
    assert!(compile(b"struct P{x:i64}impl P{fn bad(self:&mut i64){}}").is_err());
}

#[test]
fn config_reference_survives_return() {
    check(include_str!("../../../examples/references.tyl"));
}

#[test]
fn each_loop_binding_has_distinct_storage() {
    check(
        "fn main()->i64{let mut xs=Vec::<&mut i64>();for i in 0..3 {let mut n=i;xs=xs.push(&mut n);}xs[0].*=40;xs[0].*+xs[2].*}",
    );
    check(
        "struct C{n:i64} impl C{fn next(&mut self)->Option<i64>{if self.n<2{self.n+=1;return .Some(21);}.None}} fn main()->i64{let c=C{n:0};let mut total=0;for n in c {total+=n;}total+c.n}",
    );
}

#[test]
fn lisette_access_modes() {
    check(
        "fn read(x:&i64)->i64{x.*} fn main()->i64{let a=20;let mut b=21;let p:&i64=&b;b+=1;read(&a)+p.*}",
    );
    check(
        "struct S{x:i64} impl S{fn getx(&self)->i64{self.x}} fn main()->i64{let s=S{x:21};let mut t=s;s.getx()+t.getx()}",
    );
    for s in [
        "fn f(x:&i64){x.*=1;}",
        "fn f(mut x:&i64){x.set(1);}",
        "fn f(x:&Vec<i64>){x.push(1);}",
        "fn f(x:&i64)->&mut i64{x}",
        "fn f(x:&mut i64){} fn g(){let x=1;f(&x);}",
        "struct S{x:i64} fn f(p:&S){p.x=1;}",
        "struct S{x:i64} fn f(p:&S){let q=&p.x;q.*=1;}",
        "fn f(){const C=1;let _=&C;}",
        "fn f(m:Map<i64,i64>){let _=&m[0];}",
        "fn f(x:&mut i64)->i64{*x}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
}

#[test]
fn references_to_fields_and_elements() {
    check(
        "struct S{x:i64} fn make()->&mut i64{let mut s=S{x:0};let p=&mut s.x;s=S{x:41};p} fn main()->i64{let p=make();p.*+=1;p.*}",
    );
    check(
        "struct S{x:i64} struct B{s:S} fn main()->i64{let mut b=B{s:S{x:21}};let r=&mut b.s;let x=&mut r.x;x.*+=21;b.s.x}",
    );
    check(
        "struct S{xs:Vec<i64>} fn main()->i64{let mut s=S{xs:[21,1]};let p=&mut s.xs[0];let a=s;p.*+=1;s.xs[0]+a.xs[0]-1}",
    );
    check("fn main()->i64{let mut xs:Array<i64,2>=[1,2];let p=&mut xs[1];p.*+=40;xs[1]}");
    check("struct S{x:i64} fn main()->i64{let mut xs=[S{x:0}];let p=&mut xs[0];p.x=42;xs[0].x}");
    check("struct S{xs:Vec<i64>} fn main()->i64{let s=S{xs:[42]};let p=&s.xs[0];p.*}");
    assert_eq!(
        support::run_main::<8>("fn main(){let a=[1];let p=&a[1];}", 5000),
        Err(tyle_vm::Trap::Bounds)
    );
}

#[test]
fn infer_reference_arguments() {
    check(
        "fn inc<T>(x:&mut T,n:T){x.*=n;} fn read<T>(x:&T)->T{x.*} fn main()->i64{let mut x=0;inc(&mut x,42);read(&x)}",
    );
    check(
        "struct S{x:i64} interface Get{fn getx()->i64;} impl S{fn getx(&self)->i64{self.x}} fn read(g:Get)->i64{g.getx()} fn main()->i64{let x=S{x:21};let mut y=x;read(&x)+read(&y)}",
    );
}

#[test]
fn implicit_address_of_nested_receivers_evaluates_index_once() {
    check(
        "struct S{x:i64} impl S{fn bump(&mut self){self.x+=1;}} struct B{xs:Vec<S>} fn idx(n:&mut i64)->i64{n.*+=1;0} fn main()->i64{let mut b=B{xs:[S{x:40}]};let mut hits=0;b.xs[idx(&mut hits)].bump();b.xs[0].x+hits}",
    );
    assert!(compile(b"struct S{x:i64} impl S{fn bump(&mut self){self.x+=1;}} fn f(xs:Vec<S>){xs[0].bump();}").is_err());
}

#[test]
fn host_access_checks_permissions_and_preserves_projection_roots() {
    use tyle_vm::Trap;
    let m=compile(b"struct S{x:i64} fn make()->&mut i64{let mut s=S{x:41}; &mut s.x} fn view(p:&mut i64)->&i64{p} fn get(p:&mut i64)->i64{p.*}").unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(4).unwrap()];
    let mut frames = [Frame::default(); 4];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let p = vm.call("make", &[], 500).unwrap();
    let _pin = vm.persist(p).unwrap();
    let view = vm.call("view", &[p], 500).unwrap();
    vm.runtime.collect(&[view]);
    let heap = &mut vm.runtime.heap;
    assert_eq!(
        heap.write_ref(m.registry(), view, Value::I64(9), &mut 100),
        Err(Trap::SignatureMismatch)
    );
    assert_eq!(
        heap.write_ref(m.registry(), p, Value::I64(99), &mut 0),
        Err(Trap::OutOfFuel)
    );
    assert_eq!(
        heap.read_ref(m.registry(), view, &mut 100),
        Ok(Value::I64(41))
    );
    heap.write_ref(m.registry(), p, Value::I64(42), &mut 100)
        .unwrap();
    assert_eq!(
        heap.read_ref(m.registry(), view, &mut 100),
        Ok(Value::I64(42))
    );
    assert_eq!(vm.call("get", &[p], 500), Ok(Value::I64(42)));
}

#[test]
fn vector_edits_and_replacement_recheck_the_original_index() {
    check(
        "struct S{xs:Vec<i64>} fn main()->i64{let mut s=S{xs:[20]};let xs=&mut s.xs;let p=&mut s.xs[0];let _=xs.push(21);p.*+=1;s.xs[0]+s.xs[1]}",
    );
    assert_eq!(
        support::run_main::<8>(
            "fn main()->i64{let mut xs:Vec<i64>=[1,2];let p=&mut xs[1];xs=[1];p.*}",
            5000
        ),
        Err(tyle_vm::Trap::Bounds)
    );
}

#[test]
fn explicit_permissions_survive_aliases_and_type_values() {
    check(
        r#"
        fn read(p: &i64) -> i64 { p.* }
        fn main() -> i64 {
            let mut x = 40;
            let view = &x;
            let a = &mut x;
            let b = &mut x;
            a.* += 1;
            b.* += 1;
            if type_of(view) == &i64 && type_of(a) == &mut i64 && read(a) == 42 {
                view.*
            } else { 0 }
        }
    "#,
    );
    check(
        r#"
        struct Pair { left: &mut i64, right: &i64 }
        fn main() -> i64 {
            let mut x = 20;
            let pair = Pair { left: &mut x, right: &x };
            pair.left.* += 1;
            pair.right.* + x
        }
    "#,
    );
    check("fn keep<T>(p:&mut T)->&mut T{p} fn main()->i64{let mut x=41;keep(&mut x).*+=1;x}");
    for src in [
        "fn f(){let mut x=1;let r=&x;r.*=2;}",
        "fn f(){let x=1;let r=&mut x;}",
        "fn bump(x:&mut i64){x.*+=1;}fn f(){let mut x=1;bump(&x);}",
        "fn f(){let mut xs=[1];let r=&xs;r[0]=2;}",
        "struct S{x:i64} impl S{fn bad(&self){self.x=1;}}",
        "fn f(x:Ref<i64>){}",
        "fn f(x:mut Ref<i64>){}",
        "struct S{x:i64} impl S{fn old(self:&mut S){}}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn reference_type_aliases_and_function_values() {
    check(
        r#"
        type Output = &mut i64;
        fn write(out: Output) { out.* = 42; }
        fn main() -> i64 {
            let mut x = 1;
            let f: fn(&mut i64) -> void = write;
            f(&mut x);
            if type_of(&mut x) == Output { x } else { 0 }
        }
    "#,
    );
}
