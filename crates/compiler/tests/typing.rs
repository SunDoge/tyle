use tyle_compiler::compile;
use tyle_vm::*;

fn run(src: &str) -> Value {
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 16])
        .call("main", &[], 10000)
        .unwrap()
}

#[test]
fn contexts_and_literal_precision() {
    let src = r#"
    struct Point { x:f64 }
    fn take(x:f64)->f64{return x;}
    fn main()->f64{
        let mut v:f64=-1;
        v=match true {true=>2,false=>3.5};
        let pt=Point{x:4};
        let xs=Vec<f64>(5,6).push(7);
        let m=Map<i64,f64>().put(1,8);
        return v+pt.x+xs.iter().sum()+take(9)+m.get(1);
    }"#;
    assert_eq!(run(src), Value::F64(41.0));
    assert_eq!(
        run("fn main()->f64{return 9007199254740994;}"),
        Value::F64(9007199254740994.0)
    );
    for n in [
        "9007199254740993",
        "-9007199254740993",
        "9223372036854775807",
    ] {
        let src = format!("fn main()->f64{{return {n};}}");
        assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E229");
    }
    let src = "fn main()->f64{let integral=2;return integral;}";
    let err = compile(src.as_bytes()).unwrap_err();
    assert_eq!(err.code, "E202");
    assert_eq!(&src[err.span.start..err.span.end], "integral");
    assert!(err.message.contains("expected f64, found i64"));
}
#[test]
fn expected_types_reach_lambda_bodies() {
    assert_eq!(
        run("fn main()->f64{return (0..3).map(|x| 2).filter(|v|v<3.0).sum();}"),
        Value::F64(6.0)
    );
    assert_eq!(
        run("fn main()->f64{return (0..3).fold(0,|acc,x|acc+f64(x));}"),
        Value::F64(3.0)
    );
    assert_eq!(
        run(
            "#[trailing] fn p(#[noescape] body:fn(f64)->f64)->f64{return body(1);}fn main()->f64{return p() |x| {match x<2.0{true=>3,false=>x}};}"
        ),
        Value::F64(3.0)
    );
}
#[test]
fn staged_signatures_and_exact_join() {
    let src = r#"#[pure] fn choose(n:f64)->type{if n<2.0{return f64;}return bool;}
    type Scalar=choose(1);
    fn schema(flag:bool)->Type<Scalar>{return match flag{true=>type_of(1.0),false=>Scalar};}
    fn main()->Scalar{let t=schema(true);let v:Scalar=8;return v;}"#;
    assert_eq!(run(src), Value::F64(8.0));
    let err =
        compile(b"fn f(x:bool)->Type<i64>{return match x{true=>i64,false=>bool};}").unwrap_err();
    assert!(err.message.contains("expected Type<i64>, found Type<bool>"));
    assert!(
        compile(b"fn f(x:bool)->Type<i64>{let t=match x{true=>i64,false=>bool};return t;}")
            .is_err()
    );
}
#[test]
fn infer_instantiations_from_types_not_tokens() {
    let src = r#"
    fn id<T>(x:T)->T{return x;}
    fn second<A,B>(x:A,y:B)->B{return y;}
    fn first<T>(xs:Vec<T>)->T{return xs.get(0);}
    fn schema<T>(t:Type<T>)->type{return T;}
    fn main()->f64{
        let i=id(2);
        let xs=Vec<f64>(3);
        let t=type_of(i);
        if schema(t)==i64 {return second(i,first(xs))+id(4);}
        return 0;
    }"#;
    assert_eq!(run(src), Value::F64(7.0));
    assert_eq!(
        run(
            "fn empty<T>()->Vec<T>{return Vec<T>();}fn main()->i64{let xs:Vec<i64>=empty();return xs.len();}"
        ),
        Value::I64(0)
    );
    assert_eq!(
        run("#[pure] fn pick<T>(x:T)->type{return T;}type N=pick(2);fn main()->N{return 42;}"),
        Value::I64(42)
    );
    for src in [
        "fn same<T>(a:T,b:T)->T{return a;}fn f()->i64{return same(1,true);}",
        "fn missing<T>()->bool{return true;}fn f()->bool{return missing();}",
        "fn schema<T>(s:Type<T>)->bool{return true;}fn f(t:type)->bool{return schema(t);}",
        "fn f<T>(x:T)->T{return true;}fn g()->i64{return f(1);}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
#[test]
fn recursive_specialization_and_iterator_callbacks() {
    let src = r#"
    fn id<T>(a:T)->T{return a;}
    fn repeat<T>(a:T,n:i64)->T{
        if n<1{return a;}
        return repeat(a,n-1);
    }
    fn lookup<K,V>(m:Map<K,Vec<V>>,k:K)->V{return m.get(k).get(0);}
    fn main()->i64{
        let m=Map<str,Vec<i64>>().put("k",Vec<i64>(5));
        let v=lookup(m,"k");
        return repeat(v,3)+(0..4).map(id).sum();
    }"#;
    assert_eq!(run(src), Value::I64(11));
    assert_eq!(
        run("fn id<T>(x:T)->T{return x;}fn main()->i64{return id(1)+id::<i64>(2);}"),
        Value::I64(3)
    );
    assert_eq!(
        run("fn main()->Type<i64>{return (0..3).fold(i64,|acc,i|acc);}"),
        Value::Type(Type::I64)
    );
    assert!(compile(b"fn main()->Type<i64>{return (0..3).fold(i64,|acc,i|bool);}").is_err());
}
#[test]
fn bounded_inference_and_no_dynamic_schema_escape() {
    let mut src = String::from("fn id<T>(x:T)->T{return x;}fn main()->i64{");
    for i in 0..33 {
        src += &format!("let t{i}=id(S{i}{{x:1}});");
    }
    src += "return 1;}";
    for i in 0..33 {
        src += &format!("struct S{i}{{x:i64}}");
    }
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E002");
    let src = "fn is_num<T>(s:Type<T>)->bool{return T==i64;}fn f(s:type)->bool{return is_num(s);}";
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E230");
    let src = "fn is_num<T>(s:Type<T>)->bool{return T==i64;}fn f(s:type)->bool{if s==i64{return is_num(s);}return false;}fn main()->bool{return f(i64);}";
    assert_eq!(run(src), Value::Bool(true));
    assert_eq!(
        compile(b"fn id<T>(x:T)->T{return x;}#[pure] fn call()->bool{return id(true);}")
            .unwrap_err()
            .code,
        "E225"
    );
}

#[test]
fn binding_errors_identify_the_input() {
    for (source, needle) in [
        (
            "fn f(size:i64){} fn main(){f(false);}",
            "argument `size`: expected i64, found bool",
        ),
        (
            "struct Boxed{flag:bool} fn f(n:i64)->Boxed{.{flag:n}}",
            "field `flag`: expected bool, found i64",
        ),
        (
            "fn f(size:i64){} fn main(){f(siz:1);}",
            "Available names: size",
        ),
        ("fn f(){let a=1;a=2;}", "let mut"),
    ] {
        let error = compile(source.as_bytes()).unwrap_err();
        assert!(error.message.contains(needle), "{error}");
    }
}
