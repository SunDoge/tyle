use tyle_compiler::compile;
use tyle_vm::*;
#[test]
fn nested_patterns_let_else_and_continue() {
    let src = r#"
        struct Row{key:i64,value:Option<i64>}
        fn read(row:Row)->i64{
            let Row{key, value: .Some(x)}=row else {return 0;};
            key+x
        }
        fn main()->i64{
            let row=Row{key:2,value:Option::<i64>::Some(20)};
            let Row{value:maybe,..}=row;
            let Some(x)=maybe else {return 1;};
            let mut n=0;
            for v in Vec::<Option<i64>>(Option::<i64>::None,maybe){
                let Some(k)=v else {continue;};
                n=n+k;
            }
            if n==x{read(row)}else{1/0}
        }
    "#;
    for (source, expected) in [(src.into(), 22), (src.replace("Some(20)", "None"), 1)] {
        let m = compile(source.as_bytes()).unwrap();
        let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
        let mut frames = [Frame::default(); 8];
        assert_eq!(
            Vm::new(&m, &mut slots, &mut frames).call("main", &[], 1000),
            Ok(Value::I64(expected))
        );
    }
}
#[test]
fn rejects_fallthrough_and_invalid_bindings() {
    for body in [
        "let Some(x)=v;x",
        "let Some(x)=v else {};x",
        "let Some(x)=v else {return x;};x",
        "let Some(x)=v else {return 0;};x=3;x",
        "let x=1;let Some(x)=v else {return 0;};x",
        "let S{x,y:x}=S{x:1,y:2};x",
        "let S{x,..}=S{x:1,y:2} else {return 1;};x",
    ] {
        assert!(
            compile(
                format!("struct S{{x:i64,y:i64}} fn test(v:Option<i64>)->i64{{{body}}}").as_bytes()
            )
            .is_err(),
            "{body}"
        );
    }
}

#[test]
fn tuple_results_destructure_and_preserve_field_types() {
    let src = r#"
        fn divide(n:i64,d:i64)->(i64,i64){(n/d,n-(n/d)*d)}
        fn left<A,B>(pair:(A,B))->A{pair.0}
        fn main()->i64{
            let (q,r)=divide(17,5);
            let pair:(u8,(bool,i64))=(42,(true,q+r));
            let (n,(ok,total))=pair;
            if ok { i64(n)+total+left(divide(9,3))+pair.1.1 } else {0}
        }"#;
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
    let mut frames = [Frame::default(); 8];
    assert_eq!(
        Vm::new(&m, &mut slots, &mut frames).call("main", &[], 2000),
        Ok(Value::I64(55))
    );
    for bad in [
        "fn f()->(i64,bool){(1,2)}",
        "fn f()->i64{(1,true).2}",
        "fn f()->i64{let (a,b,c)=(1,2);a}",
        "fn f()->i64{let (a,a)=(1,2);a}",
        "fn f()->i64{let (a,true)=(1,false);a}",
    ] {
        assert!(compile(bad.as_bytes()).is_err(), "{bad}")
    }
}
#[test]
fn grouped_binding_takes_snapshot_and_tuple_annotations_work_in_closures() {
    for source in [
        "fn main()->i64{let mut x=1;let (y)=x;x=3;y}",
        "fn main()->i64{let f=[] |p:(i64,bool,)|{p.0};f((1,false,))}",
    ] {
        let m = compile(source.as_bytes()).unwrap();
        let mut slots = vec![Slot::default(); m.slots_for_depth(8).unwrap()];
        let mut frames = [Frame::default(); 8];
        assert_eq!(
            Vm::new(&m, &mut slots, &mut frames).call("main", &[], 2000),
            Ok(Value::I64(1))
        );
    }
}
