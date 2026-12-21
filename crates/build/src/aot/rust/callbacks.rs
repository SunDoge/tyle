//! A callback owns either a Rust callable or the converted captures of a
//! verified Tyle site. Never retain a C heap address between invocations.
use super::*;

impl codec::Codecs {
    pub(super) fn declare_callback(&mut self, n: u16, d: &Descriptor) -> Result<String, String> {
        let name = d
            .name
            .replace("fn()", "Callback")
            .replace("fn(", "Callback__")
            .replace(')', "")
            .replace("->", "__to__")
            .replace(['<', ','], "__")
            .replace(['>', ' '], "");
        ident(&name)?;
        if self.callbacks.values().any(|other| other == &name) {
            return Err(format!("conflicting Rust callback name {name}"));
        }
        let ty = format!("__tyle::{name}");
        self.names.insert(n, ty.clone());
        self.callbacks.insert(n, name);
        Ok(ty)
    }

    pub(super) fn callback(
        &mut self,
        types: &Registry,
        n: u16,
        d: &Descriptor,
        depth: usize,
    ) -> Result<(String, String, String), String> {
        let Kind::Closure {
            inputs,
            result,
            captures,
            dispatch,
        } = &d.kind
        else {
            unreachable!()
        };
        let name = self.callbacks[&n].clone();
        let ty = self.names[&n].clone();
        if let Some(id) = dispatch {
            self.dispatchers.insert(*id, n);
            self.roots.push(*id);
        }
        let params = inputs
            .iter()
            .map(|&t| self.register(types, t, depth + 1))
            .collect::<Result<Vec<_>, _>>()?;
        let ret = self.register(types, *result, depth + 1)?;
        let sig = format!("dyn Fn({})->Result<{ret},String>", params.join(","));
        let inner = format!("Callable{n}");
        let (_, store, load) = self.handle(n, "std::rc::Rc", inner.clone());
        let mut declaration = format!(
            r#"
            #[derive(Clone)]
            #[allow(non_camel_case_types)]
            pub struct {name}(std::rc::Rc<{inner}>);
            impl {name} {{
                pub fn new(f:impl Fn({})->Result<{ret},String>+'static)->Self {{
                    Self(std::rc::Rc::new({inner}::Rust(Box::new(f))))
                }}
            }}
            #[allow(clippy::type_complexity)]
            enum {inner} {{ Rust(Box<{sig}>),
        "#,
            params.join(",")
        );
        let mut enc = format!(
            r#"match v.0.as_ref(){{
            {inner}::Rust(_)=>{{let v=&v.0;let handle={{ {store} }};a.record(6,u64::MAX,vec![handle])}},"#
        );
        let mut dec = format!(
            r#"if v.kind!=6{{return Err("expected callback".into());}}
            match (v.bits,v.len) {{
            (u64::MAX,1)=>{{let v=v.at(0)?;{name}({{ {load} }})}},"#
        );
        for (site, fields) in captures.iter().enumerate() {
            let mut list = Vec::new();
            let mut bindings = Vec::new();
            let mut values = Vec::new();
            let mut raw = Vec::new();
            for (i, &field) in fields.iter().enumerate() {
                list.push(self.register(types, field, depth + 1)?);
                let k = codec::id(field);
                bindings.push(format!("x{i}"));
                values.push(format!("dec{k}(v.at({i})?,b)?"));
                raw.push(format!("enc{k}(x{i},a,b)?"));
            }
            let len = fields.len();
            writeln!(declaration, "Site{site}({}),", list.join(",")).unwrap();
            writeln!(enc,"{inner}::Site{site}({})=>{{b.take({len},0)?;let fields=vec![{}];a.record(6,{site},fields)}},",bindings.join(","),raw.join(",")).unwrap();
            writeln!(dec,"({site},{len})=>{{b.take({len},0)?;{name}(std::rc::Rc::new({inner}::Site{site}({}))) }},",values.join(",")).unwrap();
        }
        declaration.push_str("}\n");
        self.functions.push_str(&declaration);
        enc.push('}');
        dec.push_str("_=>return Err(\"invalid callback site\".into())}");
        if dispatch.is_none() {
            // There are no script sites or invocations of this signature.
            // Tyle can still relay a Rust callback between host objects.
            let mut decl = Vec::new();
            let mut args = Vec::new();
            for (i, (&t, param)) in inputs.iter().zip(&params).enumerate() {
                let borrowed = match t {
                    Type::Str | Type::Atom => Some("&str"),
                    Type::Bytes => Some("&[u8]"),
                    _ => None,
                };
                decl.push(format!("a{i}:{}", borrowed.unwrap_or(param)));
                args.push(if borrowed.is_some() {
                    format!("a{i}.to_owned()")
                } else {
                    format!("a{i}")
                });
            }
            let decl = decl.join(",");
            let pass = (0..params.len())
                .map(|i| format!("a{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let args = args.join(",");
            writeln!(self.functions,r#"impl {name} {{
                pub fn call(&self,{decl})->Result<{ret},Error>{{
                    let {inner}::Rust(f)=self.0.as_ref();
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(||f({args})))
                        .unwrap_or_else(|_|Err("callback panic".into()))
                        .map_err(|e|Error{{message:format!("T015 HostError: {{e}}"),offset:0}})
                }}
                pub fn call_in(&self,_:&mut Isolate,{decl})->Result<{ret},Error>{{self.call({pass})}}
            }}"#).unwrap();
            return Ok((ty, enc, dec));
        }
        let args = inputs
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                format!(
                    "dec{}(unsafe{{*args.add({})}},budget)?",
                    codec::id(t),
                    i + 1
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        // Closure dispatch uses a separate ID range. Returned strings and
        // records must remain live until ty_load_raw finishes copying them.
        let binding = if ret == "()" { "" } else { "let v=" };
        let output = host_result(*result, &ret);
        writeln!(self.callback_dispatch,r#"
            i if i==usize::MAX/4+{n}=>{{
                let cb=dec{n}(unsafe{{*args}},budget)?;
                #[allow(irrefutable_let_patterns)]
                let {inner}::Rust(f)=cb.0.as_ref() else{{return Err("invalid Rust callback".into());}};
                {binding}f({args})?;
                {output}
            }},"#).unwrap();
        Ok((ty, enc, dec))
    }
}

impl Bridge {
    pub(in crate::aot) fn prepare(
        &mut self,
        module: &VerifiedModule,
        id: usize,
    ) -> Result<(), String> {
        let (_, params, result) = module.signature(id).unwrap();
        for &t in params.iter().chain(std::iter::once(&result)) {
            self.codecs.ty(module.registry(), t, true)?;
        }
        Ok(())
    }

    pub(in crate::aot) fn add_roots(&mut self, roots: &mut Vec<usize>) {
        roots.append(&mut self.codecs.roots);
    }

    pub(in crate::aot) fn callback_exports(
        &mut self,
        m: &VerifiedModule,
        effects: &[u8],
    ) -> Result<(), String> {
        let ids: Vec<_> = self.codecs.dispatchers.keys().copied().collect();
        for id in ids {
            self.export(m, id, effects[id])?;
        }
        Ok(())
    }

    pub(in crate::aot) fn callback_entry(&self, id: usize, f: &Function, out: &mut String) {
        if let Some(n) = self.codecs.dispatchers.get(&id) {
            let args = (0..f.params)
                .map(|i| format!("ty_raw(r[{i}])"))
                .collect::<Vec<_>>()
                .join(",");
            writeln!(out,"if(!f->pc&&r[0].bits==UINT64_MAX){{ty_tick(s,{});TyValue value=ty_rust_import(s,SIZE_MAX/4+{n},(TyRaw[]){{{args}}});ty_return(s,f,value);return;}}",f.code[0].span.start).unwrap();
        }
    }
}
