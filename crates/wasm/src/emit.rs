//! Lower verified instruction blocks to Wasm functions. Addresses are byte
//! offsets into a bounded, private linear memory. There is no Wasm file loader.
use super::*;
use std::{collections::BTreeSet, fmt::Write};

pub fn emit(
    m: &VerifiedModule,
    capacity: usize,
    depth: usize,
    ts: &[Type],
) -> Result<Vec<u8>, String> {
    if capacity > 16_777_216 || depth > 512 {
        return Err("Wasm workspace limit".into());
    }
    let pages = (capacity * 8).div_ceil(65536).max(1);
    let mut w = format!(
        r#"(module
 (import "tyle" "fail" (func $fail (param i32 i32 i32)))
 (import "tyle" "runtime" (func $runtime (param i32 i32 i32 i64)(result i64)))
 (memory (export "memory") {pages} {pages})
 (func $canonical32 (param f32)(result f32) f32.const nan local.get 0 local.get 0 local.get 0 f32.ne select)
 (func $canonical (param f64)(result f64) f64.const nan local.get 0 local.get 0 local.get 0 f64.ne select)
 (global $return_pc (export "return_pc") (mut i32) (i32.const 0))
 (global $fuel (export "fuel") (mut i64) (i64.const 0))
 "#
    );
    for (id, f) in m.functions().iter().enumerate() {
        let size = m.frame_size(id).unwrap() * 8;
        let layout = offsets(m, id);
        let addr = |r: Reg| format!("(i32.add (local.get $base) (i32.const {}))", layout[r]);
        let load = |r: Reg| format!("(i64.load {})", addr(r));
        let width = |r: Reg| m.registry().width(f.regs[r]);
        let type_num = |t| ts.iter().position(|v| *v == t).unwrap();
        let mut targets = BTreeSet::from([0]);
        for ins in &f.code {
            if let Op::Jump(p) | Op::JumpIfFalse(_, p) = ins.op {
                targets.insert(p);
            }
        }
        if targets.len() > 4096 {
            return Err("too many Wasm blocks".into());
        }
        writeln!(
            w,
            r#"(func $fn{id} (export "fn{id}") (param $base i32)(param $depth i32)(result i32)
 (local $pc i32)(local $a i64)(local $b i64)(local $v i64)(local $next i32)
 loop $dispatch"#
        )
        .unwrap();
        for p in targets.iter().rev() {
            writeln!(w, "block $L{p}").unwrap()
        }
        w.push_str("local.get $pc br_table ");
        for p in &targets {
            write!(w, "$L{p} ").unwrap()
        }
        w.push_str("$L0\n");
        for (pc, i) in f.code.iter().enumerate() {
            if targets.contains(&pc) {
                w.push_str("end\n")
            }
            let fail = |code| {
                format!("i32.const {code} i32.const {id} i32.const {pc} call $fail unreachable")
            };
            let charge = |n| {
                format!(
                    "global.get $fuel i64.const {n} i64.lt_u if {} end global.get $fuel i64.const {n} i64.sub global.set $fuel\n",
                    fail(1)
                )
            };
            let branch = |p| {
                format!(
                    "i32.const {} local.set $pc br $dispatch",
                    targets.iter().position(|v| *v == p).unwrap()
                )
            };
            let native = format!(
                "i32.const {id} i32.const {pc} local.get $base global.get $fuel call $runtime global.set $fuel"
            );
            let cost = match &i.op {
                Op::Yield(Some(d)) | Op::Pack(d, ..) | Op::Move(d, _) | Op::Return(d) => width(*d),
                Op::Native(d, _, args) => {
                    width(*d) + args.iter().map(|r| width(*r) - 1).sum::<usize>()
                }
                _ => 1,
            };
            w.push_str(&charge(cost));
            let store = |d, x: String| format!("(i64.store {} {x})", addr(d));
            let copy =
                |d: String, s: String, n| format!("(memory.copy {d} {s} (i32.const {}))", n * 8);
            use Op::*;
            let body = match i.op {
                Const(d, v) => store(
                    d,
                    format!(
                        "(i64.const {})",
                        match v {
                            Value::Bool(x) => i64::from(x),
                            Value::Type(t) => type_num(t) as i64,
                            value => value.number_bits().unwrap() as i64,
                        }
                    ),
                ),
                TypeOf(d, r) => store(d, format!("(i64.const {})", type_num(f.regs[r]))),
                Move(d, r) => copy(addr(d), addr(r), width(d)),
                Jump(p) => branch(p),
                JumpIfFalse(r, p) => format!("{} i64.eqz if {} end", load(r), branch(p)),
                Convert(d, r) => {
                    let (checks, result) = convert(f.regs[r], f.regs[d], load(r), &fail(2));
                    format!("{checks} {}", store(d, result))
                }
                Neg(d, r) if f.regs[r] == Type::F32 => {
                    store(d, format!("(i64.xor {} (i64.const 2147483648))", load(r)))
                }
                Neg(d, r) if f.regs[r] == Type::F64 => store(
                    d,
                    format!("(i64.xor {} (i64.const -9223372036854775808))", load(r)),
                ),
                Binary(d, b, l, r) if matches!(f.regs[l], Type::F32 | Type::F64) => {
                    let op = match b {
                        Bin::Add => "add",
                        Bin::Sub => "sub",
                        Bin::Mul => "mul",
                        Bin::Div => "div",
                        Bin::Lt => "lt",
                        Bin::Eq => "eq",
                        Bin::Ne => "ne",
                    };
                    let ty = f.regs[l];
                    let expr = format!(
                        "({}.{op} {} {})",
                        ty.name(),
                        float_load(ty, &load(l)),
                        float_load(ty, &load(r))
                    );
                    if matches!(b, Bin::Lt | Bin::Eq | Bin::Ne) {
                        store(d, format!("(i64.extend_i32_u {expr})"))
                    } else {
                        store(d, float_bits(ty, &expr))
                    }
                }
                Neg(d, r) => {
                    let min = f.regs[r].integer_bounds().unwrap().0;
                    format!(
                        "{} i64.const {min} i64.eq if {} end {}",
                        load(r),
                        fail(2),
                        store(d, format!("(i64.sub (i64.const 0) {})", load(r)))
                    )
                }
                Binary(_, _, l, _) if matches!(f.regs[l], Type::Str | Type::Bytes) => native,
                Binary(d, op, l, r) => {
                    let ty = f.regs[l];
                    let unsigned = ty.is_integer() && !ty.can_negate();
                    let check = match op {
                        Bin::Add => {
                            "local.get $a local.get $v i64.xor local.get $b local.get $v i64.xor i64.and i64.const 0 i64.lt_s"
                        }
                        Bin::Sub => {
                            "local.get $a local.get $b i64.xor local.get $a local.get $v i64.xor i64.and i64.const 0 i64.lt_s"
                        }
                        Bin::Mul => {
                            "local.get $b i64.eqz if (result i32) i32.const 0 else local.get $v i64.const -9223372036854775808 i64.eq local.get $b i64.const -1 i64.eq i32.and if (result i32) i32.const 1 else local.get $v local.get $b i64.div_s local.get $a i64.ne end end"
                        }
                        _ => "i32.const 0",
                    };
                    let check=match (ty,op) {
                        (Type::U64,Bin::Add)=>"local.get $v local.get $a i64.lt_u".into(),
                        (Type::U64,Bin::Sub)=>"local.get $a local.get $b i64.lt_u".into(),
                        (Type::U64,Bin::Mul)=>"local.get $b i64.eqz if (result i32) i32.const 0 else local.get $v local.get $b i64.div_u local.get $a i64.ne end".into(),
                        (_,Bin::Add|Bin::Sub|Bin::Mul|Bin::Div) if !matches!(ty,Type::I64|Type::U64)=>{
                            let (min,max)=ty.integer_bounds().unwrap();
                            if unsigned {format!("local.get $v i64.const {max} i64.gt_u")}
                            else {format!("local.get $v i64.const {min} i64.lt_s local.get $v i64.const {max} i64.gt_s i32.or")}
                        }
                        _=>String::from(check)
                    };
                    let opstr = match op {
                        Bin::Add => "add",
                        Bin::Sub => "sub",
                        Bin::Mul => "mul",
                        Bin::Div if unsigned => "div_u",
                        Bin::Div => "div_s",
                        Bin::Eq => "eq",
                        Bin::Ne => "ne",
                        Bin::Lt if unsigned => "lt_u",
                        Bin::Lt => "lt_s",
                    };
                    let mut b = format!("{} local.set $a {} local.set $b ", load(l), load(r));
                    if matches!(op, Bin::Div) {
                        write!(b, "local.get $b i64.eqz if {} end ", fail(3)).unwrap();
                        if ty == Type::I64 {
                            write!(b,"local.get $a i64.const -9223372036854775808 i64.eq local.get $b i64.const -1 i64.eq i32.and if {} end ",fail(2)).unwrap()
                        }
                    }
                    let widen = if matches!(op, Bin::Eq | Bin::Ne | Bin::Lt) {
                        "i64.extend_i32_u"
                    } else {
                        ""
                    };
                    format!(
                        "{b} local.get $a local.get $b i64.{opstr} {widen} local.set $v {check} if {} end {}",
                        fail(2),
                        store(d, "(local.get $v)".into())
                    )
                }
                SetField(d, k, v) => {
                    let off = m.registry().field(f.regs[d], 0, k).unwrap().0 * 8;
                    format!(
                        "{} {}",
                        charge(width(v) - 1),
                        copy(
                            format!("(i32.add {} (i32.const {off}))", addr(d)),
                            addr(v),
                            width(v)
                        )
                    )
                }
                Pack(d, tag, ref regs) => {
                    let mut b = format!(
                        "(memory.fill {} (i32.const 0) (i32.const {})) {}",
                        addr(d),
                        width(d) * 8,
                        store(d, format!("(i64.const {tag})"))
                    );
                    let mut k = 8;
                    for &r in regs {
                        b.push_str(&copy(
                            format!("(i32.add {} (i32.const {k}))", addr(d)),
                            addr(r),
                            width(r),
                        ));
                        k += width(r) * 8
                    }
                    b
                }
                Is(d, r, tag) => store(
                    d,
                    format!("(i64.extend_i32_u (i64.eq {} (i64.const {tag})))", load(r)),
                ),
                Read(d, r, tag, k) => {
                    let off = m.registry().field(f.regs[r], tag, k).unwrap().0 * 8;
                    format!(
                        "{} i64.const {tag} i64.ne if {} end {} {}",
                        load(r),
                        fail(4),
                        charge(width(d) - 1),
                        copy(
                            addr(d),
                            format!("(i32.add {} (i32.const {off}))", addr(r)),
                            width(d)
                        )
                    )
                }
                InvalidVariant => fail(4),
                Native(
                    _,
                    tyle_vm::Native::Start(..)
                    | tyle_vm::Native::Cancel
                    | tyle_vm::Native::TryWait(_)
                    | tyle_vm::Native::CancelTask
                    | tyle_vm::Native::ScopeBegin
                    | tyle_vm::Native::ScopeEnd
                    | tyle_vm::Native::Wait(_)
                    | tyle_vm::Native::Suspend(..),
                    _,
                ) => {
                    return Err("suspending imports require the register VM".into());
                }
                Native(_, tyle_vm::Native::Channel(_) | tyle_vm::Native::ChannelClose, _) => {
                    return Err("channels require the register VM".into());
                }
                Native(..) => native,
                Call(d, c, ref args) => {
                    let need = m.frame_size(c).unwrap() * 8;
                    let mut b = format!(
                        "local.get $depth i32.const {depth} i32.ge_u if {} end local.get $base i32.const {size} i32.add local.tee $next i32.const {need} i32.add i32.const {} i32.gt_u if {} end ",
                        fail(5),
                        capacity * 8,
                        fail(6)
                    );
                    let dst = offsets(m, c);
                    for (j, &r) in args.iter().enumerate() {
                        b.push_str(&charge(width(r) - 1));
                        b.push_str(&copy(
                            format!("(i32.add (local.get $next) (i32.const {}))", dst[j]),
                            addr(r),
                            width(r),
                        ))
                    }
                    b.push_str(&copy(addr(d),format!("(call $fn{c} (local.get $next) (i32.add (local.get $depth) (i32.const 1)))"),width(d)));
                    b
                }
                // Synchronous calls immediately resume without exporting payloads.
                Select(..) | Spawn(..) | Fork(..) | Exchange(..) => {
                    return Err("task scheduling requires the register VM".into());
                }
                Yield(_) => String::new(),
                Return(r) if m.registry().inline(f.result) => {
                    format!("i32.const {pc} global.set $return_pc {} return", addr(r))
                }
                Return(r) => format!("{} return", addr(r)),
            };
            writeln!(w, "{body}").unwrap();
            if w.len() > 64 << 20 {
                return Err("Wasm output limit".into());
            }
        }
        w.push_str("unreachable end unreachable)\n");
    }
    w.push(')');
    wat::parse_str(&w).map_err(|e| e.to_string())
}

