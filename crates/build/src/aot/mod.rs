//! Lower verified register IR to resumable C functions. Only integer IDs and
//! escaped byte strings reach C source; user names are never C identifiers.
use std::fmt::Write;
use tyle_compiler::Diagnostic;
use tyle_ir::*;
mod ffi;
mod json;
mod numeric;
mod reflection;
mod rust;
pub(super) use ffi::Bindings;

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: "E410",
        message: message.into().into(),
        span,
    }
}
fn bytes(data: &[u8]) -> String {
    let mut s = String::from("\"");
    for b in data {
        write!(s, "\\{b:03o}").unwrap();
    }
    s.push('"');
    s
}
fn args(regs: &[Reg]) -> String {
    if regs.is_empty() {
        return "0,NULL".into();
    }
    let values = regs
        .iter()
        .map(|r| format!("r[{r}]"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{},(TyValue[]){{{values}}}", regs.len())
}

pub(super) struct Program {
    pub(super) rust: Option<String>,
    entry: String,
    functions: Vec<String>,
    case: [bool; 2],
}

pub(super) fn emit(
    module: &VerifiedModule,
    routes: &[String],
    fuel: u64,
    bindings: &mut Bindings,
    exports: Option<&[String]>,
    namespace: &[u8],
    mappings: &[(String, String)],
) -> Result<Program, Diagnostic> {
    let types = module.registry();
    let abi = ffi::Abi {
        types,
        records: &bindings.records,
        handles: &bindings.handles,
    };
    bindings.helpers = abi.helpers().map_err(|msg| error(Span::default(), msg))?;
    let fs = module.functions();
    let find = |name: &str| fs.iter().position(|f| &*f.name == name);
    let mut public = Vec::new();
    if let Some(names) = exports {
        if names.is_empty() {
            public.extend(
                fs.iter()
                    .enumerate()
                    .filter(|(_, f)| types.is_public(&f.name))
                    .map(|(i, _)| i),
            );
        } else {
            for name in names {
                let id = find(name)
                    .filter(|id| types.is_public(name) && !public.contains(id))
                    .ok_or_else(|| {
                        error(
                            Span::default(),
                            format!("expected unique public export {name}"),
                        )
                    })?;
                public.push(id);
            }
        }
        if public.is_empty() {
            return Err(error(Span::default(), "Rust bindings require a pub fn"));
        }
        bindings.rust = Some(
            rust::Bridge::new(mappings, bindings.handles.keys().cloned().collect())
                .map_err(|e| error(Span::default(), e))?,
        );
    }
    let main = find("main").filter(|_| exports.is_none());
    if main.is_none() && routes.is_empty() && public.is_empty() {
        return Err(error(Span::default(), "AOT requires main() or --route"));
    }
    let mut roots = public.clone();
    if let Some(bridge) = &mut bindings.rust {
        for &id in &public {
            bridge
                .prepare(module, id)
                .map_err(|msg| error(fs[id].code[0].span, msg))?;
        }
        bridge.add_roots(&mut roots);
    }
    if let Some(id) = main {
        if fs[id].params != 0 {
            return Err(error(Span::default(), "expected main()"));
        }
        roots.push(id);
    }
    let mut table = String::from("static const TyRoute ty_routes[]={\n");
    for route in routes {
        let bad = || {
            error(
                Span::default(),
                format!(
                    "expected public producer() or producer(i64) and handler(message) -> i64 for route {route}"
                ),
            )
        };
        let (a, b) = route.split_once(':').ok_or_else(bad)?;
        if !types.is_public(a) || !types.is_public(b) {
            return Err(bad());
        }
        let (p, h) = (find(a).ok_or_else(bad)?, find(b).ok_or_else(bad)?);
        let (_, params, message) = module.signature(p).unwrap();
        let (_, inputs, result) = module.signature(h).unwrap();
        if !matches!(params, [] | [Type::I64]) || inputs != [message] || result != Type::I64 {
            return Err(bad());
        }
        if !types.is_sendable(message) {
            return Err(error(
                fs[p].code[0].span,
                format!("{} is not Sendable", types.name(message)),
            ));
        }
        writeln!(table, "{{{p},{h},{}}},", params.len()).unwrap();
        roots.extend([p, h]);
    }
    writeln!(table, "}};\n#define TY_ROUTE_COUNT {}", routes.len()).unwrap();
    let mut case = [false; 2];
    let mut used = vec![false; fs.len()];
    while let Some(i) = roots.pop() {
        if std::mem::replace(&mut used[i], true) {
            continue;
        }
        for ins in &fs[i].code {
            if let Op::Native(_, Native::Defer(name, params, result), _) = &ins.op
                && let Some(symbol) = bindings.imports.get(name)
                && !bindings.cleanups.contains_key(name)
            {
                let args: Vec<_> = (0..params.len()).collect();
                let body = abi
                    .c_call(symbol, params, *result, &args, None)
                    .map_err(|msg| error(ins.span, msg))?;
                bindings
                    .cleanups
                    .insert(name.clone(), (bindings.cleanups.len(), body));
            }
            if let Some(bridge) = &mut bindings.rust {
                let mut register = |op: &Native| -> Result<(), Diagnostic> {
                    match op {
                        Native::Provider(t, _) => bridge
                            .provider(types, *t)
                            .map_err(|msg| error(ins.span, msg)),
                        Native::Host(name, ..) | Native::Defer(name, ..)
                            if bindings.imports.contains_key(name) =>
                        {
                            Ok(())
                        }
                        Native::Suspend(name, ..) | Native::Start(name, ..)
                            if bindings.imports.contains_key(name) =>
                        {
                            Err(error(
                                ins.span,
                                format!("suspending import {name} cannot use a C binding"),
                            ))
                        }
                        Native::Host(name, params, result)
                        | Native::Defer(name, params, result)
                        | Native::Suspend(name, params, result)
                        | Native::Start(name, params, result) => bridge
                            .import(
                                types,
                                name,
                                params,
                                *result,
                                matches!(op, Native::Suspend(..) | Native::Start(..)),
                            )
                            .map_err(|msg| error(ins.span, msg)),
                        _ => Ok(()),
                    }
                };
                match &ins.op {
                    Op::Native(_, op, _) => register(op)?,
                    Op::Select(cases, _) => {
                        for case in cases {
                            register(&case.import)?;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(bridge) = &mut bindings.rust {
                bridge.add_roots(&mut roots);
            }
            match ins.op {
                Op::Native(_, Native::Library(Library::Lower), _) => case[0] = true,
                Op::Native(_, Native::Library(Library::Upper), _) => case[1] = true,
                Op::Call(_, id, _) | Op::Spawn(id, _) | Op::Fork(_, id, _) => roots.push(id),
                _ => {}
            }
        }
    }
    if let Some(bridge) = &mut bindings.rust {
        // Propagate effects through cycles and spawned functions. A pure
        // export should be callable without constructing the module's host.
        let mut callers = vec![Vec::new(); fs.len()];
        let mut pending = Vec::new();
        for (i, f) in fs.iter().enumerate().filter(|(i, _)| used[*i]) {
            for ins in &f.code {
                match ins.op {
                    Op::Call(_, callee, _) | Op::Spawn(callee, _) | Op::Fork(_, callee, _) => {
                        callers[callee].push(i)
                    }
                    Op::Native(_, Native::Host(ref name, ..) | Native::Defer(ref name, ..), _)
                        if !bindings.imports.contains_key(name) =>
                    {
                        pending.push((i, rust::HOST))
                    }
                    Op::Native(_, Native::Provider(..), _) => pending.push((i, rust::PROVIDERS)),
                    Op::Native(_, Native::Action, _) => pending.push((i, rust::ACTIONS)),
                    Op::Native(_, Native::Suspend(..) | Native::Start(..), _) | Op::Select(..) => {
                        pending.push((i, rust::HOST | rust::ASYNC))
                    }
                    _ => {}
                }
            }
        }
        let mut effect = vec![0; fs.len()];
        while let Some((i, level)) = pending.pop() {
            if effect[i] & level != level {
                effect[i] |= level;
                pending.extend(callers[i].iter().map(|&caller| (caller, level)));
            }
        }
        bridge
            .callback_exports(module, &effect)
            .map_err(|msg| error(Span::default(), msg))?;
        for id in public {
            bridge
                .export(module, id, effect[id])
                .map_err(|msg| error(fs[id].code[0].span, msg))?;
        }
    }
    let mut out = json::emit(types, fs, &used);
    reflection::emit(&mut out, types, fs, &used);
    writeln!(
        out,
        "TY_API uint64_t ty_budget(void){{return UINT64_C({fuel});}}"
    )
    .unwrap();
    out.push_str("#ifndef TY_SPLIT\nstatic\n#endif\nconst char *const ty_names[]={\n");
    for n in 0..=u16::MAX {
        let Some(t) = types.decode_type(n.into()) else {
            break;
        };
        writeln!(out, "{},", bytes(types.name(t).as_bytes())).unwrap();
    }
    out.push_str("};\n");
    if !routes.is_empty() {
        out.push_str(&include_str!("message.h").replace("// ROUTES", &table));
    }
    let mut dispatch =
        String::from("TY_API void ty_step(TyIsolate *s,TyFrame *f){switch(f->fn){\n");
    out.push_str("TY_API size_t ty_regs(size_t fn){switch(fn){\n");
    for (i, f) in fs.iter().enumerate().filter(|(i, _)| used[*i]) {
        writeln!(out, "case {i}: return {};", f.regs.len()).unwrap();
    }
    out.push_str("default: abort();}}\n");
    let mut functions = Vec::new();
    for (id, f) in fs.iter().enumerate().filter(|(i, _)| used[*i]) {
        writeln!(dispatch, "case {id}: ty_fn_{id}(s,f); return;").unwrap();
        writeln!(out, "TY_API void ty_fn_{id}(TyIsolate *, TyFrame *);").unwrap();
        let mut out = String::new();
        writeln!(
            out,
            "TY_API void ty_fn_{id}(TyIsolate *s, TyFrame *f){{ TyValue *r=f->r;"
        )
        .unwrap();
        if let Some(bridge) = &bindings.rust {
            bridge.callback_entry(id, f, &mut out);
        }
        out.push_str("for(;;)switch(f->pc){\n");
        for (pc, ins) in f.code.iter().enumerate() {
            let code = lower(module, f, pc, &ins.op, bindings)
                .map_err(|msg| error(ins.span, format!("{}: {msg}", f.name)))?;
            writeln!(out, "case {pc}: {{ty_tick(s,{}); {code} }}", ins.span.start).unwrap();
        }
        out.push_str("default:abort();}}\n");
        functions.push(out);
    }
    out.push_str(&dispatch);
    out.push_str("default:abort();}}\n");
    if let Some(i) = main {
        out.push_str(
            "#ifndef TY_NO_MAIN\nint main(void){TyIsolate *s=ty_isolate_new();if(!s)return 2;\n",
        );
        writeln!(out, "int rc=ty_main_call(s,{i});").unwrap();
        out.push_str(
            r#"if(rc)fprintf(stderr,"%s at byte %zu\n",s->error,s->offset);
else { TyValue v=s->result;
"#,
        );
        match fs[i].result {
            t if types.lookup("void") == Some(t) => {}
            Type::Bool => out.push_str("puts(v.bits?\"true\":\"false\");"),
            Type::Str | Type::Atom | Type::Bytes => {
                out.push_str("fwrite(v.obj->text,1,v.obj->size,stdout);putchar(10);")
            }
            Type::Type => out.push_str("puts(ty_names[v.bits]);"),
            Type::F32 => out.push_str("printf(\"%.9g\\n\",(double)ty_f32(v));"),
            Type::F64 => out.push_str("printf(\"%.17g\\n\",ty_f64(v));"),
            t @ Type::Named(_) => {
                writeln!(out, "puts({});", bytes(types.name(t).as_bytes())).unwrap()
            }
            t if t.integer_bounds().unwrap().0 == 0 => {
                out.push_str("printf(\"%\" PRIu64 \"\\n\",v.bits);")
            }
            _ => out.push_str("printf(\"%\" PRId64 \"\\n\",(int64_t)v.bits);"),
        }
        out.push_str("}ty_isolate_drop(s);return rc;}\n#endif\n");
    }
    let mut program = Program {
        entry: out,
        functions,
        rust: None,
        case,
    };
    let mut cleanups = String::new();
    for (id, body) in bindings.cleanups.values() {
        writeln!(
            cleanups,
            "if(d.id==SIZE_MAX-{id}){{const TyValue *r=d.args;(void)r;{body}return true;}}"
        )
        .unwrap();
    }
    if let Some(bridge) = &mut bindings.rust {
        bridge
            .finish(&mut program, namespace, &cleanups)
            .map_err(|e| error(Span::default(), e))?;
    } else if !cleanups.is_empty() {
        writeln!(program.entry, "TY_API bool ty_dispatch_cleanup(TyIsolate *s,TyDeferred d){{(void)s;{cleanups}return false;}}").unwrap();
    }
    Ok(program)
}

fn constant_bits(v: Value) -> Result<u64, String> {
    match v {
        Value::Bool(x) => Ok(u64::from(x)),
        Value::Type(t) => Ok(Registry::encode_type(t).into()),
        _ => v.number_bits().ok_or_else(|| "invalid constant".into()),
    }
}

fn lower(
    m: &VerifiedModule,
    f: &Function,
    pc: usize,
    op: &Op,
    bindings: &mut Bindings,
) -> Result<String, String> {
    use Op::*;
    let types = m.registry();
    let tid = |r: Reg| Registry::encode_type(f.regs[r]);
    let next = pc + 1;
    Ok(match *op {
        Const(d, v) => {
            let bits = constant_bits(v)?;
            format!("r[{d}]=ty_num(UINT64_C({bits}));")
        }
        Move(d, a) => format!("r[{d}]=r[{a}];"),
        TypeOf(d, a) => format!("r[{d}]=ty_num({});", tid(a)),
        Binary(d, bin, l, r) => numeric::binary(f.regs[l], d, bin, l, r),
        Neg(d, a) => numeric::negate(f.regs[a], d, a),
        Convert(d, a) => numeric::convert(f.regs[a], f.regs[d], d, a),
        Jump(p) => format!("f->pc={p};continue;"),
        JumpIfFalse(a, p) => format!("if(!r[{a}].bits){{f->pc={p};continue;}}"),
        Call(d, id, ref a) => format!(
            "f->pc={next};ty_enter(s,s->current,{id},{d},{});return;",
            args(a)
        ),
        Spawn(id, ref a) => format!("ty_spawn(s,{id},{});", args(a)),
        Fork(..) => return Err("typed tasks require the register VM".into()),
        Exchange(..) => {
            return Err("bidirectional yield requires the register VM".into());
        }
        Yield(_) => format!("f->pc={next};ty_enqueue(s,s->current);s->yielded=true;return;"),
        Return(a) => format!("ty_return(s,f,r[{a}]);return;"),
        SetField(d, k, v) => format!(
            "{{ TyObject *old=r[{d}].obj; TyValue next=ty_record(s,TY_RECORD,0,old->size,old->fields.data); next.obj->fields.data[{k}]=r[{v}]; r[{d}]=next; }}"
        ),
        Pack(d, tag, ref a) => format!("r[{d}]=ty_record(s,TY_RECORD,{tag},{});", args(a)),
        Is(d, a, tag) => format!("r[{d}]=ty_num(r[{a}].bits=={tag});"),
        Read(d, a, tag, k) => format!(
            "if(r[{a}].bits!={tag})ty_fail(s,\"T008 InvalidVariant\");r[{d}]=r[{a}].obj->fields.data[{k}];"
        ),
        InvalidVariant => "ty_fail(s,\"T008 InvalidVariant\");".into(),
        Native(d, ref op, ref a)
            if bindings.rust.is_some()
                && matches!(
                    op,
                    tyle_ir::Native::Start(..)
                        | tyle_ir::Native::Suspend(..)
                        | tyle_ir::Native::Cancel
                ) =>
        {
            let request = bindings.rust.as_mut().unwrap().request(op, a, d, next)?;
            let cost =
                types.width(f.regs[d]) + a.iter().map(|&r| types.width(f.regs[r])).sum::<usize>();
            format!("ty_debit(s,{cost});{request}")
        }
        Select(ref cases, fallback) if bindings.rust.is_some() => bindings
            .rust
            .as_mut()
            .unwrap()
            .select(types, cases, fallback)?,
        Native(d, ref op, ref a) => native(types, f, d, op, a, bindings)?,
        Select(..) => return Err("select requires an asynchronous host".into()),
    })
}

fn native(
    types: &Registry,
    f: &Function,
    d: Reg,
    op: &Native,
    a: &[Reg],
    bindings: &Bindings,
) -> Result<String, String> {
    use Native::*;
    use tyle_ir::Library as Lib;
    let val = |i: usize| format!("r[{}]", a[i]);
    let x = || val(0);
    let y = || val(1);
    let obj = || format!("{}.obj", x());
    let kind = || types.descriptor(f.regs[a[0]]).map(|d| &d.kind);
    let mut code = String::new();
    let cost = if let Literal(_, b) = op { b.len() } else { 1 };
    write!(code, "ty_debit(s,{cost});").unwrap();
    for (i, r) in a.iter().enumerate() {
        if i == 0
            && (matches!(op, Length | KeyAt | ValueAt | Utf8 | ScalarAt { .. })
                || matches!(op, Get) && !matches!(kind(), Some(Kind::Map(..))))
        {
            continue;
        }
        if matches!(op, Close(..) | ClosureIs(_) | Capture(..))
            || matches!(
                types.descriptor(f.regs[*r]).map(|d| &d.kind),
                Some(Kind::Opaque | Kind::MutRef(_))
            )
        {
            code.push_str("ty_debit(s,1);");
        } else if matches!(
            f.regs[*r],
            Type::Named(_) | Type::Bytes | Type::Str | Type::Atom
        ) {
            write!(code, "ty_debit(s,r[{r}].obj->size);").unwrap();
        }
    }
    if let Defer(name, ..) = op {
        let id = if let Some((id, _)) = bindings.cleanups.get(name) {
            format!("SIZE_MAX-{id}")
        } else if let Some(bridge) = &bindings.rust {
            bridge.import_id(name).to_string()
        } else {
            return Err(format!("unbound deferred import {name}"));
        };
        write!(code, "ty_defer(s,f,{id},{});r[{d}]=ty_num(1);", args(a)).unwrap();
        return Ok(code);
    }
    if let Drain(n) = op
        && (bindings.rust.is_some() || !bindings.cleanups.is_empty())
    {
        return Ok(format!("ty_drain(s,f,{n});r[{d}]=ty_num(0);"));
    }
    if let Some(bridge) = &bindings.rust {
        if let Some(first) = a.first() {
            let t = if let RefNew(t) = op {
                *t
            } else {
                f.regs[*first]
            };
            if let Some(expr) = bridge.cell_call(t, op, a) {
                write!(code, "r[{d}]={expr};").unwrap();
                return Ok(code);
            }
        }
        match op {
            Provider(t, _) => {
                write!(code,"if({}.bits!={})ty_fail(s,\"T004 SignatureMismatch\");r[{d}]=ty_provider(s,{});",x(),Registry::encode_type(*t),bridge.provider_slot(*t)).unwrap();
                return Ok(code);
            }
            Action => {
                write!(code,"r[{d}]=ty_rust_import(s,SIZE_MAX-2,(TyRaw[]){{ty_raw({}),ty_raw({})}});if(!r[{d}].bits)ty_fail(s,\"T009 HeapLimit\");",x(),y()).unwrap();
                return Ok(code);
            }
            _ => {}
        }
    }
    if let Host(name, params, result) = op {
        code.push_str(&bindings.call(types, name, params, *result, a, d)?);
        return Ok(code);
    }
    let type_name = || {
        format!(
            "ty_text(s,(const unsigned char*)ty_names[{0}.bits],strlen(ty_names[{0}.bits]))",
            x()
        )
    };
    let expr = match op {
        TextCases(table) => {
            let o = obj();
            write!(
                code,
                "ty_debit(s,(uint64_t){o}->size*{});",
                table.arms().count()
            )
            .unwrap();
            for (key, value) in table.arms() {
                write!(code,"if({o}->size=={0}&&!memcmp({o}->text,{1},{0}))r[{d}]=ty_num(UINT64_C({2}));else ",key.len(),bytes(key),constant_bits(value)?).unwrap();
            }
            if let Some(value) = table.fallback() {
                write!(code, "r[{d}]=ty_num(UINT64_C({}));", constant_bits(value)?).unwrap();
            } else {
                code.push_str("ty_fail(s,\"T012 Bounds\");");
            }
            return Ok(code);
        }
        Literal(_, b) => format!("ty_text(s,(const unsigned char*){},{})", bytes(b), b.len()),
        Length => format!(
            "ty_num({}->size{})",
            obj(),
            if matches!(kind(), Some(Kind::Map(..))) {
                "/2"
            } else {
                ""
            }
        ),
        Utf8 | Intern | CollectFinish => x(),
        Fields | Variants | Methods => format!(
            "ty_reflect(s,{}.bits,{})",
            x(),
            reflection::property(op).unwrap()
        ),
        Name => type_name(),
        Library(Lib::Format(_)) if f.regs[a[0]] == Type::Type => type_name(),
        Decode(t, _) => {
            let id = Registry::encode_type(*t);
            write!(
                code,
                "if({}.bits!={id})ty_fail(s,\"T004 SignatureMismatch\");",
                x()
            )
            .unwrap();
            format!("ty_json_decode(s,{id},{})", y())
        }
        Encode(_) => format!(
            "ty_json_encode(s,{},{})",
            Registry::encode_type(f.regs[a[0]]),
            x()
        ),
        FromUtf8(_) => format!("ty_utf8(s,{})", x()),
        ScalarAt { reverse } => format!("ty_scalar(s,{},{}.bits,{reverse})", obj(), y()),
        ScalarWidth => {
            write!(
                code,
                "if(!ty_width({}.bits))ty_fail(s,\"T012 Bounds\");",
                x()
            )
            .unwrap();
            format!("ty_num(ty_width({}.bits))", x())
        }
        Library(Lib::End(_, last)) => format!("ty_end(s,{},{last})", obj()),
        Library(Lib::Entry(_)) => format!("ty_entry(s,{},{})", obj(), y()),
        Library(Lib::Insert) => format!("ty_edit(s,{},{},&{})", x(), y(), val(2)),
        Library(Lib::Remove) => format!("ty_edit(s,{},{},NULL)", x(), y()),
        Library(Lib::Contains) if matches!(kind(), Some(Kind::Array(_))) => {
            let mode = match f.regs[a[1]] {
                Type::F32 => 32,
                Type::F64 => 64,
                _ => 0,
            };
            format!("ty_contains(s,{},{},{mode})", obj(), y())
        }
        Library(Lib::Read(t, le)) => numeric::wrap(
            *t,
            format!(
                "ty_read_bytes(s,{},{}.bits,{},{le})",
                obj(),
                y(),
                numeric::width(*t) / 8
            ),
        ),
        Library(Lib::Write(t, le)) => format!(
            "ty_write_bytes(s,{},{}.bits,{},{le},{}.bits)",
            obj(),
            y(),
            numeric::width(*t) / 8,
            val(2)
        ),
        Library(Lib::Find) => format!("ty_num(ty_search(s,{},{}.obj))", obj(), y()),
        Library(Lib::Contains) => format!("ty_num(ty_search(s,{},{}.obj)!=UINT64_MAX)", obj(), y()),
        Library(lib @ (Lib::StartsWith | Lib::EndsWith)) => format!(
            "ty_num(ty_affix({},{}.obj,{}))",
            obj(),
            y(),
            matches!(lib, Lib::EndsWith)
        ),
        Library(Lib::Split(_)) => format!("ty_split_replace(s,{},{}.obj,NULL)", obj(), y()),
        Library(Lib::Replace) => {
            format!("ty_split_replace(s,{},{}.obj,{}.obj)", obj(), y(), val(2))
        }
        Library(lib @ (Lib::Upper | Lib::Lower)) => {
            format!("ty_case(s,{},{})", obj(), matches!(lib, Lib::Upper))
        }
        Library(Lib::Pieces) => format!("ty_join(s,{},NULL)", args(a)),
        Library(Lib::Join) => format!("ty_join(s,{0}->size,{0}->fields.data,{1}.obj)", obj(), y()),
        Library(lib @ (Lib::Trim | Lib::TrimStart | Lib::TrimEnd)) => format!(
            "ty_trim(s,{},{},{})",
            obj(),
            !matches!(lib, Lib::TrimEnd),
            !matches!(lib, Lib::TrimStart)
        ),
        Library(Lib::Format(Format::Debug)) if matches!(f.regs[a[0]], Type::Str | Type::Atom) => {
            format!("ty_quote(s,{})", obj())
        }
        Library(Lib::Format(Format::Hex(n))) => {
            let bits = numeric::width(f.regs[a[0]]);
            write!(code, "char tmp[65];int len=snprintf(tmp,sizeof tmp,\"%0*\" PRIx64,{n},(uint64_t)(uint{bits}_t){}.bits);",x()).unwrap();
            "ty_text(s,(const unsigned char*)tmp,(size_t)len)".into()
        }
        Library(Lib::Format(fmt)) if matches!(f.regs[a[0]], Type::F32 | Type::F64) => {
            let digits = if let Format::Fixed(n) = fmt {
                i32::from(*n)
            } else {
                -1
            };
            format!(
                "ty_format_float(s,{},{},{digits})",
                numeric::value(f.regs[a[0]], a[0]),
                f.regs[a[0]] == Type::F32
            )
        }
        Library(Lib::Format(Format::Display)) if matches!(f.regs[a[0]], Type::Str | Type::Atom) => {
            x()
        }
        Library(Lib::Format(_)) if f.regs[a[0]] == Type::Bool => format!(
            "ty_text(s,(const uint8_t*)({0}.bits?\"true\":\"false\"),{0}.bits?4:5)",
            x()
        ),
        Library(Lib::Format(_)) if f.regs[a[0]].is_integer() => {
            let (fmt, cast) = if f.regs[a[0]].integer_bounds().unwrap().0 == 0 {
                ("PRIu64", "uint64_t")
            } else {
                ("PRId64", "int64_t")
            };
            write!(
                code,
                "char tmp[32];int len=snprintf(tmp,sizeof tmp,\"%\" {fmt},({cast}){}.bits);",
                x()
            )
            .unwrap();
            "ty_text(s,(const unsigned char*)tmp,(size_t)len)".into()
        }
        Narrow(t) => {
            write!(
                code,
                "if({}.bits!={})ty_fail(s,\"T004 SignatureMismatch\");",
                x(),
                Registry::encode_type(*t)
            )
            .unwrap();
            x()
        }
        Library(Lib::Sort) => {
            let Some(Kind::Array(t)) = kind() else {
                unreachable!()
            };
            let mode = match t {
                Type::F32 => 32,
                Type::F64 => 64,
                _ if t.integer_bounds().is_some_and(|(min, _)| min < 0) => 1,
                _ => 0,
            };
            format!("ty_sort(s,{},{mode})", x())
        }
        Library(Lib::Reverse) => format!("ty_slice(s,{},0,{}->size,false,true)", x(), obj()),
        Library(Lib::Slice) => format!(
            "ty_slice(s,{},{}.bits,{}.bits,{},false)",
            x(),
            y(),
            val(2),
            f.regs[a[0]] == Type::Str
        ),
        Concat => format!("ty_concat(s,{},{})", x(), y()),
        Array(_) => format!("ty_record(s,TY_VEC,0,{})", args(a)),
        Map(_) => format!("ty_map_literal(s,{})", args(a)),
        Push | CollectPush => format!("ty_update(s,{},ty_num(0),{})", x(), y()),
        Put => format!("ty_update(s,{},{},{})", x(), y(), val(2)),
        Get | KeyAt | ValueAt => {
            let part = match op {
                KeyAt => 0,
                ValueAt => 1,
                _ => -1,
            };
            format!("ty_get(s,{},{},{part})", x(), y())
        }
        Keys(_) | Library(Lib::Values(_)) => format!(
            "ty_project(s,{},{})",
            x(),
            usize::from(!matches!(op, Keys(_)))
        ),
        Library(Lib::ContainsKey) => format!("ty_num(ty_find({},{})!=SIZE_MAX)", obj(), y()),
        RefProject(out, field) => {
            if bindings
                .rust
                .as_ref()
                .is_some_and(|bridge| bridge.rust_cell(f.regs[a[0]]) || bridge.rust_cell(*out))
            {
                return Err("Rust Rc<RefCell<T>> cannot represent a projected reference".into());
            }
            match field {
                Some(i) => format!("ty_cell_project(s,{},ty_num({i}))", x()),
                None if a.len() == 2 => format!("ty_cell_project(s,{},{})", x(), y()),
                None => x(),
            }
        }
        RefNew(_) => format!("ty_record(s,TY_CELL,0,{})", args(a)),
        RefLoadField(k) | RefStoreField(k) => {
            let bridge = bindings.rust.as_ref().filter(|b| b.rust_cell(f.regs[a[0]]));
            let get = bridge
                .and_then(|b| b.cell_call(f.regs[a[0]], &RefGet, &a[..1]))
                .unwrap_or_else(|| format!("ty_cell_get(s,{})", obj()));
            if a.len() == 1 {
                format!("({get}).obj->fields.data[{k}]")
            } else {
                let set = if let Some(b) = bridge {
                    b.cell_store_field(f.regs[a[0]], a[0])
                } else {
                    format!("ty_cell_set(s,{},next)", obj())
                };
                write!(code,"{{ TyObject *old=({get}).obj; TyValue next=ty_record(s,TY_RECORD,0,old->size,old->fields.data); next.obj->fields.data[{k}]={}; {set}; }}",y()).unwrap();
                "ty_num(1)".into()
            }
        }
        RefGet => format!("ty_cell_get(s,{})", obj()),
        RefSet => {
            write!(code, "ty_cell_set(s,{},{});", obj(), y()).unwrap();
            "ty_num(1)".into()
        }
        RefInsertUnique | RefRemoveValue => format!(
            "ty_cell_edit(s,{},{},{})",
            obj(),
            y(),
            matches!(op, RefRemoveValue)
        ),
        RefPush => {
            write!(
                code,
                "ty_cell_set(s,{},ty_update(s,ty_cell_get(s,{}),ty_num(0),{}));",
                obj(),
                obj(),
                y()
            )
            .unwrap();
            "ty_num(1)".into()
        }
        Close(_, site) => format!("ty_record(s,TY_CLOSURE,{site},{})", args(a)),
        ClosureIs(site) => format!("ty_num({}.bits=={site})", x()),
        Capture(site, k) => {
            write!(
                code,
                "if({}.bits!={site})ty_fail(s,\"T011 InvalidHandle\");",
                x()
            )
            .unwrap();
            format!("{}->fields.data[{k}]", obj())
        }
        Library(lib) => numeric::library(f.regs[a[0]], lib, a, &mut code)?,
        Host(..) | Provider(..) | Action | Suspend(..) | Start(..) | Wait(..) | Cancel
        | Channel(..) | ChannelSend | ChannelClose | CancelTask | ScopeBegin | ScopeEnd
        | TryWait(_) | Recv(_) | Defer(..) | Drain(..) => {
            return Err(format!("unsupported C operation {op:?}"));
        }
    };
    write!(code, "r[{d}]={expr};").unwrap();
    Ok(code)
}

mod build;
pub(super) use build::output;
pub use build::target_width;
