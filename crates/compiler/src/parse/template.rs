//! Early checks on template definitions, before any specialization. Only
//! diagnose facts independent of substitutions. The concrete body pass still
//! resolves overloads, member access, destructuring and contextual literals.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn literal(text: &str) -> Option<Type> {
    match text {
        "true" | "false" => Some(Type::Bool),
        s if s.starts_with('"') || s.starts_with("r\"") || s.starts_with("r#") => Some(Type::Str),
        s if s.starts_with("b\"") => Some(Type::Bytes),
        _ => None,
    }
}

// Keep direct, positional calls with simple primitive parameters cheap to
// check. Defaults, named arguments and dependent calls use normal lowering.
pub(super) fn concrete_inputs<'a>(items: &[Vec<Token<'a>>]) -> BTreeMap<&'a str, Vec<Type>> {
    let mut result = BTreeMap::new();
    for item in items {
        let mut t = item.as_slice();
        if t[0].text == "import" {
            t = &t[1..];
        }
        if t.first().is_none_or(|x| x.text != "fn") || t.get(2).is_none_or(|x| x.text != "(") {
            continue;
        }
        let mut params = vec![];
        let mut rest = &t[3..];
        loop {
            if let [close, ..] = rest
                && close.text == ")"
            {
                result.insert(t[1].text, params);
                break;
            }
            let [_, colon, ty, tail @ ..] = rest else {
                break;
            };
            let Some(ty) = builtin(ty.text) else { break };
            if colon.text != ":" {
                break;
            }
            params.push(ty);
            rest = if tail.first().is_some_and(|t| t.text == ",") {
                &tail[1..]
            } else {
                tail
            };
        }
    }
    result
}