fn float_load(t: Type, x: &str) -> String {
    if t == Type::F32 {
        format!("(f32.reinterpret_i32 (i32.wrap_i64 {x}))")
    } else {
        format!("(f64.reinterpret_i64 {x})")
    }
}
fn float_bits(t: Type, x: &str) -> String {
    if t == Type::F32 {
        format!("(i64.extend_i32_u (i32.reinterpret_f32 (call $canonical32 {x})))")
    } else {
        format!("(i64.reinterpret_f64 (call $canonical {x}))")
    }
}

// Every integer slot is already extended to 64 bits. Test only the bounds
// that can be crossed, using the source signedness for integer comparisons.
fn convert(src: Type, dst: Type, x: String, overflow: &str) -> (String, String) {
    let mut checks = String::new();
    let sign = |t: Type| if t.can_negate() { "s" } else { "u" };
    if let Some((lo, hi)) = dst.integer_bounds() {
        if let Some((min, max)) = src.integer_bounds() {
            if min < lo {
                write!(checks, "{x} i64.const {lo} i64.lt_s if {overflow} end ").unwrap();
            }
            if max > hi {
                write!(
                    checks,
                    "{x} i64.const {hi} i64.gt_{} if {overflow} end ",
                    sign(src)
                )
                .unwrap();
            }
            return (checks, x);
        }
        let mut v = float_load(src, &x);
        if src == Type::F32 {
            v = format!("(f64.promote_f32 {v})");
        }
        // Check the truncated value. Both endpoints of [lo, hi+1) are exact.
        let n = format!("(f64.trunc {v})");
        write!(
            checks,
            "{n} f64.const {lo} f64.ge {n} f64.const {} f64.lt i32.and i32.eqz if {overflow} end",
            hi + 1
        )
        .unwrap();
        return (checks, format!("(i64.trunc_f64_{} {n})", sign(dst)));
    }
    let v = match src {
        Type::F64 => format!("(f32.demote_f64 {})", float_load(src, &x)),
        Type::F32 => format!("(f64.promote_f32 {})", float_load(src, &x)),
        _ => format!("({}.convert_i64_{} {x})", dst.name(), sign(src)),
    };
    (checks, float_bits(dst, &v))
}
