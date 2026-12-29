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
    let src = "fn bump(c:&mut i64)->i64{c.set(c.get()+1);c.get()}
    fn test(i:i64)->i64{let c=Ref(0);let a=[bump(c);3];let f=[a] |j:i64| a[j];f(i)+c.get()}";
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
        "fn f(){let a:Array<i64,2>=[0,1];let x=a[2];}",
        "fn f(){let a:Array<i64,2>=[0,1];let x=a[-1];}",
        "fn f(){let a:Array<i64,2>=[0,1];let x=a.push(2);}",
        "fn f(){let x:Vec<i64>=Vec::<i64>();let y:Array<i64,2>=x;}",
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
        type_of(row)==Array::<i64,4> && type_of(row)!=Array::<i64,3> && type_of(row)!=Vec::<i64>
    }"#;
    assert_eq!(run(source, 5), Ok(Value::Bool(true)));
}

#[test]
fn vector_literals_and_explicit_sharing() {
    let src = r#"
        fn increment(p: &mut Vec<i64>) { p[0] += 1; }
        fn test(i: i64) -> bool {
            let a = [1, 2];
            let mut c = a;
            c[i] = 42;
            let snapshot = c;
            let p = &mut c;
            p[0] = 100;
            increment(p);
            type_of(a) == Vec::<i64> && type_of([1; 2]) == Array::<i64, 2> &&
                a[0] == 1 && snapshot[0] == 42 && c[0] == 101 && p[0] == 101
        }
    "#;
    assert_eq!(run(src, 0), Ok(Value::Bool(true)));
    assert_eq!(run(src, 2), Err(Trap::Bounds));
    assert_eq!(
        run("fn test(i:i64)->i64{let mut a=[1,2];a=a.push(42);a[i]}", 2),
        Ok(Value::I64(42))
    );
}

#[test]
fn projected_index_writes_are_checked_and_evaluate_once() {
    let src = r#"
        fn idx(hits:&mut i64)->i64{hits.*+=1;0}
        fn test(i:i64)->i64{
            let mut hits=0;
            let mut rows=[[20,21]];
            let old=rows;
            rows[idx(&mut hits)][i]+=1;
            old[0][0]+rows[0][0]+hits
        }
    "#;
    assert_eq!(run(src, 0), Ok(Value::I64(42)));
    for src in [
        "fn f(){let a=[1];a[0]=2;}",
        "fn f(a:&Vec<i64>){a[0]=1;}",
        "fn f(){let mut a=[1];a[0]=false;}",
        "fn f(){let mut a:Array<i64,1>=[0];a[1]=2;}",
        "fn f(){let x=[];}",
    ] {
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
}
