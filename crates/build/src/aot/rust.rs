use super::*;
mod callbacks;
mod cells;
mod codec;
mod rules;
pub(super) use rules::{ACTIONS, ASYNC, HOST, PROVIDERS};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Bridge {
    codecs: codec::Codecs,
    providers: rules::Providers,
    imports: BTreeMap<String, Import>,
    methods: String,
    dispatch: String,
    exports: String,
    reexports: String,
    max_args: usize,
    effects: u8,
    pub(super) sites: usize,
}

struct Import {
    id: usize,
    params: Vec<Type>,
    result: Type,
    suspend: bool,
}

fn ident(name: &str) -> Result<String, String> {
    if matches!(name, "self" | "Self" | "crate" | "super" | "_" | "__tyle")
        || name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || name.as_bytes()[0].is_ascii_digit()
    {
        return Err(format!("cannot expose {name:?} as a Rust identifier"));
    }
    Ok(format!("r#{name}"))
}

fn encode(t: Type, v: &str) -> String {
    match t {
        Type::Type => format!("Raw::num(u64::from({v}.0))"),
        Type::Str | Type::Atom => format!("Raw::view({v}.as_bytes())"),
        Type::Bytes => format!("Raw::view({v})"),
        Type::F32 | Type::F64 => format!("Raw::num({v}.to_bits() as u64)"),
        Type::Named(_) => "Raw::default()".into(),
        _ => format!("Raw::num({v} as u64)"),
    }
}
fn decode_scalar(t: Type) -> String {
    match t {
        Type::F32 | Type::F64 => format!("{}::from_bits(v.bits as _)", t.name()),
        Type::Bool => "v.bits != 0".into(),
        _ => format!("v.bits as {}", t.name()),
    }
}

// A returned view must stay alive until C has copied it. Scalars need no
// scratch allocation. Both named imports and Rust closures use this path.
fn host_result(t: Type, ret: &str) -> String {
    match t {
        Type::Named(_) if ret == "()" => "Ok(ctx.arena.record(2,0,vec![]))".into(),
        Type::Named(_) | Type::Str | Type::Atom | Type::Bytes => format!(
            r#"
            ctx.scratch=Some(Box::new(v));
            let kept=ctx.scratch.as_deref().and_then(|v|v.downcast_ref::<{ret}>()).ok_or("invalid host value")?;
            budget.reset();
            enc{}(kept,&mut ctx.arena,budget)"#,
            codec::id(t)
        ),
        _ => format!("Ok({})", encode(t, "v")),
    }
}

impl Bridge {
    pub(super) fn new(
        mappings: &[(String, String)],
        c_handles: std::collections::BTreeSet<String>,
    ) -> Result<Self, String> {
        let mut bridge = Self::default();
        bridge.codecs.c_handles = c_handles;
        for (ty, path) in mappings {
            let invalid = || format!("invalid Rust type path {path:?} for {ty}");
            let mut target = String::from("crate");
            for segment in path
                .strip_prefix("crate::")
                .ok_or_else(invalid)?
                .split("::")
            {
                let name = ident(segment).map_err(|_| invalid())?;
                write!(target, "::{name}").unwrap();
            }
            if bridge.codecs.external.insert(ty.clone(), target).is_some() {
                return Err(format!("duplicate Rust type mapping for {ty}"));
            }
        }
        Ok(bridge)
    }

