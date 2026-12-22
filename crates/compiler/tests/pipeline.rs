mod support;
use tyle_compiler::compile;
use tyle_vm::{Trap, Value};

fn run(src: &str) -> Result<Value, Trap> {
    support::run_main::<24>(src, 10000)
}

#[test]
fn precedence_and_first_argument() {
    assert_eq!(
        run(include_str!("../../../examples/pipeline.tyl")),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run("fn invert(b:bool)->bool{!b} fn main()->bool{true || false && true |> invert()}"),
        Ok(Value::Bool(false))
    );
    assert_eq!(
        run("fn pair(x:i64,y:i64)->i64{x*10+y}fn main()->i64{1|2 |> pair(4) |> pair(5)}"),
        Ok(Value::I64(345))
    );
    assert_eq!(
        run("fn id<T>(x:T)->T{x}fn main()->i64{if false {1}else{42} |> id::<i64>()}"),
        Ok(Value::I64(42))
    );
}

#[test]
fn left_side_runs_once_before_explicit_arguments() {
    assert_eq!(
        run(r#"
        fn next(c:Cell<i64>)->i64{c.set(c.get()+1); c.get()}
        fn pack(x:i64,y:i64,z:i64)->i64{x*100+y*10+z}
        fn main()->i64{
            let c=Cell<i64>(0);
            next(c) |> pack(z:next(c),y:next(c))
        }
    "#),
        Ok(Value::I64(132))
    );
    assert_eq!(
        run("fn f(x:i64,y:i64)->i64{x+y}fn main()->i64{1/0 |> f(9223372036854775807+1)}"),
        Err(Trap::DivisionByZero)
    );
}

#[test]
fn question_mark_short_circuits_before_next_stage() {
    let src = r#"
        fn checked(n:i64)->Result<i64,i64>{if n<0{return .Err(42);} .Ok(n)}
        fn add(a:i64,b:i64)->i64{a+b}
        fn main()->i64{
            let r:Result<i64,i64>=try{-1 |> checked()? |> add(1/0)};
            match r{.Ok(v)=>v,.Err(e)=>e}
        }
    "#;
    assert_eq!(run(src), Ok(Value::I64(42)));
    assert_eq!(
        run(&src.replace("-1 |>", "1 |>")),
        Err(Trap::DivisionByZero)
    );
}

#[test]
fn invalid_stages_and_limits() {
    for stage in [
        "f",
        "(f)()",
        ".f()",
        "f(_)",
        "f(1, _)",
        "|x| x",
        "object.f()",
        "f(true)",
        "f(x:2)",
    ] {
        let src = format!("fn f(x:i64,y:i64=1)->i64{{x+y}}fn main()->i64{{1 |> {stage}}}");
        assert!(compile(src.as_bytes()).is_err(), "{stage}");
    }
    let src = format!(
        "fn f(x:i64)->i64{{x}}fn main()->i64{{1{}}}",
        " |> f()".repeat(2000)
    );
    assert_eq!(compile(src.as_bytes()).unwrap_err().code, "E002");
}
