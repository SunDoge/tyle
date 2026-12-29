use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;

fn check(src: &str, want: Result<Value, Trap>) {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{src}\n{e:?}"));
    let n = m.slots_for_depth(8).unwrap();
    let mut slots = vec![Slot::default(); n];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let p = Program::compile(&m, n, 8).unwrap();
    let mut other = p.instantiate(Runtime::default()).unwrap();
    for fuel in (0..96).chain([100000]) {
        let a = vm.call("main", &[], fuel);
        assert_eq!(a, other.call("main", &[], fuel), "{src} {fuel}");
        if fuel == 100000 {
            assert_eq!(a.map_err(|e| e.trap), want, "{src}");
        }
        vm.runtime.collect(&[]);
        other.runtime().collect(&[]);
    }
}

#[test]
fn local_errors_never_catch_traps() {
    check(
        r#"fn main()->i64{
        let mut n=0;
        let value=try { n=n+1; let x=json::decode(i64,"bad")?; n=n+2; x/0 };
        return match value {Result::<i64,str>::Ok(_)=>0, Result::<i64,str>::Err(_)=>n};
    }"#,
        Ok(Value::I64(1)),
    );
    check(
        "fn main()->i64{let _=try{let x=Result::<i64,i32>::Ok(1)?;x/0};return 0;}",
        Err(Trap::DivisionByZero),
    );
    check(
        "fn main()->i64{let _=try{let x=Result::<i64,i32>::Ok(1)?;x+9223372036854775807};return 0;}",
        Err(Trap::Overflow),
    );
    check(
        "fn main()->i64{let r:Result<u8,str>=try{255};return match r{Result::<u8,str>::Ok(x)=>i64(x),Result::<u8,str>::Err(_)=>0};}",
        Ok(Value::I64(255)),
    );
    check(
        "fn main()->i64{let r:Result<i64,str>=try{if true{return 7;} 8};return 9;}",
        Ok(Value::I64(7)),
    );
}

#[test]
fn nested_blocks_rewrap_errors() {
    check(
        r#"fn read()->Result<i64,i32>{
       return try{
          let n=Result::<u8,i32>::Ok(5)?;
          let v=try{let x=Result::<bool,i32>::Err(42)?;1};
          i64(n)+v?
       };
    }
    fn main()->i64{return match read(){Result::<i64,i32>::Ok(x)=>x,Result::<i64,i32>::Err(e)=>i64(e)};}"#,
        Ok(Value::I64(42)),
    );
    check(
        r#"fn main()->i64{
        let a=try{let x=Result::<u8,str>::Ok(1)?;i64(x)+1};
        return 2;
    }"#,
        Ok(Value::I64(2)),
    );
}

#[test]
fn reject_ambiguous_or_mixed_error_types() {
    for s in [
        "let v=try{1};",
        "let v=try{1?};",
        "let v=try{Option::<u8>::None?};",
        "let v=try{let a=Result::<u8,str>::Ok(1)?;Result::<i32,i64>::Err(1)?};",
        "let v:Result<u8,str>=try{Result::<u8,i64>::Ok(1)?};",
        "let v:Result<u8,str>=try{1i64};",
        "let v:Result<i64,str>=try{};",
        "let v:Result<i64,str>=try{1;};",
    ] {
        assert!(
            compile(format!("fn main()->i64{{{s}return 0;}}").as_bytes()).is_err(),
            "{s}"
        );
    }
}

#[test]
fn nullable_fields_maps_and_variants() {
    check(
        r#"struct U {name:str,n:Option<u8>}
    fn main()->i64{
      let result=try{
        let users=json::decode(Map::<str,Vec<U>>,"{\"a\":[{\"name\":\"Ada\"},{\"n\":null,\"name\":\"Tom\"},{\"n\":42,\"name\":\"Li\"}]}")?;
        let a=users["a"];
        let mut sum=0;
        for u in a {sum=sum+match u.n{ Option::<u8>::Some(n)=>i64(n),Option::<u8>::None=>1 };}
        sum
      };
      return match result {Result::<i64,str>::Ok(x)=>x,Result::<i64,str>::Err(_)=>-1};
    }"#,
        Ok(Value::I64(44)),
    );
    check(
        r#"enum Event{Idle,Count(i64),Pair(i64,i64),Point{x:i64,y:Option<i64>}}
    fn main()->i64{
      let r=try{
        let events=json::decode(Vec::<Event>,"[\"Idle\",{\"Count\":3},{\"Pair\":[4,5]},{\"Point\":{\"x\":7}}]")?;
        let mut n=0;
        for event in events{
          n=n+match event{
            Event::Idle=>1,
            Event::Count(x)=>x,
            Event::Pair(a,b)=>a+b,
            Event::Point{x:x,y:_}=>x,
          };
        }
        n
      };
      return match r{Result::<i64,str>::Ok(x)=>x,Result::<i64,str>::Err(_)=>-1};
    }"#,
        Ok(Value::I64(20)),
    );
    check(
        r#"fn main()->bool{
        let r=try{let n=json::decode(Option::<i32>,"null")?;match n{Option::<i32>::None=>true,_=>false}};
        return match r{Result::<bool,str>::Ok(ok)=>ok,_=>false};
    }"#,
        Ok(Value::Bool(true)),
    );
}