    pub(super) fn import(
        &mut self,
        types: &Registry,
        name: &str,
        params: &[Type],
        result: Type,
        suspend: bool,
    ) -> Result<(), String> {
        if let Some(old) = self.imports.get(name) {
            if old.params != params || old.result != result || old.suspend != suspend {
                return Err(format!("conflicting Rust signatures for {name}"));
            }
            return Ok(());
        }
        let id = self.imports.len();
        self.imports.insert(
            name.into(),
            Import {
                id,
                params: params.to_owned(),
                result,
                suspend,
            },
        );
        let rust_method = |s: &str| {
            if let Some(output) = OUTPUT_FUNCTIONS.iter().find(|f| f.import == s) {
                return output.name.to_owned();
            }
            s.split_once('.').map_or_else(
                || s.to_owned(),
                |(receiver, method)| format!("{}_{method}", receiver.to_ascii_lowercase()),
            )
        };
        let method = rust_method(name);
        if self
            .imports
            .keys()
            .any(|k| k != name && rust_method(k) == method)
        {
            return Err(format!("conflicting Rust import {method}"));
        }
        let name = ident(&method)?;
        let ret = self.codecs.ty(types, result, true)?;
        write!(self.methods, "    fn {name}(&mut self").unwrap();
        writeln!(self.dispatch, "                {id} => {{let host=ctx.access.host.as_deref_mut().ok_or(\"missing host\")?;").unwrap();
        for (i, &t) in params.iter().enumerate() {
            write!(
                self.methods,
                ", a{i}: {}",
                self.codecs.ty(types, t, suspend)?
            )
            .unwrap();
            writeln!(self.dispatch, "let a{i}=unsafe{{*args.add({i})}};").unwrap();
        }
        if suspend {
            writeln!(self.methods, ")->HostFuture<{ret}>;").unwrap();
        } else {
            writeln!(self.methods, ")->Result<{ret},String>;").unwrap();
        }
        let args = params
            .iter()
            .enumerate()
            .map(|(i, &t)| match t {
                Type::Str | Type::Atom if !suspend => {
                    format!("std::str::from_utf8(a{i}.bytes()?).map_err(|e|e.to_string())?")
                }
                Type::Bytes if !suspend => format!("a{i}.bytes()?"),
                _ => format!("dec{}(a{i},budget)?", codec::id(t)),
            })
            .collect::<Vec<_>>()
            .join(",");
        let binding = if ret == "()" { "" } else { "let v=" };
        if suspend {
            writeln!(self.dispatch,"let job=host.{name}({args});ctx.start(Box::pin(async move{{{binding}job.await?;let done:Completion=Box::new(move |ctx|{{let budget=&mut ctx.budget;").unwrap();
        } else {
            writeln!(self.dispatch, "{binding}host.{name}({args})?;").unwrap();
        }
        self.dispatch.push_str(&host_result(result, &ret));
        if suspend {
            self.dispatch.push_str("}); Ok(done)}))");
        }
        self.dispatch.push_str("}\n");
        Ok(())
    }
    pub(super) fn import_id(&self, name: &str) -> usize {
        self.imports[name].id
    }
    pub(super) fn call(&self, name: &str, args: &[Reg]) -> String {
        let id = self.import_id(name);
        let raw = if args.is_empty() {
            "NULL".into()
        } else {
            let values = args
                .iter()
                .map(|r| format!("ty_raw(r[{r}])"))
                .collect::<Vec<_>>()
                .join(",");
            format!("(TyRaw[]){{{values}}}")
        };
        format!("ty_rust_import(s,{id},{raw})")
    }
    pub(super) fn export(
        &mut self,
        m: &VerifiedModule,
        id: usize,
        effects: u8,
    ) -> Result<(), String> {
        let (name, params, result) = m.signature(id).unwrap();
        let callback = self
            .codecs
            .dispatchers
            .get(&id)
            .map(|n| self.codecs.callbacks[n].clone());
        let name = if callback.is_some() {
            String::new()
        } else {
            ident(name)?
        };
        let ret = self.codecs.ty(m.registry(), result, true)?;
        self.max_args = self.max_args.max(params.len());
        let mut decl = vec![];
        let mut args = vec![];
        self.effects |= effects;
        let suspend = effects & ASYNC != 0;
        let mut pass = Vec::new();
        let mut access = Vec::new();
        for (flag, name, ty) in [
            (HOST, "host", "&mut dyn Host"),
            (PROVIDERS, "providers", "&super::Providers"),
            (ACTIONS, "actions", "&mut Vec<super::Action>"),
        ] {
            if effects & flag != 0 {
                decl.push(format!("{name}:{ty}"));
                pass.push(name.to_owned());
                access.push(format!("{name}:Some({name})"));
            } else {
                access.push(format!("{name}:None"));
            }
        }
        let access = access.join(",");
        for (i, &t) in params.iter().enumerate() {
            if i == 0 && callback.is_some() {
                args.push(format!("enc{}(self,&mut arena,&mut budget).map_err(|message|Error{{message,offset:0}})?",codec::id(t)));
                continue;
            }
            let ty = self.codecs.ty(m.registry(), t, false)?;
            let (ty, input) = if let Some(slice) = codec::slice_type(&ty) {
                (format!("impl AsRef<{slice}>"), format!("a{i}.as_ref()"))
            } else {
                (ty, format!("&a{i}"))
            };
            decl.push(format!("a{i}:{ty}"));
            args.push(if matches!(t,Type::Named(_)){
                format!("enc{}({input},&mut arena,&mut budget).map_err(|message|Error{{message,offset:0}})?",codec::id(t))
            }else{encode(t,&format!("a{i}"))});
        }
        let (modifier, start, end) = if suspend {
            ("async ", "", ".await")
        } else {
            ("", "immediate(", ")")
        };
        pass.extend((usize::from(callback.is_some())..params.len()).map(|i| format!("a{i}")));
        let await_result = if suspend { ".await" } else { "" };
        let signature = decl.join(",");
        if let Some(callback) = callback {
            writeln!(self.exports, "impl {callback} {{
                pub {modifier}fn call(&self,{signature})->Result<{ret},Error>{{
                    self.call_in(&mut Isolate::default(),{}){await_result}
                }}
                pub {modifier}fn call_in(&self,isolate:&mut Isolate,{signature})->Result<{ret},Error>{{
                    let mut arena=Arena::default();
                    let mut budget=Budget::new();
                    let decode=|v:Raw,b:&mut Budget|dec{}(v,b);
                    let input=[{}];
                    {start}unsafe{{invoke(isolate,Access{{{access}}},{id},&input,budget,decode)}}{end}
                }}
            }}",pass.join(","),codec::id(result),args.join(",")).unwrap();
            return Ok(());
        }
        writeln!(
            self.exports,
            "pub {modifier}fn export_{id}({signature})->Result<{ret},Error>{{
                <Isolate as Default>::default().{name}({}){await_result}
            }}
            impl Isolate {{
                pub {modifier}fn {name}(&mut self,{signature})->Result<{ret},Error>{{
                    let mut arena=Arena::default();
                    let mut budget=Budget::new();
                    let decode=|v:Raw,b:&mut Budget|dec{}(v,b);
                    let input=[{}];
                    {start}unsafe{{invoke(self,Access{{{access}}},{id},&input,budget,decode)}}{end}
                }}
            }}",
            pass.join(","),
            codec::id(result),
            args.join(",")
        )
        .unwrap();
        writeln!(
            self.reexports,
            "#[allow(unused_imports)] pub use self::__tyle::export_{id} as {name};"
        )
        .unwrap();
        Ok(())
    }

    pub(super) fn finish(
        &self,
        program: &mut Program,
        namespace: &[u8],
        cleanups: &str,
    ) -> Result<(), String> {
        if let Some(ty) = self.codecs.external.keys().next() {
            return Err(format!(
                "unused Rust type mapping for {ty}, expected a reachable record, enum or opaque object"
            ));
        }
        let visibility = |flag| if self.effects & flag != 0 { "pub " } else { "" };
        let mut rs = include_str!("rust_bridge.rs.in")
            .replace("/*providers*/", visibility(PROVIDERS))
            .replace("/*actions*/", visibility(ACTIONS))
            .replace("// PROVIDERS", &self.providers.fields)
            .replace("// HANDLES", &self.codecs.handles)
            .replace("// TYPES", &self.codecs.definitions)
            .replace("// CODECS", &self.codecs.functions)
            .replace("// METHODS", &self.methods)
            .replace("// CELL_OPS", &self.codecs.cell_dispatch)
            .replace("// CALLBACKS", &self.codecs.callback_dispatch)
            .replace("// IMPORTS", &self.dispatch)
            .replace("// EXPORTS", &self.exports);

        if self.codecs.has_type_values() {
            rs.push_str("#[allow(unused_imports)] pub use self::__tyle::TypeValue;\n");
        }
        if !self.codecs.callbacks.is_empty() {
            rs.push_str("pub mod callbacks {\n");
            for name in self.codecs.callbacks.values() {
                writeln!(
                    rs,
                    "#[allow(unused_imports)] pub use super::__tyle::{name};"
                )
                .unwrap();
            }
            rs.push_str("}\n");
        }
        rs.push_str(&self.reexports);
        let c = include_str!("rust_bridge.h")
            .replace("// C_CLEANUPS", cleanups)
            .replace("TY_MAX_ARGS", &self.max_args.max(1).to_string());
        let mut key = Sha256::new();
        // Identical scripts may link different local C implementations.
        key.update((namespace.len() as u64).to_le_bytes());
        key.update(namespace);
        key.update(&rs);
        key.update(&c);
        key.update(&program.entry);
        for f in &program.functions {
            key.update(f);
        }
        let prefix = format!("tyle_{:x}", key.finalize());
        program.entry.push_str(&c.replace("TY_PREFIX", &prefix));
        program.rust = Some(rs.replace("\"TY_PREFIX_", &format!("\"{prefix}_")));
        Ok(())
    }
}

