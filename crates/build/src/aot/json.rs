//! Only materialize schemas reachable from JSON instructions. The generated
//! table is indexed by the same type numbers as TypeOf and Narrow.
use super::*;
use std::collections::BTreeSet;

fn text(s: &str) -> String {
    format!("{{{}, {}}}", bytes(s.as_bytes()), s.len())
}

pub(super) fn emit(types: &Registry, functions: &[Function], used: &[bool]) -> String {
    let mut pending = Vec::new();
    for (f, _) in functions.iter().zip(used).filter(|(_, u)| **u) {
        for ins in &f.code {
            match &ins.op {
                Op::Native(_, Native::Decode(t, _), _) => pending.push(*t),
                Op::Native(_, Native::Encode(_), args) => pending.push(f.regs[args[0]]),
                _ => {}
            }
        }
    }
    if pending.is_empty() {
        return String::new();
    }
    let mut out = String::from(include_str!("json.h"));
    let mut seen = BTreeSet::new();
    let mut table = String::from("static const TyJsonType ty_schema[]={\n");
    while let Some(t) = pending.pop() {
        let id = Registry::encode_type(t);
        if !seen.insert(id) {
            continue;
        }
        write!(table, "[{id}]={{").unwrap();
        match t {
            Type::Str => table.push_str("J_STR"),
            Type::Bool => table.push_str("J_BOOL"),
            Type::F32 => table.push_str("J_F32"),
            Type::F64 => table.push_str("J_F64"),
            _ if t.is_integer() => {
                let (min, max) = t.integer_bounds().unwrap();
                let kind = if min == 0 { "J_UINT" } else { "J_INT" };
                write!(table, "{kind},.limit=UINT64_C({max})").unwrap();
            }
            Type::Named(_) => {
                let d = types.descriptor(t).unwrap();
                match &d.kind {
                    Kind::Array(e) | Kind::Map(Type::Str, e) => {
                        pending.push(*e);
                        let kind = if matches!(d.kind, Kind::Array(_)) {
                            "J_VEC"
                        } else {
                            "J_MAP"
                        };
                        write!(table, "{kind},.element={}", Registry::encode_type(*e)).unwrap();
                    }
                    Kind::Struct(_) | Kind::Enum(_) => {
                        let kind = if types.option_element(t).is_some() {
                            "J_OPTION"
                        } else if matches!(d.kind, Kind::Enum(_)) {
                            "J_ENUM"
                        } else {
                            "J_STRUCT"
                        };
                        let variants = d.variants();
                        write!(table, "{kind},.count={}", variants.len()).unwrap();
                        if !variants.is_empty() {
                            write!(table, ",.variants=ty_variants_{id}").unwrap();
                            emit_variants(types, t, variants, &mut pending, &mut out);
                        }
                    }
                    _ => table.push_str("J_UNSUPPORTED"),
                }
            }
            _ => table.push_str("J_UNSUPPORTED"),
        }
        table.push_str("},\n");
    }
    out.push_str(&table);
    out.push_str("};\n");
    out.push_str(include_str!("json.inc"));
    out
}

fn emit_variants(
    types: &Registry,
    owner: Type,
    variants: &[Variant],
    pending: &mut Vec<Type>,
    out: &mut String,
) {
    let id = Registry::encode_type(owner);
    let mut items = format!("static const TyJsonVariant ty_variants_{id}[]={{\n");
    for (tag, v) in variants.iter().enumerate() {
        let shape = match v.shape {
            Shape::Named => "J_NAMED",
            Shape::Unit => "J_UNIT",
            Shape::Tuple => "J_TUPLE",
        };
        write!(items, "{{{},{shape},{}", text(&v.name), v.fields.len()).unwrap();
        if !v.fields.is_empty() {
            write!(items, ",ty_fields_{id}_{tag}").unwrap();
            writeln!(out, "static const TyJsonField ty_fields_{id}_{tag}[]={{").unwrap();
            for (i, (name, field)) in v.fields.iter().enumerate() {
                pending.push(*field);
                write!(
                    out,
                    "{{{},{}",
                    text(types.wire_name(owner, i, name)),
                    Registry::encode_type(*field)
                )
                .unwrap();
                match types.json_rule(owner, i).and_then(|r| r.default.as_ref()) {
                    Some(JsonDefault::Text(s)) => write!(out, ",.text={}", text(s)).unwrap(),
                    Some(JsonDefault::Scalar(v)) => {
                        let n = if let Value::Bool(b) = v {
                            u64::from(*b)
                        } else {
                            v.number_bits().unwrap()
                        };
                        write!(out, ",.scalar=true,.bits=UINT64_C({n})").unwrap();
                    }
                    None => {}
                }
                out.push_str("},\n");
            }
            out.push_str("};\n");
        }
        items.push_str("},\n");
    }
    out.push_str(&items);
    out.push_str("};\n");
}
