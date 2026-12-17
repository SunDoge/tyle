use tyle_compiler::compile;
use tyle_vm::*;
use tyle_wasm::Program;

fn check(src: &str, expected: Result<Value, Trap>) {
    let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let count = m.slots_for_depth(8).unwrap();
    let mut slots = vec![Slot::default(); count];
    let mut frames = [Frame::default(); 8];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let p = Program::compile(&m, count, 8).unwrap();
    let mut w = p.instantiate(Runtime::default()).unwrap();
    for fuel in (0..32).chain([10000]) {
        let got = vm.call("main", &[], fuel);
        assert_eq!(got, w.call("main", &[], fuel), "{src} {fuel}");
        if fuel == 10000 {
            assert_eq!(got.map_err(|e| e.trap), expected, "{src}");
        }
    }
}

#[test]
fn widths_and_layout() {
    assert_eq!(size_of::<Slot>(), 8);
    check(
        include_str!("../../../examples/widths.tyl"),
        Ok(Value::Bool(true)),
    );
    check(
        "fn main()->u64{return 18446744073709551615u64;}",
        Ok(Value::U64(u64::MAX)),
    );
    check(
        "fn main()->u8{return Map<u32,u8>().put(7,255).get(7);}",
        Ok(Value::U8(255)),
    );
    check(
        "fn main()->i32{return Array<i32>(2,3,-7).iter().sum();}",
        Ok(Value::I32(-2)),
    );
    check(
        "fn main()->f32{return (16777216f32+1f32)-16777216f32;}",
        Ok(Value::F32(0.0)),
    );
    check(
        "fn main()->i8{return match -128i8 {-128=>-128,_=>0};}",
        Ok(Value::I8(-128)),
    );
    check(
        "fn main()->u32{return (1u32..=5u32).sum();}",
        Ok(Value::U32(15)),
    );
    check(
        "fn main()->type{return type_of(42u16);}",
        Ok(Value::Type(Type::U16)),
    );
    check("fn main()->i16{return -32768;}", Ok(Value::I16(i16::MIN)));
}
#[test]
fn arithmetic_traps() {
    for (ty, expr) in [
        ("u8", "255u8+1u8"),
        ("u16", "0u16-1u16"),
        ("u32", "65536u32*65536u32"),
        ("i32", "-2147483648i32 / -1i32"),
        ("i8", "-(-128i8)"),
        ("u64", "18446744073709551615u64+1u64"),
        ("i16", "i16(32768)"),
        ("u8", "u8(-1)"),
        ("i64", "i64(18446744073709551615u64)"),
        ("u32", "u32(1f32/0f32)"),
    ] {
        check(
            &format!("fn main()->{ty}{{return {expr};}}"),
            Err(Trap::Overflow),
        );
    }
    check("fn main()->u8{return 42u8/0u8;}", Err(Trap::DivisionByZero));
}

const INTS: [Type; 8] = [
    Type::I8,
    Type::I16,
    Type::I32,
    Type::I64,
    Type::U8,
    Type::U16,
    Type::U32,
    Type::U64,
];