impl Bridge {
    pub(super) fn request(
        &mut self,
        op: &Native,
        args: &[Reg],
        dest: Reg,
        next: usize,
    ) -> Result<String, String> {
        self.sites = self.sites.max(1);
        Ok(match op {
            Native::Start(name, ..) => format!(
                "if(s->handles>=32)ty_fail(s,\"T017 TaskLimit\");r[{dest}]={};s->handles++;",
                self.call(name, args)
            ),
            Native::Cancel => format!("ty_cancel(s,&r[{}]);", args[0]),
            Native::Suspend(name, ..) => format!(
                "s->waits[s->current].cases[0]=(TyCase){{{}.bits,{dest},{next},SIZE_MAX,s->offset}};ty_await(s,1,0,SIZE_MAX);return;",
                self.call(name, args)
            ),
            _ => return Err("unsupported Rust request".into()),
        })
    }
    pub(super) fn select(
        &mut self,
        types: &Registry,
        cases: &[SelectCase],
        fallback: Option<usize>,
    ) -> Result<String, String> {
        // Site zero is reserved for direct calls. Rotation belongs to an isolate.
        self.sites = self.sites.max(1) + 1;
        let mut out = String::from("TyCase *cases=s->waits[s->current].cases;\n");
        for (i, c) in cases.iter().enumerate() {
            let cost = match &c.import {
                Native::Suspend(_, params, ty) => {
                    types.width(*ty) + params.iter().map(|t| types.width(*t)).sum::<usize>()
                }
                Native::Wait(ty) => types.width(*ty),
                _ => return Err("invalid select case".into()),
            };
            writeln!(out, "s->offset={};ty_debit(s,{cost});", c.span.start).unwrap();
            let (id, handle) = match &c.import {
                Native::Suspend(name, ..) => (
                    format!("{}.bits", self.call(name, &c.args)),
                    "SIZE_MAX".into(),
                ),
                Native::Wait(_) => {
                    let r = c.args[0];
                    writeln!(out, "if(!r[{r}].bits)ty_fail(s,\"T011 InvalidHandle\");").unwrap();
                    (format!("r[{r}].bits"), r.to_string())
                }
                _ => return Err("invalid select case".into()),
            };
            writeln!(
                out,
                "cases[{i}]=(TyCase){{{id},{},{},{handle},s->offset}};",
                c.dest, c.target
            )
            .unwrap();
        }
        write!(
            out,
            "ty_await(s,{},{},{});return;",
            cases.len(),
            self.sites - 1,
            fallback.map_or_else(|| "SIZE_MAX".to_owned(), |p| p.to_string())
        )
        .unwrap();
        Ok(out)
    }
}
