use tyle_compiler::compile;
use tyle_vm::*;

fn run(src: &str, fuel: u64) -> Result<String, Trap> {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{e} in {src}"));
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let value = vm.call("main", &[], fuel).map_err(|e| e.trap)?;
    Ok(vm.runtime.heap.as_str(value)?.to_owned())
}

#[test]
fn interpolation_preserves_types_and_order() {
    assert_eq!(
        run(
            r#"fn main()->str{
        let n=9007199254740993;
        let fps=12.345;
        let color:u32=255;
        "值=${n}, fps=${fps:.2}, color=${color:08x}, ${1+2}, ${true}, ${type_of(n)}"
    }"#,
            5000
        )
        .unwrap(),
        "值=9007199254740993, fps=12.35, color=000000ff, 3, true, i64"
    );
    for s in [
        "${}",
        "${false:02x}",
        "${1:.3}",
        "${1:9999x}",
        "${missing}",
        "${42",
    ] {
        assert!(
            compile(format!("fn main()->str{{\"{s}\"}}").as_bytes()).is_err(),
            "{s}"
        );
    }
}
#[test]
fn strings_and_arrays() {
    assert_eq!(
        run(
            r#"fn main()->str{
        let s="  一,A,ß  ".trim().replace(",",":").to_uppercase();
        let xs=s.split(":");
        let ys=xs.reverse().insert(1,"B").remove(2);
        if s.contains("SS") {return ys.join("-");}
        ""
    }"#,
            5000
        )
        .unwrap(),
        "SS-B-一"
    );
    assert_eq!(
        run(
            r#"fn main()->str{
        let xs=Vec::<i64>(3,2,5,1).sort().slice(1,3);
        let m=Map::<str,i64>().put("x",3).put("y",5).remove("x");
        "${xs[0]} ${xs.contains(3)} ${m.contains_key("x")} ${m.values()[0]}"
    }"#,
            5000
        )
        .unwrap(),
        "2 true false 5"
    );
}
#[test]
fn math_and_endian_bytes() {
    assert_eq!(
        run(
            r#"fn main()->str{
        let n=math::clamp(math::abs(-42),1,40);
        let b=b"abcd".write_u32_le(0,305419896);
        "${n} ${math::sqrt(9.0)} ${b.read_u32_be(0):08x} ${b.slice(0,2).len()}"
    }"#,
            5000
        )
        .unwrap(),
        "40 3 78563412 2"
    );
    assert_eq!(
        run(r#"fn main()->str{let _=b"x".read_u32_le(0);""}"#, 100),
        Err(Trap::Bounds)
    );
    assert_eq!(
        run(
            r#"fn main()->str{let _=math::abs(-9223372036854775808);""}"#,
            100
        ),
        Err(Trap::Overflow)
    );
}

#[test]
fn combinators_only_invoke_selected_callback() {
    assert_eq!(
        run(
            r#"fn main()->str{
        let m=Map::<str,i64>().put("a",20);
        let x=m.entry("a").map(|x|x*2).and_then(|n|Option::<i64>::Some(n+2));
        let y=m.entry("b").map(|x|x/0).unwrap_or(7);
        let r=Result::<i64,str>::Err("oops").map(|x|x/0).map_err(|e|e.len());
        let s=Result::<i64,str>::Ok(42).and_then(|x|Result::<str,str>::Ok(fmt::display(x)));
        "${x.unwrap_or(0)} ${y} ${r.is_err()} ${s.unwrap_or("missing")}"
    }"#,
            10000
        )
        .unwrap(),
        "42 7 true 42"
    );
}

#[test]
fn iterator_predicates_stop_before_traps_and_zip_stops_at_shorter_input() {
    assert_eq!(
        run(
            r#"fn main()->str{
        let xs=(0..12).filter(|x|x<10).skip(2).take(3).map(|x|x*2).collect();
        let a=xs.iter().any(|x| 0 < 1/(6-x-1));
        let b=(0..3).all(|x| 0 < 1/(x-1));
        let found=(0..10).find(|x|3<x).unwrap_or(0);
        let mut total=0;
        for (x,y) in xs.iter().zip(Vec::<i64>(1,2)){total=total+x*y;}
        "${a} ${b} ${found} ${total} ${(0..8).take(0).sum()}"
    }"#,
            10000
        )
        .unwrap(),
        "true false 4 16 0"
    );
}

