//! Type expressions are checked by the ordinary compiler in an isolated registry.
//! Derived shapes live only in this pass. No registry ID escapes into runtime IR.
use super::*;
use bumpalo::Bump;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use tyle_vm::{Frame, Limits, Runtime, Slot, Vm};

type Group<'a> = Vec<Token<'a>>;
fn pure(t: Token) -> bool {
    t.attribute == Some(Attribute::Pure)
}
fn query(g: &[Token]) -> bool {
    if g[0].text != "type" {
        return false;
    }
    // Parentheses in tuple and function types are not calls.
    let call = |p: &[Token]| {
        let head = p[0].text;
        p[1].text == "("
            && head != "fn"
            && (head == ">" || head.as_bytes().first().is_some_and(|&b| ident(b)))
    };
    g.windows(2).any(call)
}
fn tokens<'a>(src: &'a str, span: Span) -> Result<Group<'a>> {
    let mut v = lex(src)?;
    v.pop();
    for t in &mut v {
        t.span = span;
    }
    Ok(v)
}
fn failure(span: Span) -> Diagnostic {
    diag("E224", "compile-time type evaluation failed", span)
}

pub(super) fn evaluate<'a>(groups: &mut Vec<Group<'a>>, arena: &'a Bump) -> Result<()> {
    let mut staged = BTreeSet::new();
    let mut deps: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut queue = vec!["with_field"];
    let mut transforms = false;
    for g in groups.iter() {
        if g[1].text == "with_field" {
            return Err(diag("E102", "reserved type constructor", g[1].span));
        }
        if query(g) {
            transforms |= g
                .windows(2)
                .any(|w| w[0].text == "with_field" && w[1].text == "(");
        }
        if pure(g[0]) {
            for pair in g.windows(2) {
                if pair[1].text == "(" {
                    deps.entry(pair[0].text).or_default().push(g[1].text);
                    transforms |= pair[0].text == "with_field";
                }
            }
        }
    }
    // A function constructing a layout, and every pure caller of it, is
    // available only during staging. Ordinary pure functions keep a runtime body.
    while let Some(name) = queue.pop() {
        if staged.insert(name)
            && let Some(v) = deps.remove(name)
        {
            queue.extend(v)
        }
    }
    let constants = groups
        .iter()
        .filter(|g| g[0].text == "const")
        .map(|g| g[1].text)
        .collect::<BTreeSet<_>>();
    let mut count = 0;
    for i in 0..groups.len() {
        let g = &groups[i];
        let from_constant = g[0].text == "type" && g.len() == 5 && constants.contains(g[3].text);
        if !from_constant && !query(g) {
            continue;
        }
        count += 1;
        if count > 32 {
            return Err(limit(g[0].span));
        }
        if g.len() < 5 || g[2].text != "=" {
            return Err(failure(g[0].span));
        }
        groups[i] = stage(groups, Some(g), arena, transforms)?;
    }
    if staged.len() > 1 {
        stage(groups, None, arena, transforms)?;
    }
    groups.retain(|g| !pure(g[0]) || !staged.contains(g[1].text));
    Ok(())
}

// Only module constants can determine a type layout. Evaluate a reference
// through the usual checked constant machinery, once per distinct length.
pub(super) fn array_lengths<'a>(
    groups: &[Group<'a>],
    arena: &'a Bump,
) -> Result<BTreeMap<String, usize>> {
    let mut needed = BTreeSet::new();
    for g in groups {
        let mut angles = Vec::new();
        for (i, t) in g.iter().enumerate().skip(1) {
            match t.text {
                "<" => angles.push(
                    g[i - 1].text == "Array"
                        || (i >= 2 && g[i - 1].text == "::" && g[i - 2].text == "Array"),
                ),
                ">" if g[i - 1].text != "-" => {
                    angles.pop();
                }
                "," if angles.last() == Some(&true)
                    && g.get(i + 2).is_some_and(|x| x.text == ">") =>
                {
                    needed.insert(g[i + 1].text);
                }
                ";" if g.get(i + 2).is_some_and(|x| x.text == "]") => {
                    needed.insert(g[i + 1].text);
                }
                _ => {}
            }
        }
    }
    let mut lengths = BTreeMap::new();
    for g in groups
        .iter()
        .filter(|g| g[0].text == "const" && needed.remove(g[1].text))
    {
        let name = g[1];
        if lengths.len() >= 32 {
            return Err(limit(name.span));
        }
        let mut wrapper = tokens("const size = placeholder;", name.span)?;
        wrapper[3] = name;
        let value = stage(groups, Some(&wrapper), arena, false)?;
        let length = value[0].text.parse().map_err(|_| failure(name.span))?;
        lengths.insert(name.text.to_owned(), length);
    }
    Ok(lengths)
}

