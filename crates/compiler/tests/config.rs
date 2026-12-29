mod support;
use tyle_vm::Value;
#[test]
fn spreads() {
    let src = r#"
    struct S { a:i64,b:i64 }
    fn main()->i64 {
        let a=[1,2];
        let b=[..a,3,..a];
        let x:Map<str,i64> = .{"k":1,"l":2};
        let y:Map<str,i64> = .{..x,"k":9};
        let z=Map::<str,i64>{"l":5,..y};
        let s=S{a:1,b:2};
        let t:S=.{a:7,..s};
        b[4]+z["l"]+z["k"]+x["k"]+t.b
    }"#;
    assert_eq!(support::run_main::<32>(src, 100000), Ok(Value::I64(16)));
    for e in [
        "[..1]",
        "[..[1],true]",
        "[..[1];2]",
        "Map::<str,i64>{..[1]}",
    ] {
        assert!(tyle_compiler::compile(format!("fn main(){{let x={e};}}").as_bytes()).is_err());
    }
}
#[test]
fn raw_strings() {
    assert_eq!(
        support::run_main::<32>(
            r###"
fn main()->bool {
    let a = r##"a"#${name}
尾"##;
    r"^\d+$" == "^\\d+$" && a == "a\"#$"+"{name}\n尾"
}"###,
            100000
        ),
        Ok(Value::Bool(true))
    );
    assert!(tyle_compiler::compile(br##"fn main()->str { r#"x" }"##).is_err());
}
#[test]
fn validation_paths() {
    let src = r#"
#[pure] fn port(x:i64)->Option<str>{if x<1{return .Some("invalid port");} .None}
struct Server{#[json(validate=port)] port:i64}
struct Settings{servers:Vec<Server>}
fn main()->bool{
    let cfg=Settings{servers:[.{port:0},.{port:1},.{port:-1}]};
    let errors=schema::validate_all(cfg);
    errors.len()==2 && errors[0].path=="servers[0].port" && errors[1].path=="servers[2].port" && errors[1].message=="invalid port" && schema::validate(cfg).is_err()
}"#;
    assert_eq!(support::run_main::<32>(src, 100000), Ok(Value::Bool(true)));
}

#[test]
fn map_order_and_nested_validation() {
    let src = r##"
#[pure] fn valid(x:i64)->bool{x>0}
struct Item{#[json(validate=valid)] n:i64}
struct Settings{groups:Map<str,Vec<Item>>}
fn main()->bool{
    let a:Map<str,Vec<Item>> = .{"a":[.{n:1}],"b":[]};
    let b:Map<str,Vec<Item>> = .{..a,"a":[.{n:0}],"c":[.{n:2}]};
    let issues=schema::validate_all(Settings{groups:b});
    b.keys()[0]=="a" && b.keys()[2]=="c" && a["a"][0].n==1 && issues.len()==1 && issues[0].path==r#"groups["a"][0].n"#
}"##;
    assert_eq!(support::run_main::<32>(src, 100000), Ok(Value::Bool(true)));
}
#[test]
fn empty_spreads_and_validation() {
    let src = r#"
fn main()->bool{
    let a:Vec<i64>=[..[],..[]];
    let m:Map<str,i64> = .{..Map::<str,i64>{},..Map::<str,i64>{}};
    m.len()==0 && a.len()==0 && schema::validate_all(a).len()==0
}"#;
    assert_eq!(support::run_main::<32>(src, 100000), Ok(Value::Bool(true)));
}

#[test]
fn spread_evaluation_order() {
    let src = r#"
fn next(p:&mut i64)->i64{p.set(p.get()+1);p.get()}
fn main()->i64{
    let mut n=0;
    let p=&mut n;
    let xs=[next(p),..[next(p)],next(p)];
    let m=Map::<i64,i64>{next(p):next(p),..Map::<i64,i64>{next(p):next(p)},next(p):next(p)};
    xs[0]*100+xs[1]*10+xs[2]+m[4]+m[6]+m[8]+p.get()
}"#;
    assert_eq!(support::run_main::<32>(src, 100000), Ok(Value::I64(153)));
}
