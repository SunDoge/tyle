//! Generate one pair of conversions per concrete signature type. Only the
//! active variant crosses the ABI. Rust never depends on the heap layout.
use super::*;

#[derive(Default)]
pub(super) struct Codecs {
    pub definitions: String,
    pub(super) c_handles: std::collections::BTreeSet<String>,
    pub(super) external: BTreeMap<String, String>,
    pub handles: String,
    pub cells: std::collections::BTreeSet<u16>,
    pub cell_dispatch: String,
    pub functions: String,
    pub(super) names: BTreeMap<u16, String>,
    pub(super) callbacks: BTreeMap<u16, String>,
    pub(super) dispatchers: BTreeMap<usize, u16>,
    pub(super) roots: Vec<usize>,
    pub(super) callback_dispatch: String,
    declarations: BTreeMap<String, u16>,
    pending: Vec<(Type, usize, String)>,
    pending_callbacks: Vec<(Type, usize)>,
}

pub(super) fn id(t: Type) -> u16 {
    Registry::encode_type(t)
}

// Vec and ordered Map entries share the same slice encoder.
pub(super) fn slice_type(ty: &str) -> Option<String> {
    ty.strip_prefix("Vec<")?
        .strip_suffix('>')
        .map(|item| format!("[{item}]"))
}

impl Codecs {
    pub fn has_type_values(&self) -> bool {
        self.names.contains_key(&id(Type::Type))
    }
    pub fn ty(&mut self, types: &Registry, t: Type, owned: bool) -> Result<String, String> {
        let name = self.register(types, t, 0)?;
        // Publish the nominal name before following its fields. A collection
        // may refer back to a record, even when the collection is the root.
        while !self.pending.is_empty() || !self.pending_callbacks.is_empty() {
            if let Some((t, depth)) = self.pending_callbacks.pop() {
                let n = id(t);
                let (ty, enc, dec) =
                    self.callback(types, n, types.descriptor(t).unwrap(), depth)?;
                self.emit_codec(t, ty, enc, dec)?;
                continue;
            }
            let (record, depth, ident) = self.pending.pop().unwrap();
            let desc = types.descriptor(record).unwrap();
            let (ty, enc, dec) = self.record(types, record, depth, desc, Some(ident))?;
            self.emit_codec(record, ty, enc, dec)?;
        }
        Ok(match (owned, t) {
            (false, Type::Str | Type::Atom) => "&str".into(),
            (false, Type::Bytes) => "&[u8]".into(),
            _ => name,
        })
    }
    fn declaration(&mut self, d: &Descriptor, n: u16) -> Result<String, String> {
        // The IR contains concrete specializations, not the original generic
        // declaration. Never merge two types whose readable names coincide.
        let flat = d.name.replace(['<', ','], "__").replace(['>', ' '], "");
        let name = ident(&flat)?;
        if let Some(previous) = self.declarations.insert(name.clone(), n)
            && previous != n
        {
            return Err(format!("conflicting Rust type name {flat} for {}", d.name));
        }
        Ok(name)
    }

