use tyle_compiler::compile;
use tyle_vm::*;

fn run(source: &str, i: i64) -> Result<Value, Trap> {
    let m = compile(source.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(16).unwrap()];
    Vm::new(&m, &mut slots, &mut [Frame::default(); 16])
        .call("test", &[Value::I64(i)], 100_000)
        .map_err(|e| e.trap)
}

#[test]
fn fixed_and_dynamic() {
    let example =
        include_str!("../../../examples/arrays.tyl").to_owned() + "fn test(i:i64)->i64{main()}";
    assert_eq!(run(&example, 0), Ok(Value::I64(42)));
    assert_eq!(
        run("fn test(i:i64)->i64{let v:Vec<i64>=[];v.push(42)[i]}", 0),
        Ok(Value::I64(42))
    );
    assert_eq!(
        run(
            "fn test(i:i64)->u8{let x:Array<u8,256>=[255;256]; x[i]}",
            255
        ),
        Ok(Value::U8(255))
    );
    assert_eq!(
        run("fn test(i:i64)->i64{let a=[10,20,12];a.iter().sum()}", 0),
        Ok(Value::I64(42))
    );
}

#[test]
fn copied_values_and_checked_index() {
    let src = "fn test(i:i64)->i64{let mut a=[[10,11],[20,21]];let b=a;a=[[0,0];2];b[i][1]}";
    assert_eq!(run(src, 1), Ok(Value::I64(21)));
    for i in [-1, 2, i64::MAX] {
        assert_eq!(run(src, i), Err(Trap::Bounds));
    }
    let src = "fn bump(c:Cell<i64>)->i64{c.set(c.get()+1);c.get()}
    fn test(i:i64)->i64{let c=Cell<i64>(0);let a=[bump(c);3];let f=[a] |j:i64| a[j];f(i)+c.get()}";
    assert_eq!(run(src, 2), Ok(Value::I64(2)));
}

#[test]
fn bad_array_types() {
    for src in [
        "fn f(x:Array<i64>){}",
        "fn f(x:Array<i64,0>){}",
        "fn f(x:Array<i64,257>){}",
        "fn f(n:i64){let x=[0;n];}",
        "fn f(){let x=[0,true];}",
        "fn f(){let x:Array<i64,2>=[0];}",
        "fn f(){let x=[0,1][2];}",
        "fn f(){let x=[0,1][-1];}",
        "fn f(){let x=[0,1].push(2);}",
        "fn f(){let x:Vec<i64>=Vec<i64>();let y:Array<i64,2>=x;}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}

#[test]
fn length_is_part_of_type_identity() {
    let source = r#"
    #[pure] fn twice(x:i64)->i64{x*2}
    const SIZE = twice(2);
    fn test(i:i64)->bool{
        let row:Array<i64,SIZE>=[i;SIZE];
        type_of(row)==Array<i64,4> && type_of(row)!=Array<i64,3> && type_of(row)!=Vec<i64>
    }"#;
    assert_eq!(run(source, 5), Ok(Value::Bool(true)));
}