#[test]
fn json_round_trip_nested_values_and_exact_integers() {
    let src = r#"
        enum Tag { Idle, Count(i64), Pair(i64,bool), Named { count:i64 } }
        struct Row { name:str, tags:Vec<Tag>, extra:Option<i64>, meta:Map<str,u64> }
        fn main()->str{
            let row=Row{name:"a\"\n中",tags:Vec::<Tag>(Tag::Idle,Tag::Count(3),Tag::Pair(4,true),Tag::Named{count:5}),extra:Option::<i64>::None,meta:Map::<str,u64>().put("x",18446744073709551615)};
            let text=json::encode(row).unwrap_or("bad");
            let again=json::decode(Row,text).unwrap_or(row);
            if json::decode(Row,text).is_err(){return "failed";}
            json::encode(again).unwrap_or("bad")
        }
    "#;
    let text = run(src, 10000).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"name":"a\"\n中","tags":["Idle",{"Count":3},{"Pair":[4,true]},{"Named":{"count":5}}],"extra":null,"meta":{"x":u64::MAX}})
    );
}

#[test]
fn json_rules_are_checked_even_on_defaults_and_nested_items() {
    let example = include_str!("../../../examples/standard.tyl");
    assert_eq!(
        run(example, 20000).unwrap(),
        "localhost:443, localhost:8080"
    );
    for invalid in [
        example.replace("8080", "0"),
        example.replace("443", "65536"),
        example.replace("8080", "null"),
    ] {
        assert_eq!(run(&invalid, 20000).unwrap(), "");
    }
    assert_eq!(
        run(&example.replace("port <= 65535", "port / 0 < 1"), 20000),
        Err(Trap::DivisionByZero)
    );
    for invalid in [
        example.replace("#[pure]", ""),
        example.replace("validate = valid_port", "validate = missing"),
        example.replace("443", "true"),
        example.replace("hostName", "port"),
        example.replace("443", "443, default=444"),
    ] {
        assert!(compile(invalid.as_bytes()).is_err(), "{invalid}");
    }
}
#[test]
fn rename_round_trips_and_validation_reports_the_wire_field() {
    let src = r#"
        #[pure] fn valid(x:i64)->bool {0<x}
        struct Item { #[json(rename="id",validate=valid)] key:i64 }
        fn main()->str {
            let text=json::encode(Item{key:0}).unwrap_or("");
            match json::decode(Item,text){
                Result::<Item,str>::Ok(_) => "unexpected",
                Result::<Item,str>::Err(e) => "${text} ${e}",
            }
        }"#;
    assert_eq!(
        run(src, 10000).unwrap(),
        r#"{"id":0} validation failed at Item.id"#
    );
}

#[test]
fn cross_field_checks_work_without_json() {
    let src = r#"
    #[validate(ordered)]
    struct Interval { start:i64, end:i64 }
    #[pure] fn ordered(x:Interval)->bool { x.start < x.end }
    fn main()->str {
        let a=schema::validate(Interval{start:2,end:1});
        let b=json::decode(Interval,"{\"start\":1,\"end\":2}");
        "${a.is_err()} ${b.is_ok()}"
    }"#;
    assert_eq!(run(src, 5000).unwrap(), "true true");
}

#[test]
fn pure_validation_can_return_a_domain_error_without_attributes_on_fields() {
    let src = include_str!("../../../examples/validate.tyl");
    assert_eq!(run(src, 5000).unwrap(), "volume must be at most 10");
    assert_eq!(
        run(&src.replace("volume: 11", "volume: 1"), 5000).unwrap(),
        "volume = 1"
    );
    assert!(
        compile(
            src.replace("validate(Settings, settings)", "validate(i64, settings)")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn tuple_json_roundtrip() {
    let src = r#"struct Pair{items:(u8,bool)}
        fn main()->str{
            let pair=Pair{items:(255,true)};
            let text=json::encode(pair).unwrap_or("bad");
            let decoded=json::decode(Pair,text).unwrap_or(Pair{items:(0,false)});
            "${decoded.items.0} ${decoded.items.1}"
        }"#;
    assert_eq!(run(src, 2000).unwrap(), "255 true");
}

#[test]
fn generic_validation_ties_schema_and_data() {
    let src = r#"
        #[pure] fn validate<T>(kind:Type<T>,data:T)->Result<T,str>{
            schema::validate(data)
        }
        #[pure] fn valid(x:i64)->bool{if x<1{return false;} x<11}
        struct Settings{#[json(validate=valid)] volume:i64}
        fn main()->str{
            let bad=validate(Settings,Settings{volume:11});
            let good=validate(Settings,Settings{volume:10});
            "${bad.is_err()} ${good.is_ok()}"
        }
    "#;
    assert_eq!(run(src, 5000).unwrap(), "true true");
    assert!(
        compile(
            src.replace("validate(Settings,", "validate(bool,")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn validation_can_return_the_checked_type_or_an_error() {
    let src = r#"
        #[pure]
        fn validate<T>(kind: Type<T>, data: T) -> Result<type, str> {
            let _ = schema::validate(data)?;
            Result::<type, str>::Ok(kind)
        }
        #[pure] fn positive(v: i64) -> bool { 0 < v }
        struct Settings { #[json(validate=positive)] volume: i64 }
        fn main() -> str {
            let good = validate(Settings, Settings { volume: 2 });
            let bad = validate(Settings, Settings { volume: 0 });
            "${good.unwrap_or(bool) == Settings} ${bad.is_err()}"
        }
    "#;
    assert_eq!(run(src, 5000).unwrap(), "true true");
    assert!(
        compile(
            src.replace("validate(Settings,", "validate(i64,")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn schema_builders_disappear_before_execution() {
    let src = include_str!("../../../examples/schema.tyl");
    let m = compile(src.as_bytes()).unwrap();
    let types = m.registry();
    let user = types.lookup("User").unwrap();
    assert_eq!(types.field(user, 0, 1).unwrap().1, Type::I64);
    assert_eq!(
        types.option_element(types.field(user, 0, 2).unwrap().1),
        Some(Type::Str)
    );
    for name in ["with_field", "user_schema", "named_record"] {
        assert!(m.function(name).is_none(), "{name}");
    }
    assert!(
        compile(
            src.replace("user.age == 37", "user.unknown == 37")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn collect_large_ranges_in_order_with_bounded_fuel() {
    let code = r#"fn main() -> str {
        let names = (0..10000).map(|i| i+1).collect();
        let empty = (0..0).collect();
        "${names.len()} ${names[0]} ${names[9999]} ${empty.len()}"
    }"#;
    // The compiler's default runtime has a 4 MiB heap.
    assert_eq!(run(code, 400_000).unwrap(), "10000 1 10000 0");
}

#[test]
fn collector_keeps_links_and_elements_alive_during_gc() {
    let module = compile(
        br#"
        fn main() -> str {
            let names = (0..250).map(|i| "name${i}").collect();
            names[0] + names[249]
        }
    "#,
    )
    .unwrap();
    let mut slots = vec![Slot::default(); module.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.set_auto_gc(true);
    let value = vm.call("main", &[], 8_000_000).unwrap();
    assert!(vm.runtime.heap.collections() > 0);
    assert_eq!(vm.runtime.heap.as_str(value).unwrap(), "name0name249");
}

#[test]
fn option_recovery_filter_and_conversion() {
    let src = r#"
        fn fail()->i64 { 1/0 }
        fn fallback()->Option<i64> { .Some(9) }
        fn main()->str {
            let a:Option<i64> = .Some(42);
            let b:Option<i64> = .None;
            let keep = a.filter(|n| n > 10).unwrap_or_else(fail);
            let drop = a.filter(|n| n < 10).or_else(fallback);
            let empty = b.filter(|x| x/0 == 0).unwrap_or_else(|| 7);
            let good = a.ok_or_else(|| 1/0);
            let bad = b.ok_or("missing");
            let lazy = b.ok_or_else(|| "fallback");
            let first = a.or_else(|| .Some(1/0));
            "${keep} ${drop.unwrap_or(0)} ${empty} ${good.ok().unwrap_or(0)} ${bad.err().unwrap_or("")} ${lazy.err().unwrap_or("")} ${first.unwrap_or(0)}"
        }"#;
    assert_eq!(run(src, 10000).unwrap(), "42 9 7 42 missing fallback 42");
}

#[test]
fn result_recovery_can_change_error_type() {
    let src = r#"
        fn recover(e:str)->Result<i64,bool> { .Ok(e.len()) }
        fn main()->str {
            let a:Result<i64,str> = .Ok(42);
            let b:Result<i64,str> = .Err("bad");
            let c = b.or_else(recover);
            let d = a.or_else(|e| Result::<i64,bool>::Err(1/0 == 1));
            let f = b.or_else(|e| Result::<i64,i64>::Err(e.len()+1));
            "${a.err().is_none()} ${b.ok().is_none()} ${a.unwrap_or_else(|_| 1/0)} ${b.unwrap_or_else(|e| e.len())} ${c.unwrap_or(0)} ${d.unwrap_or(0)} ${f.err().unwrap_or(0)}"
        }"#;
    assert_eq!(run(src, 10000).unwrap(), "true true 42 3 3 42 4");
}

#[test]
fn flatten_preserves_both_failure_paths() {
    let src = r#"fn main()->str {
        let a:Option<Option<i64>> = .Some(.Some(1));
        let b:Option<Option<i64>> = .Some(.None);
        let c:Option<Option<i64>> = .None;
        let x:Result<Result<i64,str>,str> = .Ok(.Ok(2));
        let y:Result<Result<i64,str>,str> = .Ok(.Err("inner"));
        let z:Result<Result<i64,str>,str> = .Err("outer");
        "${a.flatten().unwrap_or(0)} ${b.flatten().is_none()} ${c.flatten().is_none()} ${x.flatten().unwrap_or(0)} ${y.flatten().err().unwrap_or("")} ${z.flatten().err().unwrap_or("")}"
    }"#;
    assert_eq!(run(src, 10000).unwrap(), "1 true true 2 inner outer");
}

#[test]
fn transpose_swaps_option_and_result_in_both_directions() {
    let src = r#"fn main()->str {
        let a:Option<Result<i64,str>> = .Some(.Ok(42));
        let b:Option<Result<i64,str>> = .Some(.Err("bad"));
        let c:Option<Result<i64,str>> = .None;
        let x:Result<Option<i64>,str> = a.transpose();
        let y = b.transpose();
        let z = c.transpose();
        "${x.ok().flatten().unwrap_or(0)} ${y.err().unwrap_or("")} ${z.is_ok()} ${x.transpose().ok_or("absent").flatten().unwrap_or(0)} ${y.transpose().ok_or("absent").flatten().err().unwrap_or("")} ${z.transpose().is_none()}"
    }"#;
    assert_eq!(run(src, 10000).unwrap(), "42 bad true 42 bad true");
}

#[test]
fn eager_errors_and_selected_callbacks_propagate_traps() {
    for expr in [
        "Option::<i64>::Some(1).ok_or(1/0)",
        "Option::<i64>::None.ok_or_else(|| 1/0)",
        "Option::<i64>::None.unwrap_or_else(|| 1/0)",
        "Result::<i64,str>::Err(\"err\").or_else(|_| Result::<i64,str>::Ok(1/0))",
    ] {
        assert_eq!(
            run(&format!("fn main()->str{{let _={expr}; \"\"}}"), 1000),
            Err(Trap::DivisionByZero)
        );
    }
}

#[test]
fn invalid_combinators_are_rejected_even_on_unselected_paths() {
    for expr in [
        "a.filter(|x| x)",
        "a.unwrap_or_else(|x| x)",
        "a.or_else(|| Option::<str>::None)",
        "a.ok_or_else(|x| x)",
        "a.err()",
        "a.flatten()",
        "a.transpose()",
        "b.unwrap_or_else(|| 1)",
        "b.unwrap_or_else(|x| x)",
        "b.or_else(|_| Result::<bool,str>::Ok(true))",
        "b.ok(1)",
        "b.ok_or(2)",
        "b.filter(|_| true)",
        "b.flatten()",
        "b.transpose()",
        "Result::<Result<i64,bool>,str>::Err(\"e\").flatten()",
    ] {
        let src = format!("fn f(a:Option<i64>,b:Result<i64,str>){{let _={expr};}}");
        assert!(compile(src.as_bytes()).is_err(), "{expr}");
    }
}

#[test]
fn collect_does_not_need_one_live_object_per_element() {
    let source = r#"fn main()->str {
        let xs = (0..20000).map(|i|i+1).collect();
        "${xs.len()} ${xs[0]} ${xs[7]} ${xs[8]} ${xs[19999]}"
    }"#;
    assert_eq!(run(source, 1_000_000).unwrap(), "20000 1 8 9 20000");
}