pub(super) fn check<'a>(
    tokens: &[Token<'a>],
    sig: &lower::generic::Signature,
    globals: &BTreeSet<String>,
    concrete: &BTreeMap<&str, Vec<Type>>,
) -> Result<()> {
    let start = expand::body_start(tokens).ok_or_else(|| syntax(tokens[0].span))?;
    let mut names = BTreeMap::new();
    for (n, t) in sig.labels.iter().zip(&sig.inputs) {
        if names.insert(n.as_str(), builtin(t)).is_some() {
            return Err(diag("E200", "duplicate parameter", tokens[1].span));
        }
    }
    let mut scopes = vec![names];
    let mut patterns = BTreeSet::new();
    let body = &tokens[start + 1..];
    // In patterns and lambda heads an identifier can introduce a new local.
    // Defer ambiguous names to the specialization pass.
    for (i, t) in body.iter().enumerate() {
        if !ident(t.text.as_bytes()[0]) {
            continue;
        }
        let prev = if i == 0 { "{" } else { body[i - 1].text };
        if matches!(prev, "|" | "for" | "[" | "(" | ",")
            || body
                .get(i + 1)
                .is_some_and(|n| matches!(n.text, "=>" | "|" | "in"))
        {
            patterns.insert(t.text);
        }
    }
    let known = |name: &str| {
        builtin(name).is_some()
            || keyword(name)
            || intrinsic(name)
            || matches!(name, "select" | "with_field" | "void" | "_" | "fn")
            || globals.contains(name)
            || sig.vars.iter().any(|v| v == name)
            || name.contains("::")
            || name.contains('#')
    };
    // Simple unknown types in the signature never depend on the concrete
    // arguments. Nested type expressions are resolved by specialization.
    for ty in sig.inputs.iter().chain([&sig.result]) {
        if !ty.is_empty() && ty.bytes().all(|b| ident(b) || b.is_ascii_digit()) && !known(ty) {
            return Err(diag(
                "E201",
                "unknown type in generic signature",
                tokens[1].span,
            ));
        }
    }
    for (i, t) in body.iter().enumerate() {
        let at = |offset: usize| body.get(i + offset).map_or("", |t| t.text);
        let prev = if i == 0 { "{" } else { body[i - 1].text };
        match t.text {
            "{" => {
                if scopes.len() > DEPTH {
                    return Err(limit(t.span));
                }
                scopes.push(BTreeMap::new());
            }
            "}" => {
                scopes.pop();
            }
            "let" | "const" => {
                let j = 1 + usize::from(at(1) == "mut");
                if matches!(at(j + 1), ":" | "=")
                    && let Some(n) = body.get(i + j).filter(|n| ident(n.text.as_bytes()[0]))
                {
                    let ty = if at(j + 1) == ":" {
                        builtin(at(j + 2))
                    } else {
                        None
                    };
                    if n.text != "_"
                        && scopes
                            .last_mut()
                            .ok_or_else(|| syntax(t.span))?
                            .insert(n.text, ty)
                            .is_some()
                    {
                        return Err(diag("E200", "duplicate binding", n.span));
                    }
                }
            }
            _ => {}
        }
        let local = |name: &str| scopes.iter().rev().find_map(|s| s.get(name)).copied();
        if ident(t.text.as_bytes()[0])
            && !matches!(prev, "." | "::" | "'" | "#")
            && (at(1) == "("
                || at(1) == "::" && at(2) == "<"
                || matches!(prev, "return" | "=" | "{") && matches!(at(1), ";" | "}"))
            && !known(t.text)
            && local(t.text).is_none()
            && !patterns.contains(t.text)
        {
            return Err(Diagnostic {
                span: t.span,
                code: "E201",
                message: format!("unknown name `{}` in generic definition", t.text).into(),
            });
        }
        if at(1) == "("
            && !matches!(prev, "." | "::")
            && local(t.text).is_none()
            && !patterns.contains(t.text)
            && let Some(params) = concrete.get(t.text)
        {
            let mut cursor = 2;
            let mut count = 0;
            // Only consume single-token arguments. Encountering a complex
            // expression transfers the rest of this call to specialization.
            loop {
                if at(cursor) == ")" {
                    if count != params.len() {
                        return Err(diag("E203", "wrong number of arguments", t.span));
                    }
                    break;
                }
                if !matches!(at(cursor + 1), "," | ")") {
                    break;
                }
                let arg = at(cursor);
                if let Some(&ty) = params.get(count)
                    && (literal(arg).is_some_and(|actual| actual != ty)
                        || arg.starts_with(|c: char| c.is_ascii_digit()) && !ty.is_numeric())
                {
                    return Err(diag(
                        "E202",
                        "argument type mismatch",
                        body[i + cursor].span,
                    ));
                }
                count += 1;
                cursor += 1 + usize::from(at(cursor + 1) == ",");
            }
        }
        if !matches!(
            prev,
            "return" | "=" | "{" | "(" | "," | ";" | "if" | "while"
        ) {
            continue;
        }
        let fixed = |s: &str| {
            literal(s).or_else(|| {
                if patterns.contains(s) {
                    None
                } else {
                    local(s).flatten()
                }
            })
        };
        let mismatch = || diag("E202", "incompatible types in generic definition", t.span);
        if matches!(at(1), ";" | "}") {
            let expected =
                if prev == "return" && scopes.len() == 1 || (at(1) == "}" && i + 2 == body.len()) {
                    builtin(&sig.result)
                } else if prev == "=" && i >= 4 && body[i - 3].text == ":" {
                    builtin(body[i - 2].text)
                } else {
                    None
                };
            if let Some(expected) = expected
                && (fixed(t.text).is_some_and(|actual| actual != expected)
                    || t.text.starts_with(|c: char| c.is_ascii_digit()) && !expected.is_numeric())
            {
                return Err(mismatch());
            }
        }
        if matches!(at(1), "+" | "-" | "*" | "/" | "%") && matches!(at(3), ";" | "}" | ")" | ",") {
            let a = fixed(t.text);
            let b = fixed(at(2));
            if a == Some(Type::Bool)
                || b == Some(Type::Bool)
                || a.zip(b)
                    .is_some_and(|(x, y)| x != y || !x.is_numeric() && at(1) != "+")
            {
                return Err(mismatch());
            }
        }
    }
    Ok(())
}
