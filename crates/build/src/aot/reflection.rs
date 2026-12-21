//! Reflection is read-only. Bake the VM's public text format into the module
//! once, and use the runtime type index to choose the requested description.
use super::*;
use serde::Serialize;

#[derive(Serialize)]
struct Field<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    ty: &'a str,
}
#[derive(Serialize)]
struct Case<'a> {
    fields: Vec<Field<'a>>,
    name: &'a str,
}
#[derive(Serialize)]
struct Method<'a> {
    name: &'a str,
    signature: &'a str,
    imported: bool,
    no_suspend: bool,
}

fn description<'a>(types: &'a Registry, t: Type, which: usize) -> Option<Vec<u8>> {
    let fields = |v: &'a Variant| {
        v.fields
            .iter()
            .map(|(name, ty)| Field {
                name: name.as_str(),
                ty: types.name(*ty),
            })
            .collect::<Vec<_>>()
    };
    match which {
        0 => {
            let d = types.descriptor(t)?;
            let items = if let Kind::Struct(v) = &d.kind {
                fields(v)
            } else {
                Vec::new()
            };
            Some(serde_json::to_vec(&items).unwrap())
        }
        1 => {
            let items = types
                .descriptor(t)?
                .variants()
                .iter()
                .map(|v| Case {
                    fields: fields(v),
                    name: &v.name,
                })
                .collect::<Vec<_>>();
            Some(serde_json::to_vec(&items).unwrap())
        }
        _ => {
            let items = types
                .methods(t)
                .map(|m| Method {
                    name: &m.name,
                    signature: &m.signature,
                    imported: m.imported,
                    no_suspend: m.no_suspend,
                })
                .collect::<Vec<_>>();
            Some(serde_json::to_vec(&items).unwrap())
        }
    }
}

pub(super) fn property(op: &Native) -> Option<usize> {
    match op {
        Native::Fields => Some(0),
        Native::Variants => Some(1),
        Native::Methods => Some(2),
        _ => None,
    }
}

pub(super) fn emit(out: &mut String, types: &Registry, functions: &[Function], used: &[bool]) {
    let mut requested = [false; 3];
    for (f, _) in functions.iter().zip(used).filter(|(_, u)| **u) {
        for ins in &f.code {
            if let Op::Native(_, op, _) = &ins.op
                && let Some(i) = property(op)
            {
                requested[i] = true;
            }
        }
    }
    if !requested.contains(&true) {
        return;
    }
    out.push_str("TY_API TyValue ty_reflect(TyIsolate *s,uint64_t type,unsigned kind){const char *p=NULL; switch(kind){\n");
    for (i, enabled) in requested.into_iter().enumerate() {
        if !enabled {
            continue;
        }
        writeln!(out, "case {i}: {{ static const char *const info[]={{").unwrap();
        for t in (0..).map_while(|id| types.decode_type(id)) {
            let s = description(types, t, i).map_or_else(|| "NULL".into(), |data| bytes(&data));
            writeln!(out, "{s},").unwrap();
        }
        out.push_str("};if(type<sizeof(info)/sizeof(info[0]))p=info[type];break;}\n");
    }
    out.push_str("}if(!p)ty_fail(s,\"T004 SignatureMismatch\");size_t n=strlen(p);ty_debit(s,n);return ty_text(s,(const uint8_t*)p,n);}\n");
}
