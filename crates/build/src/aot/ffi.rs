//! Trusted, host-supplied native bindings. Script text never becomes a C symbol.
use super::*;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Bindings {
    #[serde(skip)]
    pub(super) rust: Option<super::rust::Bridge>,
    pub(super) imports: BTreeMap<String, String>,
    pub(super) records: BTreeMap<String, Record>,
    pub(super) handles: BTreeMap<String, Handle>,
    #[serde(skip)]
    pub(super) helpers: String,
    #[serde(skip)]
    pub(super) cleanups: BTreeMap<String, (usize, String)>,
    headers: Vec<String>,
    pub(super) sources: Vec<PathBuf>,
    pub(super) libraries: Vec<String>,
    include_dirs: Vec<PathBuf>,
    pub(super) library_dirs: Vec<PathBuf>,
}

impl Bindings {
    pub(crate) fn read(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut b: Self = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let base = std::path::absolute(path)
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("expected FFI manifest file")?
            .to_owned();
        for p in b
            .sources
            .iter_mut()
            .chain(&mut b.include_dirs)
            .chain(&mut b.library_dirs)
        {
            *p = base.join(&*p);
        }
        b.include_dirs.push(base);
        let valid = |s: &str, extra: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
        };
        let identifier =
            |s: &str| valid(s, "_") && !s.as_bytes()[0].is_ascii_digit() && !s.starts_with("ty_");
        for (name, handle) in &b.handles {
            if !identifier(handle.name.strip_prefix("struct ").unwrap_or(&handle.name))
                || !identifier(&handle.drop)
                || b.records.contains_key(name)
                || b.imports.values().any(|symbol| symbol == &handle.drop)
            {
                return Err(format!(
                    "invalid C handle {name}, expected a distinct type and a private destructor"
                ));
            }
        }
        for record in b.records.values() {
            if !identifier(record.name.strip_prefix("struct ").unwrap_or(&record.name))
                || record.slice.as_ref().is_some_and(|s| !identifier(s))
            {
                return Err(format!("invalid C record type {:?}", record.name));
            }
            let mut seen = std::collections::BTreeSet::new();
            for member in record.fields.values() {
                if !identifier(member) || !seen.insert(member) {
                    return Err(format!("invalid or duplicate C field {member:?}"));
                }
            }
        }
        for s in b.imports.values() {
            if !identifier(s) {
                return Err(format!("invalid C symbol {s:?}"));
            }
        }
        if b.headers.iter().any(|s| !valid(s, "_./-"))
            || b.libraries.iter().any(|s| !valid(s, "_.+-"))
        {
            return Err("invalid FFI header or library name".into());
        }
        Ok(b)
    }

    pub(super) fn preamble(&self) -> String {
        if self.imports.is_empty() {
            return String::new();
        }
        let mut c = include_str!("tyle_aot.h").to_owned();
        for h in &self.headers {
            writeln!(c, "#include <{h}>").unwrap();
        }
        c.push_str(&self.helpers);
        c
    }

    pub(super) fn includes(&self, cmd: &mut Command) {
        for d in &self.include_dirs {
            cmd.arg("-I").arg(d);
        }
    }
    pub(super) fn link(&self, cmd: &mut Command) {
        self.includes(cmd);
        for d in &self.library_dirs {
            cmd.arg("-L").arg(d);
        }
        cmd.args(&self.sources);
        for lib in &self.libraries {
            cmd.arg(format!("-l{lib}"));
        }
    }

    pub(super) fn call(
        &self,
        types: &Registry,
        name: &str,
        params: &[Type],
        result: Type,
        args: &[Reg],
        d: Reg,
    ) -> Result<String, String> {
        if let Some(symbol) = self.imports.get(name) {
            return Abi {
                types,
                records: &self.records,
                handles: &self.handles,
            }
            .c_call(symbol, params, result, args, Some(d));
        }
        if let Some(rust) = &self.rust {
            return Ok(format!("r[{d}]={};", rust.call(name, args)));
        }
        if let Some(output) = OUTPUT_FUNCTIONS.iter().find(|f| f.import == name) {
            if params != [Type::Str] || types.lookup("void") != Some(result) {
                return Err(format!("invalid signature for {name}"));
            }
            let stream = match output.stream {
                OutputStream::Stdout => "stdout",
                OutputStream::Stderr => "stderr",
            };
            let newline = if output.newline {
                "fputc(10,stream)==EOF || "
            } else {
                ""
            };
            let arg = args[0];
            return Ok(format!(
                r#"r[{d}]=ty_record(s,TY_RECORD,0,0,NULL);
                FILE *stream={stream}; TyObject *text=r[{arg}].obj;
                if((text->size && fwrite(text->text,1,text->size,stream)!=text->size) ||
                   {newline}fflush(stream)==EOF) ty_fail(s,"T015 HostError");"#
            ));
        }
        Err(format!(
            "unsupported host import {name}: authorize it with --ffi"
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    name: String,
    fields: BTreeMap<String, String>,
    slice: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Handle {
    name: String,
    drop: String,
}

pub(super) struct Abi<'a> {
    pub(super) handles: &'a BTreeMap<String, Handle>,
    pub(super) types: &'a Registry,
    pub(super) records: &'a BTreeMap<String, Record>,
}

impl Abi<'_> {
    fn name(&self, t: Type) -> Result<String, String> {
        Ok(match t {
            Type::F32 => "float".into(),
            Type::F64 => "double".into(),
            Type::Bool => "bool".into(),
            Type::Str => "TyleStr".into(),
            Type::Bytes => "TyleBytes".into(),
            t if t.integer_bounds().is_some() => numeric::integer(t),
            Type::Named(_) if self.records.contains_key(self.types.name(t)) => {
                self.records[self.types.name(t)].name.clone()
            }
            _ => return Err(format!("unsupported C binding type {}", self.types.name(t))),
        })
    }

    // Only validated manifest names enter C. Calls use numeric codec IDs,
    // including for nested records, so generated code grows with declarations.
    fn to_c(&self, t: Type, value: &str) -> Result<String, String> {
        let ty = self.name(t)?;
        Ok(match t {
            Type::Str | Type::Bytes => format!("({ty}){{{value}.obj->text,{value}.obj->size}}"),
            Type::Bool => format!("(bool){value}.bits"),
            Type::Named(_) => format!("ty_to_c_{}({value})", Registry::encode_type(t)),
            _ => numeric::read(t, value),
        })
    }
    fn import(t: Type, value: String) -> String {
        match t {
            Type::Bool => format!("ty_num({value})"),
            Type::Str | Type::Bytes => format!(
                "ty_import_text(s,{value}.data,{value}.len,{})",
                u8::from(t == Type::Str)
            ),
            Type::Named(_) => format!("ty_from_c_{}(s,{value})", Registry::encode_type(t)),
            _ => numeric::wrap(t, value),
        }
    }

    pub(super) fn helpers(&self) -> Result<String, String> {
        let mut decl = String::new();
        let mut body = String::new();
        for (name, handle) in self.handles {
            let Some(t) = self.types.lookup(name) else {
                continue;
            };
            if !matches!(
                self.types.descriptor(t).map(|d| &d.kind),
                Some(Kind::Opaque)
            ) {
                return Err(format!("C handle {name} requires an opaque type"));
            }
            let id = Registry::encode_type(t);
            let ty = &handle.name;
            let drop = &handle.drop;
            writeln!(decl, r#"_Static_assert(_Generic(&{drop},void(*)({ty}*):1,int(*)({ty}*):1,default:0),"FFI destructor mismatch: {drop}");
static inline void ty_release_{id}(void *p){{(void)({drop})(({ty}*)p);}}"#).unwrap();
        }
        for (name, record) in self.records {
            let Some(t) = self.types.lookup(name) else {
                continue;
            };
            let Kind::Struct(v) = &self.types.descriptor(t).unwrap().kind else {
                return Err(format!("C record {name} requires a struct"));
            };
            if v.shape != Shape::Named
                || v.fields.is_empty()
                || v.fields.len() != record.fields.len()
            {
                return Err(format!(
                    "C record {name} requires all fields of a nonempty named struct"
                ));
            }
            let id = Registry::encode_type(t);
            let ty = &record.name;
            let encode = format!("static inline {ty} ty_to_c_{id}(TyValue v)");
            let decode = format!("static inline TyValue ty_from_c_{id}(TyIsolate *s,{ty} v)");
            writeln!(decl, "{encode};\n{decode};").unwrap();
            let count = v.fields.len();
            let mut init = String::new();
            let mut read = String::new();
            for (i, (field, ft)) in v.fields.iter().enumerate() {
                let member = record
                    .fields
                    .get(field)
                    .ok_or_else(|| format!("missing C field for {name}.{field}"))?;
                let expected = self.name(*ft)?;
                writeln!(decl, "_Static_assert(_Generic(&(({ty}*)0)->{member},{expected}*:1,default:0),\"FFI field mismatch: {ty}.{member}\");").unwrap();
                write!(
                    init,
                    ".{member}={},",
                    self.to_c(*ft, &format!("v.obj->fields.data[{i}]"))?
                )
                .unwrap();
                writeln!(
                    read,
                    "fields[{i}]={};",
                    Self::import(*ft, format!("v.{member}"))
                )
                .unwrap();
            }
            writeln!(body, "{encode}{{return ({ty}){{{init}}};}}").unwrap();
            writeln!(body,"{decode}{{TyValue fields[{count}];{read}return ty_record(s,TY_RECORD,0,{count},fields);}}").unwrap();
        }
        decl.push_str(&body);
        Ok(decl)
    }

    // C uses the same pointer ABI for a mandatory or nullable borrow. Only
    // the prelude Option layout is permitted to translate None to NULL.
    fn handle(&self, t: Type) -> Option<(&Handle, Type, bool)> {
        let inner = self.types.option_element(t).unwrap_or(t);
        let desc = self.types.descriptor(inner)?;
        let handle = self.handles.get(&desc.name)?;
        Some((handle, inner, inner != t))
    }

    fn collection(&self, t: Type) -> Option<(Type, Option<usize>)> {
        if let Kind::Array(elem) = self.types.descriptor(t)?.kind {
            return Some((elem, None));
        }
        self.types.fixed_array(t).map(|(elem, n)| (elem, Some(n)))
    }

    fn slice_type(&self, elem: Type) -> Result<String, String> {
        let name = match elem {
            Type::Bool => "TyleBoolSlice",
            Type::Str => "TyleStrSlice",
            Type::Bytes => "TyleBytesSlice",
            Type::F32 => "TyleF32Slice",
            Type::F64 => "TyleF64Slice",
            Type::Named(_) => self
                .records
                .get(self.types.name(elem))
                .and_then(|r| r.slice.as_deref())
                .ok_or_else(|| format!("missing C slice type for {}", self.types.name(elem)))?,
            t if t.integer_bounds().is_some() => {
                let sign = if t.integer_bounds().unwrap().0 == 0 {
                    'U'
                } else {
                    'I'
                };
                return Ok(format!("Tyle{sign}{}Slice", numeric::width(t)));
            }
            _ => {
                return Err(format!(
                    "unsupported C slice element {}",
                    self.types.name(elem)
                ));
            }
        };
        Ok(name.into())
    }

    fn read_slice(&self, elem: Type, fixed: Option<usize>) -> Result<String, String> {
        let ty = self.name(elem)?;
        let kind = if fixed.is_some() {
            "TY_RECORD"
        } else {
            "TY_VEC"
        };
        let length = fixed.map_or_else(String::new, |n| {
            format!("if(ty_result.len!={n})ty_fail(s,\"T015 HostError\");")
        });
        let item = Self::import(elem, "ty_result.data[ty_i]".into());
        Ok(format!(
            r#"
            _Static_assert(_Generic(ty_result.data,const {ty}*:1,default:0),"FFI slice element mismatch");
            _Static_assert(_Generic(ty_result.len,size_t:1,default:0),"FFI slice length mismatch");
            {length}
            if(ty_result.len && !ty_result.data)ty_fail(s,"T015 HostError");
            if(ty_result.len>SIZE_MAX/sizeof({ty}))ty_fail(s,"T009 HeapLimit");
            ty_debit(s,ty_result.len);
            TyObject *ty_items=ty_alloc(s,&s->heap,{kind},ty_result.len);
            for(size_t ty_i=0;ty_i<ty_result.len;ty_i++)
                ty_append(s,ty_items,{item});
        "#
        ))
    }

    pub(super) fn c_call(
        &self,
        symbol: &str,
        params: &[Type],
        result: Type,
        args: &[Reg],
        dest: Option<Reg>,
    ) -> Result<String, String> {
        let mut signature = Vec::new();
        let mut values = Vec::new();
        let mut prepare = String::new();
        for (i, (&t, &r)) in params.iter().zip(args).enumerate() {
            if let Some((elem, _)) = self.collection(t) {
                if dest.is_none() {
                    return Err("deferred C imports cannot allocate slice buffers".into());
                }
                let ty = self.name(elem)?;
                let item = self.to_c(elem, &format!("r[{r}].obj->fields.data[ty_i]"))?;
                write!(
                    prepare,
                    r#"
                    _Static_assert(_Alignof({ty})<=_Alignof(max_align_t),"over-aligned FFI slice");
                    size_t ty_len_{i}=r[{r}].obj->size;
                    {ty} *ty_buf_{i}=ty_scratch(s,ty_len_{i},sizeof({ty}));
                    for(size_t ty_i=0;ty_i<ty_len_{i};ty_i++)
                        ty_buf_{i}[ty_i]={item};
                "#
                )
                .unwrap();
                signature.extend([format!("const {ty}*"), "size_t".into()]);
                values.extend([format!("ty_buf_{i}"), format!("ty_len_{i}")]);
            } else if let Some((handle, _, nullable)) = self.handle(t) {
                let ty = &handle.name;
                signature.push(format!("{ty}*"));
                values.push(if nullable {
                    format!(
                        "(r[{r}].bits ? NULL : ({ty}*)r[{r}].obj->fields.data[0].obj->native.ptr)"
                    )
                } else {
                    format!("({ty}*)r[{r}].obj->native.ptr")
                });
            } else {
                signature.push(self.name(t)?);
                values.push(self.to_c(t, &format!("r[{r}]"))?);
            }
        }

        // Only the prelude Result<T, i32> selects the status/out ABI.
        let output = match self.types.result_parts(result) {
            Some((t, Type::I32)) => Some(t),
            _ => None,
        };
        let payload = output.unwrap_or(result);
        let void = self.types.lookup("void") == Some(payload);
        let owned = self.handle(payload);
        let slice = self.collection(payload);
        let ty = if let Some((elem, _)) = slice {
            self.slice_type(elem)?
        } else if let Some((handle, ..)) = owned {
            format!("{}*", handle.name)
        } else if void {
            "void".into()
        } else {
            self.name(payload)?
        };
        if output.is_some() && !void {
            signature.push(format!("{ty}*"));
            values.push("&ty_result".into());
        }
        if signature.is_empty() {
            signature.push("void".into());
        }
        let ret = if output.is_some() { "int32_t" } else { &ty };
        let mut code = format!(
            "_Static_assert(_Generic(&{symbol},{ret}(*)({}):1,default:0),\"FFI signature mismatch: {symbol}\");",
            signature.join(",")
        );
        let call = format!("({symbol})({})", values.join(","));
        let Some(d) = dest else {
            // Unwinding may happen outside the C trap boundary.
            if !void || output.is_some() {
                return Err(format!("deferred C import {symbol} must return void"));
            }
            return Ok(format!("{code}{call};"));
        };
        code.push_str(&prepare);
        if let Some((_, inner, _)) = owned {
            // Link the placeholder before calling C. Until success the
            // runtime owns nothing, even if C writes to its out parameter.
            let id = Registry::encode_type(inner);
            write!(
                code,
                "TyObject *ty_owned=ty_alloc(s,&s->heap,TY_NATIVE,0);
                ty_owned->native.release=ty_release_{id};
                ty_owned->native.ptr=NULL;"
            )
            .unwrap();
        }
        if output.is_some() {
            if !void {
                write!(code, "{ty} ty_result={{0}};").unwrap();
            }
            write!(
                code,
                "int32_t ty_status={call};
                if(ty_status){{TyValue ty_err=ty_num((uint64_t)ty_status);
                    r[{d}]=ty_record(s,TY_RECORD,1,1,&ty_err);
                }}else{{"
            )
            .unwrap();
        } else if void {
            write!(code, "{call};").unwrap();
        } else {
            write!(code, "{ty} ty_result={call};").unwrap();
        }

        let expr = if let Some((elem, n)) = slice {
            code.push_str(&self.read_slice(elem, n)?);
            "(TyValue){0,ty_items}".into()
        } else if let Some((_, _, nullable)) = owned {
            code.push_str("ty_owned->native.ptr=ty_result;TyValue ty_token={0,ty_owned};");
            if nullable {
                "ty_result ? ty_record(s,TY_RECORD,0,1,&ty_token) : ty_record(s,TY_RECORD,1,0,NULL)"
                    .into()
            } else {
                code.push_str("if(!ty_result)ty_fail(s,\"T015 HostError\");");
                "ty_token".into()
            }
        } else if void {
            "ty_record(s,TY_RECORD,0,0,NULL)".into()
        } else {
            Self::import(payload, "ty_result".into())
        };
        if output.is_some() {
            write!(
                code,
                "TyValue ty_ok={expr};r[{d}]=ty_record(s,TY_RECORD,0,1,&ty_ok);}}"
            )
            .unwrap();
        } else {
            write!(code, "r[{d}]={expr};").unwrap();
        }
        if !prepare.is_empty() {
            code.push_str("ty_clear_scratch(&s->heap);");
        }
        Ok(code)
    }
}
