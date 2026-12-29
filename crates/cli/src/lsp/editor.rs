//! Buffer edits and source-facing signatures. Type information comes from the compiler.
use super::*;
use tyle_vm::Span;

pub(super) fn prefix<'a>(preludes: &'a BTreeMap<String, String>, uri: &str) -> &'a str {
    let name = uri
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default();
    preludes.get(name).map_or("", String::as_str)
}

// Each range is relative to the preceding edit. Never publish a partial batch.
pub(super) fn changes(old: &str, edits: &[Json]) -> Option<String> {
    let (first, rest) = edits.split_first()?;
    let (mut text, edits) = if first.get("range").is_none() {
        (first["text"].as_str()?.to_owned(), rest)
    } else {
        (old.to_owned(), edits)
    };
    let mut work = 64 * MAX_BYTES;
    for edit in edits {
        let insert = edit["text"].as_str()?;
        if let Some(r) = edit.get("range") {
            work = work.checked_sub(text.len() + 1)?;
            let start = project::offset(&text, &r["start"])?;
            let end = project::offset(&text, &r["end"])?;
            if start > end {
                return None;
            }
            text.replace_range(start..end, insert);
        } else {
            text = insert.into();
        }
    }
    Some(text)
}

pub(super) fn hover(text: &str, start: usize, name: &str, detail: &str) -> Json {
    json!({"contents":{"kind":"plaintext","value":detail},"range":range(text,start,start+name.len())})
}

fn signature_at<'a>(src: &'a str, spans: &[Span], i: usize) -> Option<&'a str> {
    let token = |s: Span| &src[s.start..s.end];
    let name = *spans.get(i)?;
    let Some(before) = i.checked_sub(1).map(|j| spans[j]) else {
        return Some(token(name));
    };
    if !matches!(
        token(before),
        "fn" | "enum" | "interface" | "struct" | "const" | "type" | "opaque"
    ) {
        return Some(token(name));
    }
    let mut depth = 0usize;
    let mut end = name.end;
    for &s in &spans[i + 1..] {
        if s.end - before.start > 2048 {
            break;
        }
        match token(s) {
            "{" | ";" | "=" if depth == 0 => break,
            "(" | "[" => depth += 1,
            ")" | "]" => depth = depth.saturating_sub(1),
            _ => {}
        }
        end = s.end;
    }
    src.get(before.start..end)
}

pub(super) fn signature(src: &str, start: usize) -> Option<&str> {
    let spans = source_spans(src).ok()?;
    let i = spans.iter().position(|s| s.start == start)?;
    signature_at(src, &spans, i)
}

// Keep top-level declarations available even when the body is incomplete.
fn declarations<'a>(text: &'a str, spans: &'a [Span]) -> impl Iterator<Item = (usize, &'a str)> {
    let mut depth = 0usize;
    spans.windows(2).enumerate().filter_map(move |(i, pair)| {
        match &text[pair[0].start..pair[0].end] {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "fn" | "const" | "struct" | "interface" | "enum" | "type" | "opaque" if depth == 0 => {
                let name = &text[pair[1].start..pair[1].end];
                if name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
                    return Some((i + 1, name));
                }
            }
            _ => {}
        }
        None
    })
}

pub(super) fn declaration(
    text: &str,
    uri: &str,
    start: usize,
    member: &str,
    hovering: bool,
) -> Option<Json> {
    let spans = source_spans(text).ok()?;
    if member.is_empty()
        || !spans
            .iter()
            .any(|s| s.start == start && s.end == start + member.len())
    {
        return None;
    }
    let (i, name) = declarations(text, &spans).find(|(_, name)| *name == member)?;
    Some(if hovering {
        let sig = signature_at(text, &spans, i)?;
        hover(text, start, name, &documented(text, spans[i].start, sig))
    } else {
        json!({"uri":uri,"range":range(text,spans[i].start,spans[i].end)})
    })
}

// Incomplete expressions often fail type checking. Offer simple let bindings
// only after their initializer and pop them on leaving the declaring block.
pub(super) fn completions<'a>(
    text: &'a str,
    start: usize,
    prefix: &str,
) -> std::collections::BTreeSet<&'a str> {
    let mut names = std::collections::BTreeSet::new();
    let Ok(spans) = source_spans(text) else {
        return names;
    };
    let token = |s: &Span| &text[s.start..s.end];
    for (i, _) in declarations(text, &spans) {
        let name = token(&spans[i]);
        if name.starts_with(prefix) {
            names.insert(name);
        }
    }
    let mut locals = Vec::new();
    let mut blocks = Vec::new();
    let mut pending = None;
    for (i, span) in spans
        .iter()
        .enumerate()
        .take_while(|(_, s)| s.start < start)
    {
        match token(span) {
            "{" => blocks.push((locals.len(), pending.take())),
            "}" => {
                if let Some((n, outer)) = blocks.pop() {
                    locals.truncate(n);
                    pending = outer;
                }
            }
            "let" | "const" if !blocks.is_empty() => {
                let skip = usize::from(spans.get(i + 1).map(token) == Some("mut"));
                pending = spans.get(i + 1 + skip).map(token);
            }
            ";" => {
                if let Some(name) = pending.take()
                    && name != "_"
                    && name.starts_with(prefix)
                    && tyle_compiler::is_identifier(name)
                {
                    locals.push(name);
                }
            }
            _ => {}
        }
    }
    names.extend(locals);
    names
}