fn stage<'a>(
    groups: &[Group<'a>],
    expr: Option<&Group<'a>>,
    arena: &'a Bump,
    transforms: bool,
) -> Result<Group<'a>> {
    let span = expr.map_or(Span::default(), |g| g[3].span);
    let invalid = || failure(span);
    let mut defs = vec![];
    // Omit unrelated declarations that depend on the alias being computed.
    let mut needed = BTreeSet::new();
    let mut work: Vec<_> = expr.map_or_else(
        || {
            groups
                .iter()
                .filter(|g| pure(g[0]))
                .map(|g| g[1].text)
                .collect()
        },
        |g| g[3..].iter().map(|t| t.text).collect(),
    );
    let mut by_name: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for g in groups {
        by_name.entry(g[1].text).or_default().push(g);
    }
    while let Some(n) = work.pop() {
        if needed.insert(n)
            && let Some(items) = by_name.get(n)
        {
            for item in items {
                work.extend(item[2..].iter().map(|t| t.text));
            }
        }
    }
    let mut budget = 16384usize;
    for g in groups {
        if !needed.remove(g[1].text)
            || !(pure(g[0]) || matches!(g[0].text, "struct" | "enum" | "type" | "opaque" | "const"))
            || query(g)
        {
            continue;
        }
        for t in g {
            budget = budget
                .checked_sub(t.text.len() + 1)
                .ok_or_else(|| limit(t.span))?;
        }
        defs.push(g.clone());
    }
    if transforms {
        defs.push(tokens(
            "import fn with_field(base:type,key:str,field:type)->type;",
            span,
        )?);
        for i in 0..32 {
            let mut d = tokens("opaque placeholder;", span)?;
            d[1].text = arena.alloc_str(&format!("_shape${i}"));
            defs.push(d);
        }
    }
    let length = expr.is_some_and(|g| g[0].text == "const");
    if let Some(g) = expr {
        let mut wrapper = tokens(
            if length {
                "fn entry()->i64{return"
            } else {
                "fn entry()->type{return"
            },
            span,
        )?;
        wrapper[0].attribute = Some(Attribute::Pure);
        wrapper[1].text = "_stage$entry";
        let body = &g[3..g.len() - 1];
        if body.iter().any(|t| matches!(t.text, "{" | "}" | ";")) || body.len() > 4096 {
            return Err(invalid());
        }
        wrapper.extend_from_slice(body);
        wrapper.extend(tokens(";}", span)?);
        defs.push(wrapper);
    }
    let Checked { types, ir, .. } = expand::expand_prepared(
        defs,
        Registry::default(),
        arena,
        Token::new("", span),
        transforms,
        Default::default(),
        None,
    )?;
    let m = crate::constants::fold(verify_with(types, ir).map_err(|_| invalid())?)?;
    let Some(g) = expr else { return Ok(vec![]) };
    let m = VerifiedModule::from_ir(m);
    let mut slots = [Slot::default(); 1024];
    let mut frames = [Frame::default(); 16];
    let mut vm = Vm::new(&m, &mut slots, &mut frames);
    vm.runtime = Runtime::new(Limits {
        objects: 64,
        bytes: 65536,
        ..Limits::default()
    });
    let types = m.registry();
    let mut shapes = BTreeMap::new();
    for t in types.declarations() {
        if let Some(Kind::Struct(v)) = types.descriptor(t).map(|d| &d.kind) {
            shapes.insert(t, v.fields.clone());
        }
    }
    let data = Arc::new(Mutex::new(shapes));
    if transforms {
        let available = (0..32)
            .map(|i| types.lookup(&format!("_shape${i}")).ok_or_else(invalid))
            .collect::<Result<Vec<_>>>()?;
        let table = data.clone();
        let available_ids = available.clone();
        let mut next = available.into_iter();
        vm.runtime.grant(
            "with_field",
            &[Type::Type, Type::Str, Type::Type],
            Type::Type,
            16,
            move |h, a| {
                let [Value::Type(base), key, Value::Type(field)] = *a else {
                    return Err(Trap::SignatureMismatch);
                };
                let key = h.as_str(key)?;
                if key.is_empty()
                    || key.len() > 256
                    || !ident(key.as_bytes()[0])
                    || !key.bytes().all(|c| ident(c) || c.is_ascii_digit())
                    || keyword(key)
                    || builtin(key).is_some()
                {
                    return Err(Trap::Decode);
                }
                let mut map = table.lock().map_err(|_| Trap::HostError)?;
                let mut fields = map.get(&base).ok_or(Trap::SignatureMismatch)?.clone();
                if let Some((_, t)) = fields.iter_mut().find(|(name, _)| name == key) {
                    *t = field;
                } else {
                    fields.push((key.into(), field));
                }
                if let Some((&id, _)) = map
                    .iter()
                    .find(|(id, v)| available_ids.contains(id) && **v == fields)
                {
                    return Ok(Value::Type(id));
                }
                let id = next.next().ok_or(Trap::HeapLimit)?;
                map.insert(id, fields);
                Ok(Value::Type(id))
            },
        );
    }
    let evaluated = vm.call("_stage$entry", &[], 4096);
    if length && let Ok(Value::I64(n)) = evaluated {
        return Ok(vec![Token::new(arena.alloc_str(&n.to_string()), span)]);
    }
    let Ok(Value::Type(out)) = evaluated else {
        return Err(invalid());
    };
    let name = types.name(out);
    if name.starts_with("_shape$") {
        let mut group = vec![Token::new("struct", g[0].span), g[1], Token::new("{", span)];
        let table = data.lock().map_err(|_| invalid())?;
        for (field, t) in table.get(&out).ok_or_else(invalid)? {
            if types.name(*t).starts_with("_shape$") {
                return Err(invalid());
            }
            group.extend([
                Token::new(arena.alloc_str(field), span),
                Token::new(":", span),
            ]);
            group.extend(type_tokens(types.name(*t), span, arena)?);
            group.push(Token::new(",", span));
        }
        group.push(Token::new("}", span));
        Ok(group)
    } else {
        let mut group = g[..3].to_vec();
        group.extend(type_tokens(name, span, arena)?);
        group.push(g[g.len() - 1]);
        Ok(group)
    }
}
fn type_tokens<'a>(name: &str, span: Span, arena: &'a Bump) -> Result<Group<'a>> {
    let text = arena.alloc_str(name);
    if name.contains('<') || name.starts_with("fn(") {
        tokens(text, span)
    } else {
        Ok(vec![Token::new(text, span)])
    }
}
