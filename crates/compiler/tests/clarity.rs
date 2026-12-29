use tyle_compiler::compile;
use tyle_vm::*;

fn run(s: &str) -> Value {
    let m = compile(s.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 16])
        .call("main", &[], 5000)
        .unwrap()
}
fn reject(src: &str, code: &str) {
    let err = compile(src.as_bytes()).expect_err(src);
    assert_eq!(err.code, code, "{src} {err:?}");
}

#[test]
fn comparisons_and_generic_calls() {
    let src = "fn main()->bool{let x=1;return x<2;}";
    assert_eq!(run(src), Value::Bool(true));
    reject(&format!("fn x<T>(arg:T)->T{{return arg;}}{src}"), "E231");
    assert_eq!(
        run("fn id<T>(x:T)->T{return x;}fn main()->bool{return id::<i64>(1)<2;}"),
        Value::Bool(true)
    );
    assert!(compile(b"fn id<T>(x:T)->T{return x;}fn f()->i64{return id<i64>(1);}").is_err());
}
#[test]
fn paths_fields_and_reflection() {
    let src = r#"
 module lib {enum E { name, fields, variants }}
 struct S {name:i64}
 fn main()->bool{
 let s=S{name:2};
 let x=match lib::E::name {lib::E::name=>s.name,lib::E::fields=>3,lib::E::variants=>4};
 if x==2{return type_info(lib::E).name=="lib::E";}
 return false;
 }"#;
    assert_eq!(run(src), Value::Bool(true));
    for s in [
        "enum E{name}fn f()->str{return E.name;}",
        "enum E{A}fn f()->E{return E.A;}",
        "module a{struct X{x:i64}}fn f()->type{return a.X;}",
    ] {
        assert!(compile(s.as_bytes()).is_err(), "{s}");
    }
}
#[test]
fn binding_cannot_hide_declaration() {
    for src in [
        "struct User{age:i64}fn f()->type{let User=42;return type_of(User);}",
        "struct User{age:i64}fn f(User:i64)->type{return type_of(User);}",
        "fn a()->bool{return true;}fn b()->bool{let a=false;return a;}",
        "module m{fn a()->bool{return true;}}fn b()->bool{let m=false;return m;}",
        "type n=i64;fn f()->i64{let n=42;return n;}",
    ] {
        reject(src, "E231");
    }
}
#[test]
fn inference_is_symmetric_and_evaluation_remains_ordered() {
    for pair in ["1,2.0", "2.0,1"] {
        assert_eq!(
            run(&format!(
                "fn same<T>(a:T,b:T)->type{{return T;}}fn main()->type{{return same({pair});}}"
            )),
            Value::Type(Type::F64)
        );
    }
    for pair in ["x,2.0", "2.0,x"] {
        reject(
            &format!(
                "fn same<T>(a:T,b:T)->type{{return T;}}fn main()->type{{let x=1;return same({pair});}}"
            ),
            "E202",
        );
    }
    assert_eq!(
        run(
            "#[trailing] fn step(#[noescape] body:fn()->i64)->i64{return body();}fn pair<T>(a:T,b:T)->T{return a*10+b;}fn main()->i64{let mut i=0;return pair(step(){i=i+1;i},step(){i=i+1;i});}"
        ),
        Value::I64(12)
    );
}
#[test]
fn explicit_blocks_and_discards() {
    let panel = "#[trailing] fn panel(#[noescape] b:fn()->bool)->bool{return b();}";
    assert_eq!(
        run(&format!(
            "{panel}fn main()->bool{{let _=panel(){{false}};if (panel(){{return true;}}){{return true;}}return false;}}"
        )),
        Value::Bool(true)
    );
    for expr in [
        "return panel {true};",
        "panel(){true};return true;",
        "if panel(){true}{return true;}return false;",
    ] {
        assert!(
            compile(format!("{panel}fn main()->bool{{{expr}}}").as_bytes()).is_err(),
            "{expr}"
        );
    }
    assert!(compile(b"struct S{x:i64}fn f(y:i64)->S{return S{x};}").is_err());
    assert!(compile(b"fn f()->i64{let _=0;return _;}").is_err());
}