    pub(super) fn register(
        &mut self,
        types: &Registry,
        t: Type,
        depth: usize,
    ) -> Result<String, String> {
        if depth > 32 {
            return Err("Rust boundary nesting exceeds 32".into());
        }
        let n = id(t);
        if let Some(name) = self.names.get(&n) {
            return Ok(name.clone());
        }
        let bad = || format!("unsupported Rust boundary type {}", types.name(t));
        let (ty, encode, decode) = match t {
            Type::Str | Type::Atom | Type::Bytes => {
                let (ty, v, result) = if matches!(t, Type::Str | Type::Atom) {
                    (
                        "String",
                        "v.as_bytes()",
                        "std::str::from_utf8(v.bytes()?).map_err(|e|e.to_string())?.to_owned()",
                    )
                } else {
                    ("Vec<u8>", "v", "v.bytes()?.to_owned()")
                };
                (
                    ty.into(),
                    format!("Raw::view({v})"),
                    format!("b.take(0,v.len)?;{result}"),
                )
            }
            Type::Type => {
                // Keep construction inside the generated module. No raw type index
                // can enter C through the public Rust API.
                self.functions.push_str("static TYPE_NAMES:&[&str]=&[\n");
                for raw in 0..=u16::MAX {
                    let Some(ty) = types.decode_type(raw.into()) else {
                        break;
                    };
                    writeln!(self.functions, "{:?},", types.name(ty)).unwrap();
                }
                self.functions.push_str(r#"];
                #[derive(Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Hash)]
                pub struct TypeValue(u16);
                impl std::fmt::Debug for TypeValue {
                    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
                        f.write_str(self.name())
                    }
                }
                impl TypeValue {
                    pub fn name(self) -> &'static str { TYPE_NAMES[self.0 as usize] }
                    pub fn from_name(name:&str) -> Option<Self> {
                        let mut found=TYPE_NAMES.iter().enumerate().filter(|(_,x)| **x==name);
                        let (id,_)=found.next()?;
                        found.next().is_none().then_some(Self(id as u16))
                    }
                    fn decode(bits:u64) -> Result<Self,String> {
                        if bits >= TYPE_NAMES.len() as u64 {return Err("invalid type value".into());}
                        Ok(Self(bits as u16))
                    }
                }
                "#);
                (
                    "__tyle::TypeValue".into(),
                    encode(t, "(*v)"),
                    "TypeValue::decode(v.bits)?".into(),
                )
            }
            Type::Bool
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::F32
            | Type::F64 => (t.name().into(), encode(t, "(*v)"), decode_scalar(t)),
            Type::Named(_) if types.lookup("void") == Some(t) => {
                ("()".into(), "a.record(2,0,vec![])".into(), "()".into())
            }
            Type::Named(_) => {
                let d = types.descriptor(t).ok_or_else(bad)?;
                if matches!(d.kind, Kind::Closure { .. }) {
                    let ty = self.declare_callback(n, d)?;
                    self.pending_callbacks.push((t, depth));
                    return Ok(ty);
                } else if let Kind::MutRef(inner) = d.kind {
                    if !types.is_sendable(inner) {
                        return Err(format!(
                            "Rust Ref payload must be Sendable: {}",
                            types.name(inner)
                        ));
                    }
                    let item = self.register(types, inner, depth + 1)?;
                    self.cell_ops(types, n, inner);
                    self.handle(n, "std::rc::Rc", format!("std::cell::RefCell<{item}>"))
                } else if matches!(d.kind, Kind::Opaque) {
                    if self.c_handles.contains(&d.name) {
                        return Err(format!(
                            "C handle {} cannot cross the Rust boundary",
                            d.name
                        ));
                    }
                    let name = self.declaration(d, n)?;
                    let target = self
                        .external
                        .remove(&*d.name)
                        .unwrap_or_else(|| format!("crate::{name}"));
                    writeln!(
                        self.definitions,
                        "pub type {name}=std::sync::Arc<{target}>;"
                    )
                    .unwrap();
                    let (_, enc, dec) = self.handle(n, "std::sync::Arc", target);
                    (format!("types::{name}"), enc, dec)
                } else if let Kind::Map(k, val) = d.kind {
                    if k.integer_bounds().is_none()
                        && !matches!(
                            k,
                            Type::Str | Type::Atom | Type::Bool | Type::Bytes | Type::Type
                        )
                    {
                        return Err(bad());
                    }
                    let key = self.register(types, k, depth + 1)?;
                    let value = self.register(types, val, depth + 1)?;
                    let (ki, vi) = (id(k), id(val));
                    (
                        format!("Vec<({key},{value})>"),
                        format!(
                            r#"let n=v.len().saturating_mul(2);
                            b.take(n,0)?;
                            let mut seen=std::collections::BTreeSet::new();
                            let mut fields=Vec::with_capacity(n);
                            for (key,value) in v {{
                                if !seen.insert(key) {{return Err("duplicate map key".into());}}
                                fields.push(enc{ki}(key,a,b)?);
                                fields.push(enc{vi}(value,a,b)?);
                            }}
                            a.record(4,0,fields)"#
                        ),
                        format!(
                            r#"if v.kind!=4 || !v.len.is_multiple_of(2){{return Err("expected Map".into());}}
                            b.take(v.len,(v.len/2).saturating_mul(std::mem::size_of::<({key},{value})>()))?;
                            let mut out=Vec::with_capacity(v.len/2);
                            for i in (0..v.len).step_by(2) {{
                                out.push((dec{ki}(v.at(i)?,b)?,dec{vi}(v.at(i+1)?,b)?));
                            }}
                            out"#
                        ),
                    )
                } else if let Kind::Array(el) = d.kind {
                    let elem = self.register(types, el, depth + 1)?;
                    let i = id(el);
                    (
                        format!("Vec<{elem}>"),
                        format!(
                            "b.take(v.len(),0)?;let mut fields=Vec::with_capacity(v.len());for x in v{{fields.push(enc{i}(x,a,b)?);}}a.record(3,0,fields)"
                        ),
                        format!(
                            "if v.kind!=3{{return Err(\"expected Vec\".into());}}b.take(v.len,v.len.saturating_mul(std::mem::size_of::<{elem}>()))?;let mut out=Vec::with_capacity(v.len);for i in 0..v.len{{out.push(dec{i}(v.at(i)?,b)?);}}out"
                        ),
                    )
                } else if let Some((el, len)) = types.fixed_array(t) {
                    let elem = self.register(types, el, depth + 1)?;
                    let i = id(el);
                    (
                        format!("[{elem};{len}]"),
                        format!(
                            "b.take({len},0)?;let mut fields=Vec::with_capacity({len});for x in v{{fields.push(enc{i}(x,a,b)?);}}a.record(2,0,fields)"
                        ),
                        format!(
                            "if v.kind!=2 || v.len!={len}{{return Err(\"expected Array\".into());}}b.take({len},0)?;let mut out=Vec::with_capacity({len});for i in 0..{len}{{out.push(dec{i}(v.at(i)?,b)?);}}out.try_into().map_err(|_| \"invalid array\")?"
                        ),
                    )
                } else if matches!(d.kind, Kind::Enum(_) | Kind::Struct(_) | Kind::Interface(_)) {
                    if d.variants().is_empty() {
                        return Err(format!("interface {} has no concrete receivers", d.name));
                    }
                    if types.option_element(t).is_some() || types.result_parts(t).is_some() {
                        self.record(types, t, depth, d, None)?
                    } else {
                        let name = self.declaration(d, n)?;
                        let path = format!("types::{name}");
                        self.names.insert(n, path.clone());
                        self.pending.push((t, depth, name));
                        return Ok(path);
                    }
                } else {
                    return Err(bad());
                }
            }
        };
        self.emit_codec(t, ty, encode, decode)
    }
    pub(super) fn handle(
        &mut self,
        n: u16,
        pointer: &str,
        target: String,
    ) -> (String, String, String) {
        let ty = format!("{pointer}<{target}>");
        writeln!(
            self.handles,
            "objects{n}:Vec<{ty}>, ids{n}:std::collections::BTreeMap<*const {target},usize>,"
        )
        .unwrap();
        (
            ty,
            format!(
                r#"let key={pointer}::as_ptr(v);
                        let index=if let Some(&i)=b.ids{n}.get(&key){{i}}else{{
                            if b.handles==65536{{return Err("T009 HeapLimit".into());}}
                            let i=b.objects{n}.len();
                            b.handles+=1;
                            b.objects{n}.push(v.clone());
                            b.ids{n}.insert(key,i);
                            i
                        }};
                        Raw::num(index as u64)"#
            ),
            format!(
                r#"b.objects{n}.get(usize::try_from(v.bits).map_err(|_|"invalid handle")?).ok_or("invalid handle")?.clone()"#
            ),
        )
    }
    fn emit_codec(
        &mut self,
        t: Type,
        ty: String,
        encode: String,
        decode: String,
    ) -> Result<String, String> {
        let n = id(t);
        if ty.len() > 4096 {
            return Err("Rust boundary type too large".into());
        }
        let borrowed = if let Some(slice) = slice_type(&ty) {
            slice
        } else if matches!(t, Type::Str | Type::Atom) {
            "str".to_string()
        } else {
            ty.clone()
        };
        let body = if ty == "()" {
            "Ok(())".into()
        } else {
            format!("Ok({{ {decode} }})")
        };
        let bounded = |body: String| {
            if matches!(t, Type::Named(_)) {
                // All errors propagate to the outer codec boundary, where the
                // entire budget is discarded or reset before the next value.
                format!("b.enter()?;let result={body};b.depth-=1;result")
            } else {
                body
            }
        };
        let enc = bounded(format!("Ok({{ {encode} }})"));
        let dec = bounded(body);
        writeln!(
            self.functions,
            "fn enc{n}(v:&{borrowed},a:&mut Arena,b:&mut Budget)->Result<Raw,String>{{{enc}}}
fn dec{n}(v:Raw,b:&mut Budget)->Result<{ty},String>{{{dec}}}"
        )
        .unwrap();
        self.names.insert(n, ty.clone());
        Ok(ty)
    }

