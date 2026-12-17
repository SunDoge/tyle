use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;

#[test]
fn full_width_numbers() {
    assert_eq!(size_of::<Slot>(), 8);
    let module = compile(
        br#"
    fn id(x:i64)->i64{return x;}
    fn next(x:i64)->i64{return x+1;}
    fn map_roundtrip(x:i64)->i64{return Map<i64,i64>().put(x,x).get(x);}
    fn array_roundtrip(x:f64)->f64{return Array<f64>().push(x).get(0);}
    fn rounded(x:i64)->f64{return f64(x);}
    fn nan()->f64{return 0.0/0.0;}
    fn real(x:f64)->f64{return x;}
    fn calc(x:f64)->f64{return -x*2.5+5e-1/2.0;}
    fn test(x:f64)->bool{return x!=x;}
    fn lt(x:f64)->bool{return x<0.25;}
    fn as_int(x:f64)->i64{return i64(x);}
    fn main()->bool{return type_of(f64(1))==f64;}
    fn wide()->i64{return 9007199254740993+2;}
    fn infinity()->f64{return 1.0/0.0;}
    fn zero()->bool{return -0.0==0.0;}
    struct Mixed{wide:i64,real:f64}
    fn pair(w:i64,r:f64)->Mixed{return Mixed{wide:w,real:r};}
    fn left(p:Mixed)->i64{return p.wide;}
    fn right(p:Mixed)->f64{return p.real;}
    "#,
    )
    .unwrap();
    let size = module.slots_for_depth(4).unwrap();
    let mut slots = vec![Slot::default(); size];
    let mut frames = [Frame::default(); 4];
    let mut reg = Vm::new(&module, &mut slots, &mut frames);
    let p = Program::compile(&module, size, 4).unwrap();
    let mut wasm = p.instantiate(Runtime::default()).unwrap();
    type Call<'a> = dyn FnMut(&str, &[Value]) -> Result<Value, Failure> + 'a;
    let calls: [&mut Call; 2] = [&mut |n, a| reg.call(n, a, 100), &mut |n, a| {
        wasm.call(n, a, 100)
    }];
    for call in calls {
        for i in [i64::MIN, -9007199254740993, 9007199254740993, i64::MAX] {
            assert_eq!(call("map_roundtrip", &[Value::I64(i)]), Ok(Value::I64(i)));
            assert_eq!(call("id", &[Value::I64(i)]), Ok(Value::I64(i)));
        }
        assert_eq!(
            call("next", &[Value::I64(1 << 53)]),
            Ok(Value::I64(9007199254740993))
        );
        assert_eq!(
            call("rounded", &[Value::I64(9007199254740993)]),
            Ok(Value::F64(9007199254740992.0))
        );
        let Value::F64(n) = call("nan", &[]).unwrap() else {
            panic!()
        };
        assert_eq!(n.to_bits(), f64::NAN.to_bits());
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1e20] {
            assert_eq!(
                call("as_int", &[Value::F64(invalid)]).unwrap_err().trap,
                Trap::Overflow
            );
        }
        assert_eq!(
            call("as_int", &[Value::F64(-9223372036854775808.0)]),
            Ok(Value::I64(i64::MIN))
        );
        assert_eq!(call("wide", &[]), Ok(Value::I64(9007199254740995)));
        assert_eq!(call("calc", &[Value::F64(2.)]), Ok(Value::F64(-4.75)));
        assert_eq!(call("as_int", &[Value::F64(-3.9)]), Ok(Value::I64(-3)));
        assert_eq!(
            call("as_int", &[Value::F64(9223372036854775808.)])
                .unwrap_err()
                .trap,
            Trap::Overflow
        );
        assert_eq!(call("lt", &[Value::F64(0.1)]), Ok(Value::Bool(true)));
        assert_eq!(call("test", &[Value::F64(f64::NAN)]), Ok(Value::Bool(true)));
        assert_eq!(call("infinity", &[]), Ok(Value::F64(f64::INFINITY)));
        assert_eq!(call("main", &[]), Ok(Value::Bool(true)));
        assert_eq!(call("zero", &[]), Ok(Value::Bool(true)));
        for bits in [
            0x7ff8_1234_5678_9abc,
            0xffff_ffff_ffff_ffff,
            0x8000_0000_0000_0000,
            1,
        ] {
            let x = Value::F64(f64::from_bits(bits));
            let Value::F64(v) = call("real", &[x]).unwrap() else {
                panic!()
            };
            assert_eq!(v.to_bits(), bits);
            let Value::F64(y) = call("array_roundtrip", &[x]).unwrap() else {
                panic!()
            };
            assert_eq!(y.to_bits(), bits);
            let pair = call("pair", &[Value::I64(i64::MAX), x]).unwrap();
            assert_eq!(call("left", &[pair]), Ok(Value::I64(i64::MAX)));
            let Value::F64(v) = call("right", &[pair]).unwrap() else {
                panic!()
            };
            assert_eq!(v.to_bits(), bits);
        }
    }
}
#[test]
fn no_implicit_conversion() {
    for s in ["1.0+1", "1+1.0", "1e500", "true", "f64(bool)", "1.0e-"] {
        assert!(
            compile(format!("fn f()->f64{{return {s};}}").as_bytes()).is_err(),
            "{s}"
        );
    }
}
