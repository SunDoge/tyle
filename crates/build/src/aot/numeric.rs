use super::*;

const OVERFLOW: &str = "ty_fail(s,\"T007 Overflow\");";
pub(super) fn integer(t: Type) -> String {
    let (min, max) = t.integer_bounds().unwrap();
    format!(
        "{}int{}_t",
        if min == 0 { "u" } else { "" },
        (max - min).count_ones()
    )
}
pub(super) fn value(t: Type, r: Reg) -> String {
    read(t, &format!("r[{r}]"))
}
pub(super) fn read(t: Type, value: &str) -> String {
    match t {
        Type::F32 => format!("ty_f32({value})"),
        Type::F64 => format!("ty_f64({value})"),
        _ => format!("(({}){value}.bits)", integer(t)),
    }
}
pub(super) fn wrap(t: Type, expr: String) -> String {
    match t {
        Type::F32 => format!("ty_single((float)({expr}))"),
        Type::F64 => format!("ty_float((double)({expr}))"),
        _ => format!("ty_num((uint64_t)({})({expr}))", integer(t)),
    }
}
fn guard_div(t: Type, x: &str, y: &str) -> String {
    let mut code = format!("if(!{y})ty_fail(s,\"T006 DivisionByZero\");");
    if t.integer_bounds().unwrap().0 < 0 {
        write!(code, "if({x}==INT{}_MIN && {y}==-1){OVERFLOW}", width(t)).unwrap();
    }
    code
}
pub(super) fn width(t: Type) -> u32 {
    let (a, b) = t.integer_bounds().unwrap();
    (b - a).count_ones()
}
pub(super) fn binary(t: Type, d: Reg, op: Bin, l: Reg, r: Reg) -> String {
    use Bin::*;
    if !t.is_numeric() {
        return format!(
            "r[{d}]=ty_num({}ty_equal(&r[{l}],&r[{r}]));",
            if op == Ne { "!" } else { "" }
        );
    }
    let (x, y) = (value(t, l), value(t, r));
    let operator = match op {
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Eq => "==",
        Ne => "!=",
        Lt => "<",
    };
    let expr = format!("{x}{operator}{y}");
    if matches!(op, Eq | Ne | Lt) {
        return format!("r[{d}]=ty_num({expr});");
    }
    if !t.is_integer() {
        return format!("r[{d}]={};", wrap(t, expr));
    }
    let builtin = match op {
        Add => "add",
        Sub => "sub",
        Mul => "mul",
        Div => return format!("{}r[{d}]={};", guard_div(t, &x, &y), wrap(t, expr)),
        _ => unreachable!(),
    };
    format!(
        "{} z;if(__builtin_{builtin}_overflow({x},{y},&z)){OVERFLOW}r[{d}]=ty_num((uint64_t)z);",
        integer(t)
    )
}
pub(super) fn negate(t: Type, d: Reg, a: Reg) -> String {
    let x = value(t, a);
    if t.is_integer() {
        format!(
            "{} z;if(__builtin_sub_overflow(0,{x},&z)){OVERFLOW}r[{d}]=ty_num((uint64_t)z);",
            integer(t)
        )
    } else {
        format!("r[{d}]={};", wrap(t, format!("-{x}")))
    }
}
pub(super) fn convert(from: Type, to: Type, d: Reg, a: Reg) -> String {
    let x = value(from, a);
    if !to.is_integer() {
        return format!("r[{d}]={};", wrap(to, x));
    }
    if from.is_integer() {
        return format!(
            "{} z;if(__builtin_add_overflow({x},0,&z)){OVERFLOW}r[{d}]=ty_num((uint64_t)z);",
            integer(to)
        );
    }
    // Test exact powers of two before converting to avoid C float-cast UB.
    let (low, high) = to.integer_bounds().unwrap();
    format!(
        "double z=trunc({x});if(!(z>={low}.0 && z<{}.0)){OVERFLOW}r[{d}]={};",
        high + 1,
        wrap(to, "z".into())
    )
}
pub(super) fn library(
    t: Type,
    op: &Library,
    a: &[Reg],
    code: &mut String,
) -> Result<String, String> {
    use Library::*;
    if !t.is_numeric() {
        return Err(format!("unsupported C operation {op:?}"));
    }
    let x = value(t, a[0]);
    let y = || value(t, a[1]);
    let expr = match op {
        Math(m) => math(t, *m, a, code),
        LessEqual => return Ok(format!("ty_num({x}<={})", y())),
        Rem => {
            code.push_str(&guard_div(t, &x, &y()));
            format!("{x}%{}", y())
        }
        BitAnd => format!("{x}&{}", y()),
        BitOr => format!("{x}|{}", y()),
        BitXor => format!("{x}^{}", y()),
        BitNot => format!("~{x}"),
        Shl | Shr => {
            write!(
                code,
                "if(r[{}].bits>={})ty_fail(s,\"T012 Bounds\");",
                a[1],
                width(t)
            )
            .unwrap();
            if matches!(op, Shl) {
                format!("r[{}].bits<<{}", a[0], y())
            } else {
                format!("{x}>>{}", y())
            }
        }
        _ => return Err(format!("unsupported C operation {op:?}")),
    };
    Ok(wrap(t, expr))
}

fn math(t: Type, op: tyle_ir::Math, args: &[Reg], code: &mut String) -> String {
    use tyle_ir::Math::*;
    let x = value(t, args[0]);
    let y = || value(t, args[1]);
    let float = matches!(t, Type::F32 | Type::F64);
    let suffix = if t == Type::F32 { "f" } else { "" };
    match op {
        Abs if !float => {
            if t.integer_bounds().unwrap().0 == 0 {
                return x;
            }
            write!(code, "if({x}==INT{}_MIN){OVERFLOW}", width(t)).unwrap();
            format!("({x}<0?-{x}:{x})")
        }
        Min | Max if !float => {
            let cmp = if matches!(op, Min) { "<" } else { ">" };
            format!("({x}{cmp}{0}?{x}:{0})", y())
        }
        Clamp => {
            let lo = y();
            let hi = value(t, args[2]);
            write!(code, "if(!({lo}<={hi}))ty_fail(s,\"T012 Bounds\");").unwrap();
            format!("({x}<{lo}?{lo}:({x}>{hi}?{hi}:{x}))")
        }
        Min | Max | Pow => {
            let name = match op {
                Min => "fmin",
                Max => "fmax",
                _ => "pow",
            };
            format!("{name}{suffix}({x},{})", y())
        }
        _ => {
            let name = match op {
                Abs => "fabs",
                Sqrt => "sqrt",
                Sin => "sin",
                Cos => "cos",
                Floor => "floor",
                Ceil => "ceil",
                Round => "round",
                Trunc => "trunc",
                _ => unreachable!(),
            };
            format!("{name}{suffix}({x})")
        }
    }
}