    fn record(
        &mut self,
        types: &Registry,
        t: Type,
        depth: usize,
        d: &Descriptor,
        name: Option<String>,
    ) -> Result<(String, String, String), String> {
        let en = matches!(d.kind, Kind::Enum(_) | Kind::Interface(_));
        let mut fields = vec![];
        for v in d.variants() {
            let mut names = vec![];
            for (_, ft) in &v.fields {
                names.push(self.register(types, *ft, depth + 1)?);
            }
            fields.push(names);
        }
        let builtin = if types.option_element(t).is_some() {
            Some(("Option", format!("Option<{}>", fields[0][0])))
        } else if types.result_parts(t).is_some() {
            Some((
                "Result",
                format!("Result<{},{}>", fields[0][0], fields[1][0]),
            ))
        } else {
            None
        };
        // A re-export retains the host type identity, including constructors.
        // The exhaustive field/variant patterns below let rustc check the shape.
        let external = match (&d.kind, &name) {
            (Kind::Struct(_) | Kind::Enum(_), Some(name)) => self
                .external
                .remove(&*d.name)
                .map(|path| format!("pub use {path} as {name};")),
            _ => None,
        };
        let mut def = String::new();
        let (prefix, ty) = if let Some((base, ty)) = &builtin {
            (base.to_string(), ty.clone())
        } else {
            let name = name.ok_or_else(|| format!("invalid Rust builtin {}", d.name))?;
            let kind = if en { "enum" } else { "struct" };
            // Arc<T> handles must not impose Debug or PartialEq on host T.
            let derives = if types.is_sendable(t) {
                "Clone,Debug,PartialEq"
            } else {
                "Clone"
            };
            write!(def, "#[derive({derives})] pub {kind} {name} ").unwrap();
            if en {
                def.push('{');
            }
            let path = format!("types::{name}");
            (path.clone(), path)
        };
        let single = d.variants().len() == 1;
        let mut enc = if single { "let " } else { "match v {" }.to_string();
        let mut dec = "if v.kind!=2{return Err(\"expected record\".into());}match (v.bits,v.len){"
            .to_string();
        for (tag, v) in d.variants().iter().enumerate() {
            let mut path = prefix.clone();
            if en {
                let name = if matches!(d.kind, Kind::Interface(_)) {
                    // The verifier guarantees exactly one concrete payload per arm.
                    let receiver = v.fields[0].1;
                    self.declaration(types.descriptor(receiver).unwrap(), id(receiver))?
                } else {
                    ident(&v.name)?
                };
                write!(path, "::{name}").unwrap();
                def.push_str(&name);
            }
            let (open, close) = match v.shape {
                Shape::Unit => ("", ""),
                Shape::Tuple => ("(", ")"),
                Shape::Named => ("{", "}"),
            };
            let count = v.fields.len();
            def.push_str(open);
            write!(enc, "{path}{open}").unwrap();
            write!(dec, "({tag},{count})=>{{b.take({count},0)?;{path}{open}").unwrap();
            let mut args = String::new();
            for (i, (name, ft)) in v.fields.iter().enumerate() {
                let label = if v.shape == Shape::Named {
                    format!("{}:", ident(name)?)
                } else {
                    String::new()
                };
                let vis = if en { "" } else { "pub " };
                write!(def, "{vis}{label}{},", fields[tag][i]).unwrap();
                write!(enc, "{label}x{i},").unwrap();
                write!(args, "enc{}(x{i},a,b)?,", id(*ft)).unwrap();
                write!(dec, "{label}dec{}(v.at({i})?,b)?,", id(*ft)).unwrap();
            }
            def.push_str(close);
            if en {
                def.push(',');
            } else if v.shape != Shape::Named {
                def.push(';');
            }
            let body =
                format!("b.take({count},0)?;let fields=vec![{args}];a.record(2,{tag},fields)");
            if single {
                write!(enc, "{close}=v;{body}").unwrap();
            } else {
                write!(enc, "{close}=>{{{body}}},").unwrap();
            }
            write!(dec, "{close}}},").unwrap();
        }
        if en {
            def.push('}');
        }
        if builtin.is_none() {
            writeln!(self.definitions, "{}", external.unwrap_or(def)).unwrap();
        }
        if !single {
            enc.push('}');
        }
        dec.push_str("_=>return Err(\"invalid record layout\".into())}");
        Ok((ty, enc, dec))
    }
}
