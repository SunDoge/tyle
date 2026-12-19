use tyle_compiler::compile;
use tyle_vm::*;
const BUILD: &str = include_str!("../../../examples/build.tyl");
fn run(s: &str) -> Result<Value, Trap> {
    let m = compile(s.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(10).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 10])
        .call("main", &[], 500)
        .map_err(|e| e.trap)
}
#[test]
fn variants() {
    for (expr, n) in [
        ("Build::Done { rebuilt:false, code:7 }", 7),
        ("Build::Cached(-1)", -1),
        ("Build::Cached(4)", 0),
        ("Build::Skipped", 0),
    ] {
        assert_eq!(
            run(&BUILD.replace("Build::Done { code: 7, rebuilt: true }", expr)),
            Ok(Value::I64(n))
        );
    }
    assert_eq!(
        run(
            "enum A{X,Y(bool)} enum B{Z(A)} fn main()->bool{return match B::Z(A::Y(false)){ B::Z(A::Y(true))=>1/0==0,B::Z(A::Y(false))=>type_of(A::X)==A,B::Z(A::X)=>false,};}"
        ),
        Ok(Value::Bool(true))
    );
}
#[test]
fn reject() {
    let error = compile(BUILD.replace(".Cached(_) => 0,", "").as_bytes()).unwrap_err();
    assert!(error.message.contains("Cached"), "{error:?}");
    for src in [
        "enum A{X(A)}",
        "enum A{X(B)}enum B{Y(A)}",
        "fn f(x:i64)->i64{return match x{_=>0,1=>1};}",
        "fn f(x:bool)->bool{return match x{true=>true,false=>1};}",
        "enum A{X(i64,i64)}fn f(x:A)->i64{return match x{A::X(y,y)=>y};}",
        "enum A{X}enum B{X}fn f()->A{return B::X;}",
        "enum A{X}fn f()->bool{return A::X==A::X;}",
        "enum A{X{a:i64}}fn f()->A{return A::X{b:0};}",
        "enum A{X}fn f(x:A)->i64{return match x{A::X if true=>0};}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}")
    }
}
#[test]
fn guard_order_and_named_fields() {
    assert_eq!(
        run("fn main()->i64{return match 5{ x if x<0=>0,x if 1/0==x=>x,_=>2};}"),
        Err(Trap::DivisionByZero)
    );
    assert_eq!(
        run(
            "enum T{X{a:i64,b:i64}}fn main()->i64{let v=T::X{b:1/0,a:--9223372036854775808};return 0;}"
        ),
        Err(Trap::DivisionByZero)
    );
    assert_eq!(
        run("fn main()->i64{return match -2{-2=>9,_=>1/0};}"),
        Ok(Value::I64(9))
    );
}

#[test]
fn matrix_budget_and_layout_width() {
    // Each individual function fits its register budget. The module-wide
    // matrix budget is exhausted while specializing wide rows.
    let payload = vec!["bool"; 80].join(",");
    let wild = vec!["_"; 80].join(",");
    let mut src = format!("enum Wide{{V({payload})}}");
    for n in 0..100 {
        src.push_str(&format!(
            "fn case{n}(x:Wide)->i64{{return match x{{Wide::V({wild}) if false=>0,_=>1}};}}"
        ));
    }
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E214");
    let src = format!("enum Wide{{V({})}}", vec!["i64"; 256].join(","));
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E210");
}

#[test]
fn inferred_variants_and_partial_fields() {
    assert_eq!(
        run("enum A{X{first:bool,last:i64}}enum B{X(A)}
        fn f(v:B)->i64{return match v{
            .X(.X{last,..}) if last<0=>0,
            .X(.X{first:true,..})=>1,
            B::X(A::X{first:false,last})=>last,
        };}
        fn main()->i64{return f(B::X(A::X{first:false,last:42}));}"),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run("struct S{x:i64,y:bool}fn main()->i64{
        let s=S{x:8,y:false};return match s{S{x,..,}=>x};}"),
        Ok(Value::I64(8))
    );
}

#[test]
fn shorthand_checks() {
    let check = |arms: &str| {
        compile(
            format!("enum E{{V{{a:i64,b:bool}}}}fn f(x:E)->i64{{return match x{{{arms}}};}}")
                .as_bytes(),
        )
        .unwrap_err()
        .code
    };
    assert_eq!(check(".V{..}=>0,.V{a,..}=>a"), "E212");
    assert_eq!(check(".V{b:true,..}=>0"), "E213");
    assert_eq!(check(".V{a,..} if a<0=>0"), "E213");
    for arms in [
        ".V{a}=>a",
        ".V{a,a,..}=>a",
        ".V{c,..}=>c",
        ".Missing{..}=>0",
    ] {
        assert_eq!(check(arms), "E211");
    }
    assert!(compile(b"enum E{X}fn f()->E{return .X;}").is_ok());
    for src in [
        "enum E{X}fn f(){let x=.X;}",
        "enum E{X{a:i64}}fn f(a:bool)->E{return E::X{a};}",
        "enum E{X{a:i64}}fn f()->E{return E::X{..};}",
        "enum E{X{a:i64}}fn f(x:E)->i64{return match x{.X{..,a}=>a};}",
        "enum E{X(i64)}fn f(x:E)->i64{return match x{.X(..)=>0};}",
        "struct S{x:i64}fn f(s:S)->i64{return match s{.S{..}=>0};}",
        "fn f(x:i64)->i64{return match x{.X=>0};}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