#[test]
fn declarations_and_labels_have_different_namespaces() {
    for src in [
        "module empty{}fn f(empty:i64)->i64{return empty;}",
        "module m{fn item()->i64{return 2;}fn f()->i64{let item=1;return item;}}",
        "module m{struct S{n:i64}fn f(S:i64)->i64{return S;}}",
        "fn f<T>(T:T)->T{return T;}fn main()->i64{return f(1);}",
        "fn f()->i64{return 1;}#[trailing] fn item(#[noescape] f:fn()->i64)->i64{return f();}",
    ] {
        reject(src, "E231");
    }
    for src in [
        "module a{}fn a()->i64{return 0;}",
        "fn a()->i64{return 0;}module a{}",
    ] {
        reject(src, "E200");
    }
    assert_eq!(
        run(
            "type value=i64;enum E{value}struct S<T>{T:T,value:value}fn main()->i64{let s=S::<i64>{T:40,value:2};return match E::value{E::value=>s.T+s.value};}"
        ),
        Value::I64(42)
    );
    assert_eq!(
        run("module math{fn id<T>(x:T)->T{return x;}}fn main()->i64{return math::id::<i64>(42);}"),
        Value::I64(42)
    );
}
#[test]
fn numeric_constraints_are_exact_in_both_directions() {
    let head = "fn same<T>(a:T,b:T)->T{return a+b;}";
    for pair in ["-2,0.5", "0.5,-2"] {
        assert_eq!(
            run(&format!(
                "{head}fn main()->bool{{let y=same({pair});return y == -1.5;}}"
            )),
            Value::Bool(true)
        );
    }
    for pair in ["9007199254740993,0.5", "0.5,9007199254740993"] {
        reject(
            &format!("{head}fn main()->type{{return type_of(same({pair}));}}"),
            "E229",
        );
    }
    for pair in ["Vec::<f64>(0.25),1", "1,Vec::<f64>(0.25)"] {
        let params = if pair.starts_with("1,") {
            "x:T,xs:Vec<T>"
        } else {
            "xs:Vec<T>,x:T"
        };
        assert_eq!(
            run(&format!(
                "fn add<T>({params})->T{{return x+xs[0];}}fn main()->bool{{let n=add({pair});return n==1.25;}}"
            )),
            Value::Bool(true)
        );
    }
}
#[test]
fn control_headers_and_block_returns() {
    assert_eq!(
        run(
            "#[trailing] fn row(#[noescape] b:fn()->i64)->i64{return b();}fn main()->i64{let n=row(){return 4;};return n+1;}"
        ),
        Value::I64(5)
    );
    assert_eq!(
        run("fn ready()->bool{return true;}fn main()->i64{if ready(){return 42;}return 1;}"),
        Value::I64(42)
    );
    reject(
        "fn f()->i64{return 42;}fn main()->i64{f();return 0;}",
        "E232",
    );
    reject(
        "fn f()->i64{return 42;}fn main()->i64{return f(){0};}",
        "E228",
    );
    assert_eq!(
        run("enum E{A{x:i64}}fn main()->i64{return match (E::A{x:42}){E::A{x:n}=>n};}"),
        Value::I64(42)
    );
}

#[test]
fn language_guide_example() {
    assert_eq!(
        run(include_str!("../../../examples/clarity.tyl")),
        Value::I64(42)
    );
}

#[test]
fn propagation_statements_must_yield_void() {
    let src = r#"
        fn done() {}
        fn step(ok: bool) -> Result<void, i64> {
            if ok { return Result::<void, i64>::Ok(done()); }
            Result::<void, i64>::Err(19)
        }
        fn compute(ok: bool) -> Result<i64, i64> {
            step(ok)?;
            Result::<i64, i64>::Ok(23)
        }
        fn number(ok: bool) -> i64 {
            match compute(ok) { .Ok(v) => v, .Err(code) => code }
        }
        fn main() -> i64 { number(true) + number(false) }
    "#;
    assert_eq!(run(src), Value::I64(42));
    reject(
        "fn bad()->Result<i64,i64>{Result::<i64,i64>::Ok(1)?; Result::<i64,i64>::Ok(2)}",
        "E232",
    );
}

#[test]
fn explicit_generic_types_follow_expression_context() {
    assert_eq!(
        run(r#"
        struct Pair<T>{left:T,right:T}
        enum Item<T>{Value(T),Empty}
        fn wrap<T>(x:T)->Vec<T>{Vec::<T>(x)}
        fn main()->bool{
            let v:Vec<Vec<i64>>=Vec::<Vec<i64>>(wrap::<i64>(21));
            let p=Pair::<i64>{left:v[0][0],right:21};
            let m=Map::<str,Item<i64>>{"x":Item::<i64>::Value(p.left+p.right)};
            let ok=match m["x"] {Item::<i64>::Value(n)=>n==42,Item::<i64>::Empty=>false};
            ok && type_of(v)==Vec::<Vec<i64>>
        }"#),
        Value::Bool(true)
    );
    for source in [
        "fn f()->Vec<i64>{Vec<i64>()}",
        "fn f()->Map<str,i64>{Map<str,i64>{}}",
        "fn f()->Option<i64>{Option<i64>::None}",
        "fn f()->type{Vec<i64>}",
        "fn f(x:Vec::<i64>)->i64{0}",
        "fn f()->Vec::<i64>{[]}",
        "fn f()->Vec<Vec::<i64>>{[]}",
        "type V=Vec::<i64>;",
        "fn unused<T>(x:Vec::<T>)->T{x[0]}",
        "fn unused<T>(x:T)->Option::<T>{.Some(x)}",
        "fn f()->Vec<Vec<i64>>{Vec::<Vec::<i64>>()}",
        "fn f(x:Option<i64>)->i64{match x {Option<i64>::Some(n)=>n,_=>0}}",
    ] {
        reject(source, "E272");
    }
}

#[test]
fn generic_aliases_and_type_values() {
    assert_eq!(
        run(r#"
        const SIZE=1+2;
        type Items=Vec<i64>;
        fn main()->bool{
            let v:Items=Items(1);
            let r=json::decode(Vec::<i64>,"[42]");
            type_of(v)==Vec::<i64> && r.is_ok() && Array::<i64,SIZE>==type_of([1;3])
        }
    "#),
        Value::Bool(true)
    );
}