#[test]
fn host_arithmetic() {
    use std::fmt::Write;
    let mut src = String::new();
    let ops = [
        ("add", "+"),
        ("sub", "-"),
        ("mul", "*"),
        ("div", "/"),
        ("lt", "<"),
        ("eq", "=="),
    ];
    for ty in INTS {
        let t = ty.name();
        for (name, symbol) in ops {
            let result = if matches!(symbol, "<" | "==") {
                "bool"
            } else {
                t
            };
            writeln!(
                src,
                "fn {name}_{t}(a:{t},b:{t})->{result}{{return a{symbol}b;}}"
            )
            .unwrap();
        }
    }
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let p = Program::compile(&m, 32, 2).unwrap();
    let mut w = p.instantiate(Runtime::default()).unwrap();
    for ty in INTS {
        let (lo, hi) = ty.integer_bounds().unwrap();
        let values = [lo, lo + 1, -1, 0, 1, 2, hi / 2 + 1, hi - 1, hi];
        for a in values {
            for b in values {
                let (Some(x), Some(y)) = (ty.integer(a), ty.integer(b)) else {
                    continue;
                };
                for (name, _) in ops {
                    let f = format!("{name}_{}", ty.name());
                    let result =
                        |v: Option<i128>| v.and_then(|n| ty.integer(n)).ok_or(Trap::Overflow);
                    let expected = match name {
                        "add" => result(a.checked_add(b)),
                        "sub" => result(a.checked_sub(b)),
                        "mul" => result(a.checked_mul(b)),
                        "div" if b == 0 => Err(Trap::DivisionByZero),
                        "div" => result(a.checked_div(b)),
                        "lt" => Ok(Value::Bool(a < b)),
                        _ => Ok(Value::Bool(a == b)),
                    };
                    let actual = vm.call(&f, &[x, y], 10);
                    assert_eq!(actual, w.call(&f, &[x, y], 10), "{f} {a} {b}");
                    assert_eq!(actual.map_err(|e| e.trap), expected, "{f} {a} {b}");
                }
            }
        }
    }
    for args in [
        [Value::I64(0), Value::I32(1)],
        [Value::U32(1), Value::U32(1)],
    ] {
        assert_eq!(
            vm.call("add_i32", &args, 10).unwrap_err().trap,
            Trap::SignatureMismatch
        );
        assert_eq!(
            w.call("add_i32", &args, 10).unwrap_err().trap,
            Trap::SignatureMismatch
        );
    }
}

#[test]
fn conversions_and_float_bits() {
    use std::fmt::Write;
    let types = INTS.into_iter().chain([Type::F32, Type::F64]);
    let mut src = String::new();
    let mut cases = Vec::new();
    for from in types.clone() {
        let values = if let Some((lo, hi)) = from.integer_bounds() {
            [lo, lo + 1, -1, 0, 1, hi / 2 + 1, hi - 1, hi]
                .into_iter()
                .filter_map(|n| from.integer(n))
                .collect::<Vec<_>>()
        } else {
            [
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                -0.0,
                -0.9,
                -1.1,
                255.9,
                256.0,
                -9_223_372_036_854_775_808.0,
                18_446_744_073_709_551_616.0,
                1e50,
            ]
            .into_iter()
            .map(|n| {
                if from == Type::F32 {
                    Value::F32(n as f32)
                } else {
                    Value::F64(n)
                }
            })
            .collect()
        };
        for to in types.clone().filter(|&t| t != from) {
            let (a, b) = (from.name(), to.name());
            let f = format!("cast_{a}_{b}");
            writeln!(src, "fn {f}(x:{a})->{b}{{return {b}(x);}}").unwrap();
            for &x in &values {
                cases.push((f.clone(), x, to));
            }
        }
    }
    src.push_str("fn id(x:f32)->f32{return x;} fn neg(x:f32)->f32{return -x;} fn add(x:f32)->f32{return x+1.0;}");
    let m = compile(src.as_bytes()).unwrap();
    let mut slots = [Slot::default(); 32];
    let mut frames = [Frame::default(); 2];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    let p = Program::compile(&m, 32, 2).unwrap();
    let mut w = p.instantiate(Runtime::default()).unwrap();
    let mut run = |f: &str, x: Value, to: Type| {
        let bits = |v: Value| {
            assert_eq!(v.ty(), to);
            v.number_bits().unwrap()
        };
        let actual = vm.call(f, &[x], 10).map(bits);
        assert_eq!(actual, w.call(f, &[x], 10).map(bits), "{f} {x:?}");
        actual.map_err(|e| e.trap)
    };
    for (f, x, to) in cases {
        let actual = run(&f, x, to);
        if let Some(n) = x.as_integer().filter(|_| to.is_integer()) {
            assert_eq!(
                actual,
                to.integer(n)
                    .map(|v| v.number_bits().unwrap())
                    .ok_or(Trap::Overflow)
            );
        }
    }
    for bits in [
        0x7fa12345, 0xffc01234, 0x80000000, 0, 1, 0x7f800000, 0x4b800000,
    ] {
        let x = f32::from_bits(bits);
        let value = Value::F32(x);
        assert_eq!(run("id", value, Type::F32), Ok(bits.into()));
        assert_eq!(run("neg", value, Type::F32), Ok((bits ^ 0x80000000).into()));
        let sum = if x.is_nan() { f32::NAN } else { x + 1.0 };
        assert_eq!(run("add", value, Type::F32), Ok(sum.to_bits().into()));
    }
}
#[test]
fn context_and_static_errors() {
    for expr in [
        "-1u8",
        "256u8",
        "128i8",
        "-129i8",
        "18446744073709551616u64",
        "1.2u8",
        "1.0e40f32",
        "1f16",
        "1i32+2u32",
        "-u8(1)",
        "16777217f32",
        "1f32+1f64",
    ] {
        let src = format!("fn main()->type{{return type_of({expr});}}");
        assert!(compile(src.as_bytes()).is_err(), "{src}");
    }
    check(
        "#[pure] fn select(t:type)->type{return t;} type Width=select(f32); #[pure] fn plus(x:Width)->Width{return x+1.0;} fn main()->Width{return plus(16777216.0);}",
        Ok(Value::F32(16777216.0)),
    );
    check(
        "fn main()->u8{return (255u8..=255u8).sum();}",
        Ok(Value::U8(255)),
    );
    check(
        "fn main()->u8{return (254u8..=255u8).sum();}",
        Err(Trap::Overflow),
    );
    check(
        "fn main()->u8{let n:u8=255;return 1+n;}",
        Err(Trap::Overflow),
    );
    check(
        "fn first<T>(a:T,b:T)->T{return a;} fn main()->type{return type_of(first(1,2u32));}",
        Ok(Value::Type(Type::U32)),
    );
    check(
        r#"fn main()->u8{return match json::decode(u8,"256"){Result<u8,str>::Ok(n)=>n, Result<u8,str>::Err(_)=>1};}"#,
        Ok(Value::U8(1)),
    );
}

