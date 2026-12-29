//! Preserve spelling before generic expansion, package rewriting and caching.
use super::*;

pub(super) fn annotate<'a>(
    tokens: &mut [Token<'a>],
    source: &str,
    path: &str,
    arena: &'a bumpalo::Bump,
) -> Result<()> {
    if !tokens.iter().any(|t| t.text == "dbg") {
        return Ok(());
    }
    let mut stack = Vec::new();
    let (mut offset, mut line, mut column) = (0, 1, 1);
    let mut remaining = MAX_BYTES;
    for i in 0..tokens.len() {
        match tokens[i].text {
            "(" => {
                let site = if i > 0
                    && tokens[i - 1].text == "dbg"
                    && !(i >= 2 && matches!(tokens[i - 2].text, "." | "::" | "fn"))
                {
                    let at = tokens[i - 1].span.start;
                    for c in source[offset..at].chars() {
                        if c == '\n' {
                            line += 1;
                            column = 1;
                        } else {
                            column += 1;
                        }
                    }
                    offset = at;
                    Some((i, line, column))
                } else {
                    None
                };
                stack.push(site);
            }
            ")" => {
                let Some(Some((start, line, column))) = stack.pop() else {
                    continue;
                };
                let span = tokens[start - 1].span;
                let expr = source[tokens[start].span.end..tokens[i].span.start]
                    .trim()
                    .trim_end_matches(',')
                    .trim_end();
                remaining = remaining
                    .checked_sub(path.len().saturating_add(expr.len()))
                    .ok_or_else(|| limit(span))?;
                let mut label = format!("dbg#[{path}:{line}:{column}]");
                if i > start + 1 {
                    label.push(' ');
                    label.push_str(expr);
                    label.push_str(" = ");
                }
                tokens[start - 1].text = arena.alloc_str(&label);
            }
            _ => {}
        }
    }
    Ok(())
}