#[test]
fn malformed_payloads_are_errors() {
    for (t, input) in [
        ("Option::<u8>", "256"),
        ("i64", "null"),
        ("User", r#"{"age":null}"#),
        ("User", r#"{"age":1,"name":null}"#),
        ("User", r#"{"name":"a","extra":1}"#),
        ("User", r#"{"name":"a",}"#),
        ("Map::<str,u8>", r#"{"a":1,"\u0061":2}"#),
        ("Event", r#"{"Pair":[1]}"#),
        ("Event", r#"{"Pair":[1,2],"X":0}"#),
        ("Event", r#""Other""#),
        ("Event", r#"{"Pair":[1,2,3]}"#),
    ] {
        let src = format!(
            r#"struct User{{name:str,age:Option<u8>}} enum Event{{Idle,Pair(u8,u8)}}
          fn main()->bool{{let r=try{{let _=json::decode({t},{input:?})?;false}};
          return match r{{Result::<bool,str>::Ok(x)=>x,Result::<bool,str>::Err(_)=>true}};}}"#
        );
        check(&src, Ok(Value::Bool(true)));
    }
}

#[test]
fn propagation_boundaries_and_scopes() {
    check(
        r#"
        #[trailing]
        fn run_block(#[noescape] body:fn()->Result<i64,u8>)->Result<i64,u8>{return body();}
        fn main()->i64{
            let r=try{
                let failed=run_block(){let _=Result::<bool,u8>::Err(3)?;Result::<i64,u8>::Ok(0)};
                let k=match failed{Result::<i64,u8>::Err(e)=>i64(e),_=>0};
                let delta=Result::<i64,str>::Ok(4)?;
                k+delta
            };
            return match r{Result::<i64,str>::Ok(v)=>v,_=>0};
        }
    "#,
        Ok(Value::I64(7)),
    );
    check(
        r#"
        fn main()->i64{
            let mut sum=0;
            for i in 0..4{
                let r=try{
                    if i==1{let _=Result::<i64,str>::Err("skip")?;}
                    if i==2{continue;}
                    i
                };
                sum=sum+match r{Result::<i64,str>::Ok(n)=>n,_=>0};
            }
            return sum;
        }
    "#,
        Ok(Value::I64(3)),
    );
    check(
        r#"fn main()->i64{
        let result:Result<Result<i64,str>,u8>=try{Result::<i64,str>::Err("data")};
        return match result{Result::<Result<i64,str>,u8>::Ok(Result::<i64,str>::Err(_))=>1,_=>0};
    }"#,
        Ok(Value::I64(1)),
    );
    check(
        r#"fn main()->i64{
        let _=try{let _=Result::<bool,i64>::Ok(true)?; Vec::<i64>()[0]};
        return 1;
    }"#,
        Err(Trap::Bounds),
    );
}

#[test]
fn nested_variant_patterns() {
    check(
        "fn extract_value(x:Result<Option<i64>,str>)->i64{
        return match x{.Ok(.Some(n))=>n,.Ok(.None)=>0,.Err(_)=>-1};}
        fn main()->i64{return extract_value(Result::<Option<i64>,str>::Ok(Option::<i64>::Some(42)));}",
        Ok(Value::I64(42)),
    );
}

#[test]
fn synchronous_call_drains_yields() {
    check(
        include_str!("../../../examples/async.tyl"),
        Ok(Value::I64(42)),
    );
    check(
        "enum Pair{V(i64,bool)} fn main()->i64{yield Pair::V(9,true);return 1/0;}",
        Err(Trap::DivisionByZero),
    );
}

#[test]
fn interface_dispatch() {
    check(
        include_str!("../../../examples/interface.tyl"),
        Ok(Value::I64(42)),
    );
}

#[test]
fn reject_unscheduled_tasks() {
    let m = compile(include_bytes!("../../../examples/tasks.tyl")).unwrap();
    assert!(
        Program::compile(&m, 128, 32)
            .err()
            .unwrap()
            .contains("task scheduling")
    );
}

#[test]
fn suspend_import_needs_register_vm() {
    let m = compile(b"#[suspend] import fn wait()->bool;fn main()->bool{return wait();}").unwrap();
    assert!(
        Program::compile(&m, 128, 32)
            .err()
            .unwrap()
            .contains("suspending imports")
    );
}

#[test]
fn optional_results_preserve_payloads_and_fuel() {
    check(
        r#"fn main()->i64 {
            let value:Result<i64,u8> = Option::<i64>::Some(42).ok_or_else(|| 1);
            let next:Result<i64,str> = value.or_else(|_| .Err("bad"));
            let nested:Option<Result<i64,str>> = .Some(next);
            let recovered = nested.transpose().transpose().ok_or("missing").flatten();
            recovered.ok().filter(|n| n > 0).unwrap_or_else(|| 1/0)
        }"#,
        Ok(Value::I64(42)),
    );
    check(
        r#"fn main()->i64 {
            let a:Result<i64,u8> = Option::<i64>::None.ok_or(7);
            a.err().or_else(|| .Some(0)).map(|e| i64(e)).unwrap_or(0)
        }"#,
        Ok(Value::I64(7)),
    );
}

#[test]
fn typed_guards_preserve_fuel_and_local_exit() {
    check(
        r#"
        enum Issue { Read(i64) }
        fn bad()->Result<i64,i64>{ return .Err(42); }
        fn main()->i64 {
            let r:Result<i64,Issue> = try {
                ensure(true, .Read(1/0))?;
                bad().context(Issue::Read)?
            };
            match r { .Ok(n)=>n, .Err(.Read(n))=>n }
        }"#,
        Ok(Value::I64(42)),
    );
}

#[test]
fn pipeline_fuel_parity() {
    check(
        include_str!("../../../examples/pipeline.tyl"),
        Ok(Value::I64(42)),
    );
}

#[test]
fn local_mutation_and_shared_references() {
    check(
        include_str!("../../../examples/references.tyl"),
        Ok(Value::I64(42)),
    );
    check(
        include_str!("../../../examples/mut_params.tyl"),
        Ok(Value::I64(42)),
    );
}