pub(super) fn documented(src: &str, start: usize, sig: &str) -> String {
    if let Ok(api) = tyle_compiler::docs::extract(src)
        && let Some(item) = api.at(start)
        && !item.docs.is_empty()
    {
        let sig = if matches!(item.kind, "field" | "variant" | "type") {
            &item.signature
        } else {
            sig
        };
        return format!("{sig}\n{}", item.docs);
    }
    sig.to_owned()
}

pub(super) fn completion(mut value: Json, item: Option<&tyle_compiler::docs::Item>) -> Json {
    if let Some(item) = item
        && !item.docs.is_empty()
    {
        value["detail"] = json!(item.signature);
        value["documentation"] = json!({"kind":"plaintext","value":item.docs});
    }
    value
}

// At most one scan per source file per completion request.
#[derive(Default)]
pub(super) struct ApiCache(BTreeMap<usize, Option<tyle_compiler::docs::Documentation>>);

impl ApiCache {
    pub fn item(
        &mut self,
        project: &tyle_compiler::Project,
        span: Span,
    ) -> Option<&tyle_compiler::docs::Item> {
        let (_, bytes, local) = project.locate(span)?;
        self.0
            .entry(span.start - local.start)
            .or_insert_with(|| tyle_compiler::docs::extract(std::str::from_utf8(bytes).ok()?).ok())
            .as_ref()?
            .at(local.start)
    }
}

pub(super) fn method_detail(src: &str, start: usize) -> Option<String> {
    let sig = signature(src, start)?;
    let head = &src[..start];
    let mut lines = head.lines().rev();
    let declaration = lines.next()?.trim_end();
    let mut detail = if declaration.ends_with("import fn") {
        format!("import {sig}")
    } else {
        sig.to_string()
    };
    let with_docs = documented(src, start, &detail);
    if with_docs != detail {
        return Some(with_docs);
    }
    let docs: Vec<_> = lines
        .map(str::trim)
        .map_while(|s| {
            s.strip_prefix("//")
                .filter(|text| !text.starts_with(['/', '!']))
        })
        .take(64)
        .collect();
    for line in docs.into_iter().rev() {
        detail.push('\n');
        detail.push_str(line.trim_start_matches('/').trim());
    }
    Some(detail)
}

// During completion a missing member may prevent the compiler from producing
// an index. Recover only explicit types, impl self and simple constructors.
pub(super) fn incomplete_receiver(src: &str, pos: usize) -> Option<(String, Vec<(&str, Span)>)> {
    let spans = source_spans(src).ok()?;
    let at = |i: usize| spans.get(i).map_or("", |s| &src[s.start..s.end]);
    let end = spans.iter().position(|s| s.start == pos)?;
    let name = at(end);
    let mut closed = 0usize;
    let mut ty = None;
    for i in (0..end).rev() {
        match at(i) {
            "}" => closed += 1,
            "{" => closed = closed.saturating_sub(1),
            _ if closed != 0 => continue,
            "impl" if name == "self" => {
                ty = Some(at(i + 1).to_owned());
                break;
            }
            "fn" => {
                if name != "self" {
                    break;
                }
            }
            s if s == name && matches!(at(i + 1), ":" | "=") => {
                let start = i + 2;
                let mut t = at(start).to_owned();
                if at(start + 1) == "::" && at(start + 2) != "<" {
                    t.push_str("::");
                    t.push_str(at(start + 2));
                }
                if at(i + 1) == "=" && at(start + 1) == "(" {
                    let f = (0..spans.len()).find(|&j| at(j) == "fn" && at(j + 1) == t)?;
                    let arrow =
                        (f + 2..spans.len()).find(|&j| matches!(at(j), "->" | "{" | ";"))?;
                    if at(arrow) != "->" {
                        return None;
                    }
                    t = at(arrow + 1).into();
                }
                ty = Some(t);
                break;
            }
            _ => {}
        }
    }
    let ty = ty?;
    let mut methods = vec![];
    let mut depth = 0usize;
    let mut active = false;
    for i in 0..spans.len() {
        match at(i) {
            "impl" | "interface" if depth == 0 => active = at(i + 1) == ty,
            "{" => depth += 1,
            "}" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    active = false;
                }
            }
            "fn" if depth == 1 && active && at(i + 2) == "(" => {
                methods.push((at(i + 1), spans[i + 1]))
            }
            _ => {}
        }
    }
    Some((ty, methods))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_respects_block_and_initializer_boundaries() {
        let src = "fn f(){let mut item=1;if true {let item2=2;} let item3=it";
        assert_eq!(
            completions(src, src.len() - 2, "it")
                .into_iter()
                .collect::<Vec<_>>(),
            ["item"]
        );
    }
    #[test]
    fn split_surrogate_rejects_entire_batch() {
        let change = json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},"text":"x"});
        assert_eq!(changes("🙂", &[change]), None);
    }
}
