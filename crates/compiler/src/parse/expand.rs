//! Bounded specialization before the ordinary signature and body passes.
use super::*;
use bumpalo::Bump;
use std::collections::{BTreeMap, BTreeSet};
type Tokens<'a> = Vec<Token<'a>>;
type Names<'a> = BTreeMap<&'a str, &'a str>;
type Aliases<'a> = BTreeMap<&'a str, Token<'a>>;
const PRELUDE: &str = "enum Option<T>{Some(T),None} enum Result<T,E>{Ok(T),Err(E)} interface Iterator<T>{fn next()->Option<T>;}";
fn bad(s: Span) -> Diagnostic {
    diag("E220", "invalid generic, alias or module declaration", s)
}
pub(super) fn end(tokens: &[Token], start: usize, left: &str, right: &str) -> Result<usize> {
    let mut depth = 0;
    for (i, t) in tokens.iter().enumerate().skip(start) {
        if t.text == left {
            depth += 1
        }
        if t.text == right {
            if depth == 0 {
                return Err(bad(t.span));
            }
            depth -= 1;
            if depth == 0 {
                return Ok(i);
            }
        }
    }
    Err(bad(tokens[start].span))
}
// Parameter defaults may contain record literals. Only a brace outside
// the parameter list starts the item body.
pub(super) fn body_start(tokens: &[Token]) -> Option<usize> {
    let mut depth = 0usize;
    tokens.iter().position(|t| {
        match t.text {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            "{" if depth == 0 => return true,
            _ => {}
        }
        false
    })
}
pub(super) fn group<'a>(src: &[Token<'a>], arena: &'a Bump) -> Result<Vec<Tokens<'a>>> {
    group_with(src, arena, None)
}
pub(super) fn group_with<'a>(
    src: &[Token<'a>],
    arena: &'a Bump,
    extensions: Option<&extension::Compiler>,
) -> Result<Vec<Tokens<'a>>> {
    let mut groups = vec![];
    let mut i = 0;
    while i < src.len() {
        let mut assertion = None;
        let mut validator = false;
        if src[i].text == "#"
            && src
                .get(i + 2)
                .is_some_and(|n| matches!(n.text, "implements" | "validate"))
        {
            if src[i + 1].text != "[" || src.get(i + 3).is_none_or(|v| v.text != "(") {
                return Err(syntax(src[i].span));
            }
            let close = end(src, i + 3, "(", ")")?;
            validator = src[i + 2].text == "validate";
            if close <= i + 4
                || validator && close != i + 5
                || src.get(close + 1).is_none_or(|t| t.text != "]")
                || src
                    .get(close + 2)
                    .is_none_or(|t| !matches!(t.text, "struct" | "enum"))
            {
                return Err(syntax(src[i].span));
            }
            assertion = Some(&*arena.alloc_slice_copy(&src[i + 4..close]));
            i = close + 2;
        }
        let (marker, cases) = if src[i].text == "#"
            && src
                .get(i + 2)
                .is_some_and(|t| matches!(t.text, "test" | "ignore" | "case"))
        {
            let (attr, cases) = cases::prefix(src, &mut i)?;
            (Some(attr), cases)
        } else {
            (attribute::prefix_with(src, &mut i, extensions)?, vec![])
        };
        let public = src[i].text == "pub";
        if public {
            if marker == Some(Attribute::Trailing)
                || src
                    .get(i + 1)
                    .is_none_or(|t| !matches!(t.text, "fn" | "const"))
                || src.get(i + 3).is_some_and(|t| t.text == "<")
            {
                return Err(diag(
                    "E238",
                    "pub requires a concrete function or constant",
                    src[i].span,
                ));
            }
            i += 1;
        }
        let first = src[i];
        if matches!(marker, Some(Attribute::Extension(_) | Attribute::Sendable))
            && !(matches!(marker, Some(Attribute::Extension(_))) && first.text == "struct")
            && (first.text != "fn" || src.get(i + 2).is_none_or(|t| t.text != "("))
        {
            return Err(attribute::misplaced(first.span));
        }
        if matches!(
            marker,
            Some(Attribute::Test { .. } | Attribute::TestTemplate { .. })
        ) && (first.text != "fn" || src.get(i + 2).is_none_or(|t| t.text != "("))
        {
            return Err(diag(
                "E256",
                "#[test] requires a concrete function",
                first.span,
            ));
        }
        if first.text == "const" && marker.is_some() {
            return Err(attribute::misplaced(first.span));
        }
        let e = match first.text {
            "const" => {
                let mut end_index = i + 1;
                while let Some(token) = src.get(end_index) {
                    match token.text {
                        ";" => break,
                        "{" => end_index = end(src, end_index, "{", "}")?,
                        _ => {}
                    }
                    end_index += 1;
                }
                if end_index >= src.len() {
                    return Err(syntax(first.span));
                }
                end_index
            }
            "import" | "type" | "opaque" => src[i..]
                .iter()
                .position(|t| t.text == ";")
                .map(|j| i + j)
                .ok_or_else(|| bad(first.span))?,
            "interface" | "impl" | "module" | "fn" | "enum" | "struct" => {
                let start = body_start(&src[i..])
                    .map(|j| i + j)
                    .ok_or_else(|| syntax(first.span))?;
                end(src, start, "{", "}")?
            }
            _ => return Err(syntax(first.span)),
        };
        if e < i + 2 {
            return Err(bad(first.span));
        }
        let mut item = src[i..=e].to_vec();
        item[0] = first;
        item[0].public |= public;
        item[0].attribute = marker;
        item[0].assertion = assertion;
        item[0].validates = validator;
        if first.text == "fn" {
            attribute::parameters(&mut item)?;
        }
        if matches!(first.text, "interface" | "impl") {
            let concrete = first.text == "impl";
            let open = item
                .iter()
                .position(|token| token.text == "{")
                .ok_or_else(|| syntax(first.span))?;
            let mut body = item[..=open].to_vec();
            let mut j = open + 1;
            while j < item.len() - 1 {
                let span = item[j].span;
                let marker = attribute::prefix(&item, &mut j)?;
                let public = concrete && item.get(j).is_some_and(|t| t.text == "pub");
                if public {
                    j += 1;
                }
                if !matches!(marker, None | Some(Attribute::NoSuspend))
                    && !(concrete
                        && matches!(marker, Some(Attribute::Trailing | Attribute::Suspend)))
                {
                    return Err(attribute::misplaced(span));
                }
                let imported = concrete && item.get(j).is_some_and(|t| t.text == "import");
                if (imported && marker == Some(Attribute::Trailing))
                    || (!imported && marker == Some(Attribute::Suspend))
                {
                    return Err(attribute::misplaced(span));
                }
                if item
                    .get(j + usize::from(imported))
                    .is_none_or(|token| token.text != "fn")
                {
                    return Err(syntax(span));
                }
                let has_body = concrete && !imported;
                let start = if has_body {
                    body_start(&item[j..])
                } else {
                    item[j..].iter().position(|token| token.text == ";")
                }
                .map(|at| at + j)
                .ok_or_else(|| syntax(span))?;
                let last = if has_body {
                    end(&item, start, "{", "}")?
                } else {
                    start
                };
                let mut method = item[j..=last].to_vec();
                method[0].attribute = marker;
                method[0].public |= public;
                if has_body {
                    attribute::parameters(&mut method)?;
                }
                body.extend(method);
                j = last + 1;
            }
            body.push(*item.last().unwrap());
            item = body;
        }
        if first.text != "module"
            && let Some((_, t)) = item.iter().enumerate().find(|(i, t)| {
                t.text == "#"
                    && !(first.text == "struct"
                        && item.get(i + 2).is_some_and(|t| t.text == "json"))
            })
        {
            return Err(attribute::misplaced(t.span));
        }
        // Labels live in their own namespace. Never substitute a type alias
        // or a generic parameter into a field or variant spelling.
        if first.text != "module" {
            let mut braces = 0usize;
            let mut parens = 0usize;
            let mut lambda_params = false;
            for j in 1..item.len() {
                let prev = item[j - 1].text;
                match prev {
                    "|" => lambda_params = !lambda_params,
                    "{" => braces += 1,
                    "}" => braces = braces.saturating_sub(1),
                    "(" => parens += 1,
                    ")" => parens = parens.saturating_sub(1),
                    _ => {}
                }
                // Mark reference prefixes and tuples in type positions. A colon in a
                // named argument or a record literal can introduce a value.
                let signature = braces == 0
                    || matches!(first.text, "struct" | "enum" | "interface")
                    || first.text == "impl" && braces == 1;
                if matches!(item[j].text, "(" | "&")
                    && (prev == "->"
                        || prev == ":"
                            && (signature
                                || lambda_params
                                || j >= 3 && matches!(item[j - 3].text, "let" | "mut" | "const"))
                        || prev == "=" && first.text == "type"
                        || first.text == "enum" && parens > 0 && matches!(prev, "(" | ","))
                {
                    item[j].attribute = Some(Attribute::TypePosition);
                }
                item[j].protected = (j >= 2 && item[j - 2].attribute == Some(Attribute::NoEscape))
                    || first.text == "struct"
                        && (prev == "[" || item.get(j + 1).is_some_and(|n| n.text == "="))
                    || j > 1 && prev == "const"
                    || matches!(prev, "." | "::" | "let" | "for")
                    || prev == "mut" && (j < 2 || item[j - 2].text != "&")
                    || matches!(first.text, "impl" | "interface") && prev == "fn"
                    || !(first.text == "const" && j == 1)
                        && item.get(j + 1).is_some_and(|n| n.text == ":")
                    || first.text == "enum"
                        && braces == 1
                        && parens == 0
                        && matches!(prev, "{" | ",");
            }
        }
        if first.text == "interface" {
            item[1].protected = false;
        }
        let target = item[1];
        groups.push(item);
        if let Some(Attribute::TestTemplate { ignored }) = marker {
            for (index, case) in cases.into_iter().enumerate() {
                groups.push(case.wrapper(target, index, ignored, arena)?);
            }
        }
        i = e + 1;
    }
    Ok(groups)
}
pub(super) fn modules<'a>(
    groups: Vec<Tokens<'a>>,
    arena: &'a Bump,
    modules: &mut BTreeSet<String>,
    shadowed: impl Fn(&str) -> bool,
) -> Result<Vec<Tokens<'a>>> {
    let mut out = vec![];
    for g in groups {
        if g[0].text != "module" {
            out.push(g);
            continue;
        }
        if g.len() < 4 || g[2].text != "{" || !modules.insert(g[1].text.into()) {
            return Err(bad(g[0].span));
        }
        if !ident(g[1].text.as_bytes()[0])
            || g[1].text.len() > 256
            || keyword(g[1].text)
            || builtin(g[1].text).is_some()
            || intrinsic(g[1].text)
        {
            return Err(bad(g[1].span));
        }
        let inner = group(&g[3..g.len() - 1], arena)?;
        let mut names = Names::new();
        for item in &inner {
            if matches!(item[0].text, "module" | "import") {
                return Err(bad(item[0].span));
            }
            if item[0].text == "impl" {
                continue;
            }
            let key = item[1].text;
            if !ident(key.as_bytes()[0]) || key.len() > 256 {
                return Err(bad(item[1].span));
            }
            names.insert(key, arena.alloc_str(&format!("{}::{}", g[1].text, key)));
        }
        for mut item in inner {
            if let Some(expr) = item[0].assertion {
                let target = arena.alloc_slice_copy(expr);
                for t in target.iter_mut() {
                    if let Some(full) = names.get(t.text) {
                        t.text = full;
                    }
                }
                item[0].assertion = Some(target);
            }
            for tok in &mut item {
                if !tok.protected
                    && let Some(n) = names.get(tok.text)
                {
                    tok.text = n
                }
            }
            out.push(item);
        }
    }
    for g in &mut out {
        let mut v = vec![];
        let mut i = 0;
        while i < g.len() {
            let mut t = g[i];
            if (modules.contains(t.text)
                || matches!(
                    t.text,
                    "math" | "fmt" | "path" | "schema" | "build" | "json" | "dep"
                ) && !shadowed(t.text))
                && i + 2 < g.len()
                && g[i + 1].text == "::"
                && ident(g[i + 2].text.as_bytes()[0])
            {
                t.text = arena.alloc_str(&format!("{}::{}", t.text, g[i + 2].text));
                t.span.end = g[i + 2].span.end;
                i += 2;
            }
            v.push(t);
            i += 1;
        }
        if v.len() < 3 {
            return Err(bad(v[0].span));
        }
        *g = v;
    }
    Ok(out)
}