#[test]
fn optimized_loops_preserve_every_fuel_boundary() {
    for (t, body, want) in [
        ("i32", "if i<4{a=a+i;}else{a=a-i;}", Ok(Value::I32(-16))),
        ("u32", "if i<4{a=a+i;}else{a=a-i;}", Err(Trap::Overflow)),
        ("i8", "a=a*3+i;", Err(Trap::Overflow)),
        ("u8", "a=a+40;", Err(Trap::Overflow)),
        ("f32", "a=a*0.5+i;", Ok(Value::F32(12.015625))),
        ("f64", "a=a*0.5+i;", Ok(Value::F64(12.015625))),
        ("i16", "if i<5{a=a+i*i;}", Ok(Value::I16(30))),
        ("u64", "a=a+step;", Ok(Value::U64(8))),
    ] {
        let src = format!(
            "fn main()->{t}{{let mut i=0{t};let mut a=0{t};let step=1{t};while i<8{t}{{{body}i=i+step;}}return a;}}"
        );
        let m = compile(src.as_bytes()).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let p = Program::compile(&m, 64, 2).unwrap();
        let mut w = p.instantiate(Runtime::default()).unwrap();
        let mut slots = [Slot::default(); 64];
        let mut frames = [Frame::default(); 2];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        for fuel in 0..=160 {
            let got = vm.call("main", &[], fuel);
            assert_eq!(got, w.call("main", &[], fuel), "{src} {fuel}");
            if fuel == 160 {
                assert_eq!(got.map_err(|e| e.trap), want, "{src}");
            }
        }
    }
}
#[test]
fn arrays_escape_bounds_and_snapshot() {
    check(
        "fn main()->u8{let mut x=3u8;let a=Array<u8>(x,9);x=8;return a.get(0);}",
        Ok(Value::U8(3)),
    );
    check(
        "fn main()->i64{return Array<i64>(1,2).get(2);}",
        Err(Trap::Bounds),
    );
    check(
        "fn main()->i64{let a=Array<i64>(1/0,3);return a.get(1);}",
        Err(Trap::DivisionByZero),
    );
    check(
        "fn main()->i64{let a=Array<i64>(1,2,3);return a.len()+a.get(1);}",
        Ok(Value::I64(5)),
    );
    check(
        "fn main()->i32{let a=Array<i32>(4,5,6,7,8);return a.iter().sum();}",
        Ok(Value::I32(30)),
    );
}