struct Expand<'a> {
    lengths: BTreeMap<String, usize>,
    arena: &'a Bump,
    bounds: BTreeMap<&'a str, Vec<(usize, Tokens<'a>)>>,
    checks: Vec<(&'a str, &'a str, Span)>,
    templates: BTreeMap<&'a str, (Vec<&'a str>, Tokens<'a>)>,
    aliases: Aliases<'a>,
    seen: BTreeSet<&'a str>,
    arguments: BTreeMap<&'a str, Span>,
    containers: Vec<(&'a str, Vec<&'a str>)>,
    queue: Vec<Tokens<'a>>,
    budget: usize,
}
impl<'a> Expand<'a> {
    fn reference(&mut self, kind: &str, inner: &'a str, span: Span) -> Result<&'a str> {
        let key = lower::generic::canonical(kind, &[inner]);
        if key.len() > 256 {
            return Err(limit(span));
        }
        let name: &str = self.arena.alloc_str(&key);
        if self.seen.insert(name) {
            if self.seen.len() > 512 {
                return Err(limit(span));
            }
            self.containers.push((name, vec![inner]));
        }
        Ok(name)
    }
    fn specialize(&mut self, g: &[Token<'a>], i: &mut usize, depth: usize) -> Result<Token<'a>> {
        let mut t = *g.get(*i).ok_or_else(|| bad(g[0].span))?;
        if depth > 32 {
            return Err(limit(t.span));
        }
        *i += 1;
        if t.text == "&" && (depth > 0 || t.attribute == Some(Attribute::TypePosition)) {
            let kind = if g.get(*i).is_some_and(|x| x.text == "mut") {
                *i += 1;
                "&mut"
            } else {
                "&"
            };
            let inner = self.specialize(g, i, depth + 1)?;
            t.span.end = inner.span.end;
            t.text = self.reference(kind, inner.text, t.span)?;
            t.attribute = None;
            return Ok(t);
        }
        if t.protected {
            return Ok(t);
        }
        if let Some(name) = self.aliases.get(t.text) {
            t.text = name.text;
        }
        let explicit = g.get(*i).is_some_and(|x| x.text == "::")
            && g.get(*i + 1).is_some_and(|x| x.text == "<");
        let template = self.templates.get(t.text);
        let function = template.is_some_and(|(_, item)| item[0].text == "fn");
        let tuple = t.text == "(" && (depth > 0 || t.attribute == Some(Attribute::TypePosition));
        let callable = t.text == "fn" && g.get(*i).is_some_and(|x| x.text == "(");
        let generic = matches!(
            t.text,
            "Map" | "Array" | "Vec" | "Task" | "Channel" | "Type" | "Tuple"
        ) || template.is_some();
        if explicit {
            if depth > 0 {
                return Err(type_turbofish(t.span));
            }
            if !generic {
                return Err(bad(t.span));
            }
            *i += 1;
        } else if !callable
            && !tuple
            && (function || !generic || g.get(*i).is_none_or(|v| v.text != "<"))
        {
            return Ok(t);
        }
        // Keep the source spelling on each use, even when the canonical
        // specialization already exists. Aliases and substitutions have no brackets.
        if !function && !callable && !tuple && depth == 0 {
            t.attribute = Some(Attribute::GenericType { explicit });
        }
        let name = if tuple {
            "Tuple"
        } else {
            *i += 1;
            t.text
        };
        let mut args = vec![];
        let close = if callable || tuple { ")" } else { ">" };
        if !callable || g.get(*i).is_none_or(|x| x.text != ")") {
            loop {
                if name == "Array" && args.len() == 1 {
                    let size = g.get(*i).ok_or_else(|| bad(t.span))?;
                    let n = lower::generic::array_length(size, &self.lengths)?;
                    args.push(self.arena.alloc_str(&n.to_string()) as &str);
                    *i += 1;
                    break;
                }
                let a = self.specialize(g, i, depth + 1)?;
                if !a
                    .text
                    .as_bytes()
                    .first()
                    .is_some_and(|b| ident(*b) || *b == b'&')
                    || args.len() >= 16
                {
                    return Err(bad(t.span));
                }
                self.arguments.insert(a.text, a.span);
                args.push(a.text);
                if !g.get(*i).is_some_and(|v| v.text == ",") {
                    break;
                }
                *i += 1;
                if tuple && g.get(*i).is_some_and(|t| t.text == close) {
                    break;
                }
            }
        }
        if g.get(*i).is_none_or(|v| v.text != close) {
            return Err(bad(t.span));
        }
        t.span.end = g[*i].span.end;
        *i += 1;
        if callable {
            if args.len() > 15 || g.get(*i).is_none_or(|v| v.text != "->") {
                return Err(bad(t.span));
            }
            *i += 1;
            let result = self.specialize(g, i, depth + 1)?;
            t.span.end = result.span.end;
            self.arguments.insert(result.text, result.span);
            args.push(result.text);
        }
        let key = lower::generic::canonical(name, &args);
        if key.len() > 256 {
            return Err(limit(t.span));
        }
        t.text = self.arena.alloc_str(&key);
        if !self.seen.insert(t.text) {
            return Ok(t);
        }
        if self.seen.len() > 512 {
            return Err(limit(t.span));
        }
        match name {
            "Tuple" if args.len() >= 2 => self.containers.push((t.text, args)),
            "fn" => self.containers.push((t.text, args)),
            "Map" | "Array" if args.len() == 2 => self.containers.push((t.text, args)),
            "Task" if args.len() == 1 => {}
            "Channel" if args.len() == 1 => {
                // recv always has an Option result, even without an explicit annotation.
                let option = ["Option", "<", args[0], ">"].map(|s| Token::new(s, t.span));
                self.specialize(&option, &mut 0, depth + 1)?;
                self.containers.push((t.text, args));
            }
            "Vec" if args.len() == 1 => self.containers.push((t.text, args)),
            "Type" if args.len() == 1 => {}
            _ => {
                let (params, body) = self.templates.get(name).ok_or_else(|| bad(t.span))?;
                if params.len() != args.len() {
                    return Err(bad(t.span));
                }
                self.budget = self
                    .budget
                    .checked_sub(body.len())
                    .ok_or_else(|| limit(t.span))?;
                let mut item = body.clone();
                item[1].text = t.text;
                for tok in &mut item[2..] {
                    if let Some(j) = params.iter().position(|p| *p == tok.text) {
                        if tok.protected {
                            tok.type_parameter = true;
                        } else {
                            tok.text = args[j];
                        }
                    }
                }
                self.queue.push(item);
                if let Some(bounds) = self.bounds.get(name) {
                    for (_, target) in bounds {
                        self.budget = self
                            .budget
                            .checked_sub(target.len())
                            .ok_or_else(|| limit(t.span))?;
                    }
                    let params = params.clone();
                    for (j, mut target) in bounds.clone() {
                        for tok in &mut target {
                            if let Some(k) = params.iter().position(|p| *p == tok.text) {
                                tok.text = args[k];
                            }
                        }
                        let mut index = 0;
                        let bound = self.specialize(&target, &mut index, depth + 1)?;
                        if index != target.len() {
                            return Err(bad(bound.span));
                        }
                        self.checks.push((args[j], bound.text, t.span));
                    }
                }
            }
        }
        Ok(t)
    }
}

// Normalize before staging and generic signature collection so fn(T) and
// fn(T) -> void share one registry entry. Only parentheses introduced by fn
// delimit signatures. Ordinary calls and control conditions stay untouched.
pub(super) fn explicit_results(tokens: Vec<Token<'_>>) -> Result<Vec<Token<'_>>> {
    let mut pending = false;
    let mut parens = Vec::new();
    let mut out = Vec::new();
    let mut start = 0;
    for (i, token) in tokens.iter().enumerate() {
        match token.text {
            "fn" => pending = true,
            "(" => parens.push(std::mem::take(&mut pending)),
            ")" if parens.pop() == Some(true)
                && tokens.get(i + 1).is_none_or(|t| t.text != "->") =>
            {
                let end = token.span.end;
                let span = Span { start: end, end };
                if out.len() + tokens.len() - start + 2 > MAX_TOKENS {
                    return Err(limit(span));
                }
                out.extend_from_slice(&tokens[start..=i]);
                out.extend([Token::new("->", span), Token::new("void", span)]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start == 0 {
        return Ok(tokens);
    }
    out.extend_from_slice(&tokens[start..]);
    Ok(out)
}

#[derive(Default)]
pub(super) struct Analysis<'a> {
    pub indexed: bool,
    pub cache: Option<&'a mut lower::Session>,
}
pub(super) fn expand<'a>(
    mut tokens: Tokens<'a>,
    mut types: Registry,
    arena: &'a Bump,
    extensions: Option<&extension::Compiler>,
    analysis: Analysis<'_>,
) -> Result<Checked<'a>> {
    let eof = tokens.pop().unwrap();
    let tokens = explicit_results(tokens)?;
    let mut reserved = BTreeSet::new();
    let mut all = modules(
        group_with(&tokens, arena, extensions)?,
        arena,
        &mut reserved,
        |_| false,
    )?;
    for item in &all {
        if item[0].public && item[0].text == "fn" {
            types
                .expose(item[1].text)
                .map_err(|_| limit(item[1].span))?;
        }
    }
    stage::evaluate(&mut all, arena)?;
    expand_groups(all, types, arena, eof, false, reserved, analysis)
}
pub(super) fn expand_groups<'a>(
    all: Vec<Tokens<'a>>,
    types: Registry,
    arena: &'a Bump,
    eof: Token<'a>,
    stage: bool,
    reserved: BTreeSet<String>,
    analysis: Analysis<'_>,
) -> Result<Checked<'a>> {
    let generics = lower::generic::Generics {
        locals: analysis.indexed.then(Default::default),
        #[cfg(feature = "incremental")]
        context: analysis.cache.is_some().then(Vec::new),
        lengths: stage::array_lengths(&all, arena)?,
        reserved,
        ..Default::default()
    };
    expand_prepared(all, types, arena, eof, stage, generics, analysis.cache)
}

pub(super) fn expand_prepared<'a>(
    mut all: Vec<Tokens<'a>>,
    types: Registry,
    arena: &'a Bump,
    eof: Token<'a>,
    stage: bool,
    mut generics: lower::generic::Generics<'a>,
    mut cache: Option<&mut lower::Session>,
) -> Result<Checked<'a>> {
    if all
        .iter()
        .flatten()
        .any(|t| matches!(t.text, "schema::validate_all" | "ValidationIssue"))
    {
        let mut issue = lex("struct ValidationIssue { path:str, message:str }")?;
        issue.pop();
        all.push(issue);
    }
    if all.iter().any(|g| {
        g.iter().any(|t| {
            matches!(
                t.text,
                "void" | "loop" | "scope" | "spawn" | "Channel" | "Ref" | "&" | "ensure"
            ) || t.text.starts_with("dbg#")
                || OUTPUT_FUNCTIONS.iter().any(|f| f.name == t.text)
        }) || g
            .windows(2)
            .any(|w| matches!((w[0].text, w[1].text), ("]", "|") | ("select", "{")))
    }) {
        let mut unit = lex("struct void {}")?;
        unit.pop();
        all.push(unit);
    }
    if all
        .iter()
        .flatten()
        .any(|t| matches!(t.text, "try_join" | "TaskError"))
    {
        let mut err = lex("enum TaskError { Cancelled }")?;
        err.pop();
        all.push(err);
    }
    let mut pre = lex(PRELUDE)?;
    pre.pop();
    for mut item in group(&pre, arena)? {
        if !all.iter().any(|g| g[1].text == item[1].text) {
            for t in &mut item {
                t.span = Span::default()
            }
            all.push(item);
        }
    }
    let mut state = Expand {
        lengths: generics.lengths.clone(),
        arena,
        bounds: BTreeMap::new(),
        checks: vec![],
        templates: BTreeMap::new(),
        aliases: BTreeMap::new(),
        seen: BTreeSet::new(),
        arguments: BTreeMap::new(),
        containers: vec![],
        queue: vec![],
        budget: MAX_TOKENS,
    };

    let mut assertions = vec![];
    let mut state_name = None;
    let mut struct_extensions = Vec::new();
    for item in &all {
        if item[0].text == "struct"
            && let Some(Attribute::Extension(key)) = item[0].attribute
        {
            struct_extensions.push((key, item[1]));
        }
        if item[0].attribute == Some(Attribute::State) && state_name.replace(item[1]).is_some() {
            return Err(diag(
                "E237",
                "only one state struct is allowed",
                item[1].span,
            ));
        }
        if item[0].text == "impl" {
            continue;
        }
        if !item[0].validates
            && let Some(target) = item[0].assertion
        {
            assertions.push((item[1].text, target, item[1].span));
        }
        let name = if item[0].text == "import" {
            item[2]
        } else {
            item[1]
        };
        if intrinsic(name.text) || name.text == "_" {
            return Err(diag("E102", "reserved declaration name", name.span));
        }
        if !generics.reserved.insert(name.text.into()) {
            return Err(diag("E200", "duplicate declaration", name.span));
        }
    }
    let all_interfaces = all
        .iter()
        .filter(|g| g[0].text == "interface")
        .map(|g| g[1].text)
        .collect::<BTreeSet<_>>();
    let mut aliases = vec![];
    for mut g in all {
        if g[0].text == "type" {
            aliases.push(g);
            continue;
        }
        if g[2].text == "<" {
            if matches!(g[0].text, "impl" | "const") {
                return Err(bad(g[2].span));
            }
            let mut e = end(&g, 2, "<", ">")?;
            if g[3..e].iter().any(|t| t.text == ":") {
                let mut clean = vec![];
                let mut j = 3;
                let mut bounds = vec![];
                while j < e {
                    let index = clean.len() / 2;
                    clean.push(g[j]);
                    j += 1;
                    if j < e && g[j].text == ":" {
                        j += 1;
                        loop {
                            if j >= e || !all_interfaces.contains(g[j].text) {
                                return Err(diag(
                                    "E235",
                                    "expected interface bound",
                                    g[j.min(e)].span,
                                ));
                            }
                            let start = j;
                            j += 1;
                            if j < e && g[j].text == "<" {
                                j = end(&g[..e], j, "<", ">")? + 1;
                            }
                            bounds.push((index, g[start..j].to_vec()));
                            if j == e || g[j].text != "+" {
                                break;
                            }
                            j += 1;
                        }
                    }
                    if j < e {
                        if g[j].text != "," {
                            return Err(bad(g[j].span));
                        }
                        clean.push(g[j]);
                        j += 1;
                    }
                }
                state.bounds.insert(g[1].text, bounds);
                e = 3 + clean.len();
                let old = end(&g, 2, "<", ">")?;
                g.splice(3..old, clean);
            }
            let mut params = vec![];
            for (i, t) in g[3..e].iter().enumerate() {
                if i % 2 == 0 {
                    if params.len() >= 16
                        || params.contains(&t.text)
                        || builtin(t.text).is_some()
                        || keyword(t.text)
                        || intrinsic(t.text)
                        || t.text == "_"
                        || !ident(t.text.as_bytes()[0])
                    {
                        return Err(bad(t.span));
                    }
                    params.push(t.text)
                } else if t.text != "," {
                    return Err(bad(t.span));
                }
            }
            if params.is_empty() || params.len() > 16 {
                return Err(bad(g[2].span));
            }
            let n = g[1];
            g.drain(2..=e);
            if state.templates.insert(n.text, (params, g)).is_some() {
                return Err(bad(n.span));
            }
        } else {
            state.queue.push(g)
        }
    }
    let mut pending = BTreeMap::new();
    for g in aliases {
        let name = g[1];
        if g.len() < 5
            || g[2].text != "="
            || !ident(name.text.as_bytes()[0])
            || builtin(name.text).is_some()
            || keyword(name.text)
            || state.aliases.contains_key(name.text)
            || state.templates.contains_key(name.text)
            || pending.insert(name.text, g).is_some()
        {
            return Err(bad(name.span));
        }
    }
    // Resolve transparent aliases in dependency order, including forward references.
    let mut work = MAX_TOKENS;
    while !pending.is_empty() {
        let mut ready = vec![];
        for (&name, g) in &pending {
            work = work.checked_sub(g.len()).ok_or_else(|| limit(g[0].span))?;
            if !g[3..g.len() - 1]
                .iter()
                .any(|t| pending.contains_key(t.text))
            {
                ready.push(name)
            }
        }
        if ready.is_empty() {
            return Err(bad(pending.values().next().unwrap()[1].span));
        }
        for name in ready {
            let g = pending.remove(name).unwrap();
            let mut i = 3;
            let target = state.specialize(&g, &mut i, 0)?.in_type()?;
            if target.text.len() > 256
                || (!ident(target.text.as_bytes()[0]) && !target.text.starts_with('&'))
                || i + 1 != g.len()
            {
                return Err(bad(g[1].span));
            }
            state.arguments.insert(target.text, target.span);
            state.aliases.insert(name, target);
        }
    }

    for (actual, target, span) in assertions {
        let mut i = 0;
        let bound = state.specialize(target, &mut i, 0)?.in_type()?;
        if i != target.len() {
            return Err(bad(span));
        }
        state.checks.push((actual, bound.text, span));
    }
    let concrete = template::concrete_inputs(&state.queue);
    for (&name, (vars, item)) in &state.templates {
        if item[0].text == "fn" {
            let sig = signature(vars, item, &state.aliases)?;
            template::check(item, &sig, &generics.reserved, &concrete)?;
            generics.signatures.insert(name.into(), sig);
        }
    }
    let mut types = types;
    let mut constants = vec![];
    let mut functions = vec![];
    let mut remaining = MAX_TOKENS;
    let mut nodes = MAX_CODE;
    let mut work = 1_000_000;
    let mut bytes = 4 * MAX_BYTES;
    // Additional specializations may themselves call generic functions. Expand
    // only the new definitions; recheck against the complete set of signatures.
    // Bound both the accumulated syntax and the number of discovery rounds.
    for round in 0..=32 {
        let tokens = drain(&mut state, &mut types, eof)?;
        remaining = remaining
            .checked_sub(tokens.len() - 1)
            .ok_or_else(|| limit(eof.span))?;
        bytes = tokens
            .iter()
            .try_fold(bytes, |n, t| n.checked_sub(t.text.len()))
            .ok_or_else(|| limit(eof.span))?;
        let (more, registry) = parse_tokens(
            tokens,
            types,
            &mut nodes,
            arena,
            &mut generics,
            &mut constants,
        )?;
        for (actual, target, span) in state.checks.drain(..) {
            let t = registry
                .lookup(actual)
                .or_else(|| builtin(actual))
                .ok_or_else(|| bad(span))?;
            let i = registry
                .lookup(target)
                .ok_or_else(|| diag("E235", "unknown interface", span))?;
            if !generics.interfaces.matches(t, i) {
                return Err(Diagnostic {
                    code: "E235",
                    message: format!("{actual} does not satisfy {target}").into(),
                    span,
                });
            }
        }
        types = registry;
        functions.extend(more);
        functions.sort_by_key(|d| d.callback.is_some());
        if let Some(map) = &mut generics.locals {
            *map.get_mut() = Default::default();
        }
        let result = lower::module(
            &functions,
            &constants,
            &mut types,
            stage,
            &generics,
            &mut work,
            cache.as_deref_mut(),
        );
        let Some(request) = generics.pending.take() else {
            return Ok(Checked {
                struct_extensions,
                state: state_name.and_then(|n| types.lookup(n.text)),
                functions,
                types,
                ir: result?,
                locals: generics.locals.map(std::cell::RefCell::into_inner),
            });
        };
        let span = request.span;
        if round == 32 {
            return Err(limit(span));
        }
        if matches!(request.name.as_str(), "&" | "&mut") {
            state.reference(&request.name, arena.alloc_str(&request.args[0]), span)?;
            continue;
        }
        let tok = |text| Token::new(text, span);
        let mut call = vec![tok(arena.alloc_str(&request.name))];
        if !matches!(
            request.name.as_str(),
            "Result" | "fn" | "Vec" | "Channel" | "Array" | "Option" | "Tuple"
        ) {
            call.push(tok("::"));
        }
        let (inputs, result) = if request.name == "fn" {
            let (ret, args) = request.args.split_last().ok_or_else(|| bad(span))?;
            call.push(tok("("));
            (args, Some(ret))
        } else {
            call.push(tok("<"));
            (request.args.as_slice(), None)
        };
        for (i, arg) in inputs.iter().enumerate() {
            if i > 0 {
                call.push(tok(","));
            }
            call.push(tok(arena.alloc_str(arg)));
        }
        if let Some(ret) = result {
            call.extend([tok(")"), tok("->"), tok(arena.alloc_str(ret))]);
        } else {
            call.push(tok(">"));
        }
        state.specialize(&call, &mut 0, 0)?;
        if state.queue.is_empty() && state.containers.is_empty() {
            return Err(bad(span));
        }
    }
    Err(limit(eof.span))
}

// Collect canonical formal type names once. Concrete instantiations still
// pass through the full parser and declaration checker.
fn signature(
    vars: &[&str],
    item: &[Token],
    aliases: &Aliases,
) -> Result<lower::generic::Signature> {
    let error = || bad(item[1].span);
    let mut i = 2;
    let eat = |i: &mut usize, text: &str| {
        if item.get(*i).is_some_and(|t| t.text == text) {
            *i += 1;
            true
        } else {
            false
        }
    };
    let read = |i: &mut usize| -> Result<String> {
        let mut name = String::new();
        let mut depth = 0usize;
        loop {
            let t = item.get(*i).ok_or_else(error)?;
            if t.text == "::" && item.get(*i + 1).is_some_and(|next| next.text == "<") {
                return Err(type_turbofish(t.span));
            }
            match t.text {
                "<" | "(" => {
                    depth += 1;
                    if depth > 32 {
                        return Err(limit(t.span));
                    }
                }
                ")" if depth > 0 => depth -= 1,
                ">" => depth = depth.checked_sub(1).ok_or_else(error)?,
                "," | ")" | "{" | "=" if depth == 0 => break,
                _ => {}
            }
            name.push_str(aliases.get(t.text).map_or(t.text, |alias| alias.text));
            if t.text == "mut" {
                name.push(' ');
            }
            if name.len() > 256 {
                return Err(limit(t.span));
            }
            *i += 1;
        }
        if name.is_empty() {
            return Err(error());
        }
        Ok(name)
    };
    if !eat(&mut i, "(") {
        return Err(error());
    }
    let mut inputs = vec![];
    let mut labels = vec![];
    if !eat(&mut i, ")") {
        loop {
            eat(&mut i, "mut");
            labels.push(item.get(i).ok_or_else(error)?.text.to_owned());
            i += 1;
            if !eat(&mut i, ":") {
                return Err(error());
            }
            inputs.push(read(&mut i)?);
            // Defaults don't participate in inference. Parse them on the
            // specialized declaration, once the parameter types are known.
            if eat(&mut i, "=") {
                while !matches!(item.get(i).ok_or_else(error)?.text, "," | ")") {
                    if item[i].text == "{" {
                        i = end(item, i, "{", "}")?;
                    }
                    i += 1;
                }
            }
            if eat(&mut i, ")") {
                break;
            }
            if !eat(&mut i, ",") {
                return Err(error());
            }
        }
    }
    if !eat(&mut i, "->") {
        return Err(error());
    }
    let result = read(&mut i)?;
    Ok(lower::generic::Signature {
        vars: vars.iter().map(|s| s.to_string()).collect(),
        inputs,
        labels,
        result,
    })
}

fn drain<'a>(state: &mut Expand<'a>, types: &mut Registry, eof: Token<'a>) -> Result<Tokens<'a>> {
    let arena = state.arena;
    let declarations = state
        .queue
        .iter()
        .filter(|g| matches!(g[0].text, "interface" | "enum" | "struct" | "opaque"))
        .map(|g| g[1].text)
        .collect::<BTreeSet<_>>();
    let mut defs = vec![];
    let mut functions = vec![];
    while let Some(g) = state.queue.pop() {
        let mut v = vec![];
        let mut i = 0;
        while i < g.len() {
            let t = state.specialize(&g, &mut i, 0)?;
            if matches!(t.text, "json::decode" | "dep::get")
                && let Some(schema) = g.get(i + 1)
                && (declarations.contains(schema.text)
                    || types.lookup(schema.text).is_some()
                    || builtin(schema.text).is_some()
                    || state.aliases.contains_key(schema.text))
            {
                let mut extra = lex("Result<X,str>")?;
                for tok in &mut extra {
                    tok.span = t.span;
                }
                extra[2] = *schema;
                state.specialize(&extra, &mut 0, 0)?;
            }
            v.push(t)
        }
        if matches!(g[0].text, "interface" | "enum" | "struct" | "opaque") {
            if v.len() < 3 || state.aliases.contains_key(g[1].text) {
                return Err(bad(g[0].span));
            }
            types
                .declare(v[1].text)
                .map_err(|m| diag("E210", m, v[1].span))?;
            defs.push(v)
        } else {
            functions.push(v)
        }
    }
    // Declare receiver types before parsing methods and laying out interfaces.
    let interfaces = defs.iter().any(|g| g[0].text == "interface")
        && functions
            .iter()
            .flatten()
            .any(|t| matches!(t.text, "&" | "Ref") || t.text.starts_with('&'));
    for g in &functions {
        if let [head, owner, ..] = g.as_slice()
            && head.text == "impl"
        {
            if interfaces
                || g.windows(2)
                    .any(|w| w[0].text == "&" && w[1].text == "self")
            {
                state.reference("&", owner.text, owner.span)?;
            }
            if interfaces
                || g.windows(3)
                    .any(|w| w[0].text == "&" && w[1].text == "mut" && w[2].text == "self")
            {
                state.reference("&mut", owner.text, owner.span)?;
            }
        }
    }
    let mut containers = std::mem::take(&mut state.containers);
    // Map iteration always exposes a typed key array, even without an annotation.
    let mut arrays = containers
        .iter()
        .filter(|(_, a)| a.len() == 1)
        .map(|(name, _)| *name)
        .collect::<BTreeSet<_>>();
    let mut key_arrays = vec![];
    for (container, args) in &containers {
        if container.starts_with("Map<") {
            let name: &str = arena.alloc_str(&format!("Vec<{}>", args[0]));
            if arrays.insert(name) && types.lookup(name).is_none() {
                state.seen.insert(name);
                key_arrays.push((name, vec![args[0]]))
            }
        }
    }
    containers.extend(key_arrays);
    for (name, args) in containers {
        let resolve = |n: &str| {
            builtin(n)
                .or_else(|| types.lookup(n))
                .ok_or_else(|| bad(eof.span))
        };
        let kind = if name.starts_with("fn(") {
            let (last, params) = args.split_last().ok_or_else(|| bad(eof.span))?;
            Kind::Closure {
                inputs: params.iter().map(|a| resolve(a)).collect::<Result<_>>()?,
                result: resolve(last)?,
                captures: vec![],
                dispatch: None,
            }
        } else if name.starts_with("Channel<") {
            Kind::Channel(resolve(args[0])?)
        } else if name.starts_with("Array<") {
            let element = resolve(args[0])?;
            let n = args[1].parse::<usize>().map_err(|_| bad(eof.span))?;
            Kind::Struct(Variant {
                name: name.into(),
                shape: Shape::Tuple,
                fields: (0..n).map(|i| (i.to_string(), element)).collect(),
            })
        } else if name.starts_with("Tuple<") {
            let mut fields = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                fields.push((i.to_string(), resolve(a)?));
            }
            Kind::Struct(Variant {
                name: name.into(),
                shape: Shape::Tuple,
                fields,
            })
        } else if name.starts_with("&mut ") {
            Kind::MutRef(resolve(args[0])?)
        } else if name.starts_with('&') {
            Kind::Ref(resolve(args[0])?)
        } else if args.len() == 1 {
            Kind::Array(resolve(args[0])?)
        } else {
            Kind::Map(resolve(args[0])?, resolve(args[1])?)
        };
        let t = types.declare(name).map_err(|m| diag("E210", m, eof.span))?;
        types
            .define(t, kind)
            .map_err(|m| diag("E210", m, eof.span))?;
    }
    for (arg, span) in std::mem::take(&mut state.arguments) {
        if builtin(arg).is_none() && types.lookup(arg).is_none() {
            return Err(bad(span));
        }
    }
    let constants = order_constants(&mut functions)?;
    let mut expanded: Vec<_> = defs
        .into_iter()
        .chain(constants)
        .chain(functions.into_iter().rev())
        .flatten()
        .collect();
    if expanded.len() > MAX_TOKENS
        || expanded
            .iter()
            .try_fold(4 * MAX_BYTES, |n, t| n.checked_sub(t.text.len()))
            .is_none()
    {
        return Err(limit(eof.span));
    }
    expanded.push(eof);
    Ok(expanded)
}

// Resolve direct constant references independently of file and package order.
// Only value identifiers participate, never field names or argument labels.
fn order_constants<'a>(items: &mut Vec<Tokens<'a>>) -> Result<Vec<Tokens<'a>>> {
    let mut pending = BTreeMap::new();
    for g in items.iter_mut().filter(|g| g[0].text == "const") {
        if pending.len() >= 128 {
            return Err(limit(g[0].span));
        }
        pending.insert(g[1].text, std::mem::take(g));
    }
    items.retain(|g| !g.is_empty());
    let mut out = vec![];
    while !pending.is_empty() {
        let ready = pending
            .iter()
            .filter_map(|(&name, g)| {
                (!g[2..]
                    .iter()
                    .any(|t| !t.protected && pending.contains_key(t.text)))
                .then_some(name)
            })
            .collect::<Vec<_>>();
        if ready.is_empty() {
            return Err(diag(
                "E257",
                "cyclic constant dependency",
                pending.values().next().unwrap()[1].span,
            ));
        }
        for name in ready {
            out.push(pending.remove(name).unwrap());
        }
    }
    Ok(out)
}