#[test]
fn fused_calls_and_dynamic_indices_replay_traps() {
    let src = br#"
        fn recurse(i:i64)->i64{
            if i<2{return i;}
            return recurse(i-1)+recurse(i-2);
        }
        fn array(i:i64)->i64{
            let a=Array<i64>(i,20,30,40,50,60);
            return a.get(i);
        }
        fn shift(i:i64)->i64{return i-1;}
    "#;
    let m = compile(src).unwrap();
    let depth = 10;
    let size = m.frame_size(0).unwrap();
    for (count, cap) in [
        (depth, 128),
        (2, 128),
        (depth, 2 * size),
        (depth, 2 * size - 1),
    ] {
        let p = Program::compile(&m, cap, count).unwrap();
        let mut w = p.instantiate(Runtime::default()).unwrap();
        let mut slots = vec![Slot::default(); cap];
        let mut frames = vec![Frame::default(); count];
        let mut vm = Vm::new(&m, &mut slots, &mut frames);
        for (f, x, limit) in [
            ("recurse", 6, 250),
            ("recurse", 2, 24),
            ("array", 5, 18),
            ("array", 6, 18),
            ("array", -1, 18),
            ("shift", i64::MIN, 5),
        ] {
            for fuel in 0..=limit {
                let args = [Value::I64(x)];
                let a = vm.call(f, &args, fuel);
                let b = w.call(f, &args, fuel);
                assert_eq!(a, b, "{count} {cap} {f} {x} {fuel}");
                vm.runtime.collect(&[]);
                w.runtime().collect(&[]);
            }
        }
    }
}

#[test]
fn byte_elements_are_unsigned_octets() {
    check(r#"fn main()->u8{"🦀".bytes().get(0)}"#, Ok(Value::U8(240)));
    check(r#"fn main()->u8{b"ab".get(-1)}"#, Err(Trap::Bounds));
    check(r#"fn main()->u8{b"ab".get(2)}"#, Err(Trap::Bounds));
    check(r#"fn main()->u8{b"abc".iter().sum()}"#, Err(Trap::Overflow));
    check(
        r#"fn main()->i64{b"abc".iter().map(|x|i64(x)).sum()}"#,
        Ok(Value::I64(294)),
    );
    check(
        r#"fn main()->u8{const FIRST=b"A".get(0); FIRST}"#,
        Ok(Value::U8(65)),
    );
    for source in [
        r#"fn f(b:bytes)->i64{b.get(0)}"#,
        r#"fn f(b:bytes)->u8{b.get(0u8)}"#,
    ] {
        assert!(compile(source.as_bytes()).is_err(), "{source}");
    }
}

#[test]
fn arithmetic_and_short_circuit_across_backends() {
    check(
        "fn main()->bool{1 >= 1 && 3 > 2 && 1 <= 2 || 1/0==1}",
        Ok(Value::Bool(true)),
    );
    check(
        "fn main()->bool{let n=0.0/0.0; n<=0.0 || n>=0.0}",
        Ok(Value::Bool(false)),
    );
    check(
        "fn main()->i8{let mut n=-128i8; n>>=2; n|=3; n}",
        Ok(Value::I8(-29)),
    );
    check("fn main()->u8{let mut n=128u8;n<<=1;n}", Ok(Value::U8(0)));
    check(
        "fn main()->u64{~0u64 ^ (1u64 << 63)}",
        Ok(Value::U64(i64::MAX as u64)),
    );
    check("fn main()->i64{-1 >> -1}", Err(Trap::Bounds));
    check("fn main()->i8{-128i8 % -1i8}", Err(Trap::Overflow));
    check("fn main()->u32{7u32%0}", Err(Trap::DivisionByZero));
    check(
        r#"fn main()->i64{let a=Array<i64>(42);a.first().unwrap_or(0)}"#,
        Ok(Value::I64(42)),
    );
    check(
        r#"fn main()->bool{b"".last().is_none() && "  ".trim_end().is_empty()}"#,
        Ok(Value::Bool(true)),
    );
}
