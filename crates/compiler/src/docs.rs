//! Opt-in source documentation. All offsets are half-open UTF-8 byte ranges.
//! No documentation is added to the IR or VM.
use crate::{Result, diag, parse};
use serde::Serialize;
use tyle_ir::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentKind {
    Line,
    Block,
    OuterLine,
    OuterBlock,
    InnerLine,
    InnerBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Comment {
    pub kind: CommentKind,
    pub start: usize,
    pub end: usize,
    pub in_interpolation: bool,
}

pub(crate) fn comment_end(src: &str, start: usize) -> Result<usize> {
    let bytes = src.as_bytes();
    if bytes[start + 1] == b'/' {
        return Ok(src[start..].find('\n').map_or(src.len(), |n| start + n));
    }
    // Iterative so adversarial nesting cannot consume the Rust stack.
    let mut depth = 1;
    let mut at = start + 2;
    while at + 1 < bytes.len() {
        match (bytes[at], bytes[at + 1]) {
            (b'/', b'*') => {
                depth += 1;
                at += 2;
            }
            (b'*', b'/') => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return Ok(at);
                }
            }
            _ => at += 1,
        }
    }
    Err(diag(
        "E110",
        "unterminated block comment",
        Span {
            start,
            end: src.len(),
        },
    ))
}

impl Comment {
    pub(crate) fn new(raw: &str, span: Span, in_interpolation: bool) -> Self {
        use CommentKind::*;
        let kind = if raw.starts_with("//!") {
            InnerLine
        } else if raw.starts_with("///") && !raw.starts_with("////") {
            OuterLine
        } else if raw.starts_with("//") {
            Line
        } else if raw.starts_with("/*!") {
            InnerBlock
        } else if raw.starts_with("/**") && !raw.starts_with("/***") && raw.len() > 4 {
            OuterBlock
        } else {
            Block
        };
        Self {
            kind,
            start: span.start,
            end: span.end,
            in_interpolation,
        }
    }
    pub fn is_line(self) -> bool {
        matches!(
            self.kind,
            CommentKind::Line | CommentKind::OuterLine | CommentKind::InnerLine
        )
    }
    /// Return the original comment including delimiters.
    pub fn raw(self, src: &str) -> Option<&str> {
        src.get(self.start..self.end)
    }
}

/// Token spans keep interpolated strings intact. Comments inside their
/// expressions are returned separately and marked as such.
pub fn lex(src: &str) -> Result<(Vec<Span>, Vec<Comment>)> {
    let mut comments = vec![];
    let tokens = parse::tooling_spans(src, Some(&mut comments))?;
    Ok((tokens, comments))
}

pub fn comments(src: &str) -> Result<Vec<Comment>> {
    Ok(lex(src)?.1)
}

#[derive(Debug, Default, Serialize)]
pub struct Documentation {
    pub module: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Serialize)]
pub struct Item {
    /// Source spelling, qualified with :: for members.
    pub name: String,
    pub kind: &'static str,
    pub signature: String,
    pub docs: String,
    /// Explicit pub marker. This does not grant access.
    pub public: bool,
    /// Name location within this source file.
    pub start: usize,
    pub end: usize,
}

impl Documentation {
    pub fn at(&self, start: usize) -> Option<&Item> {
        self.items
            .binary_search_by_key(&start, |item| item.start)
            .ok()
            .map(|i| &self.items[i])
    }
}

fn body(raw: &str, line: bool) -> String {
    if line {
        return raw[3..]
            .strip_prefix(' ')
            .unwrap_or(&raw[3..])
            .trim_end_matches('\r')
            .to_owned();
    }
    let content = &raw[3..raw.len() - 2];
    let mut lines: Vec<_> = content.lines().collect();
    if lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    if lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let starred = lines
        .iter()
        .skip(1)
        .filter(|s| !s.trim().is_empty())
        .all(|s| s.trim_start().starts_with('*'));
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let text = if starred && (i > 0 || content.starts_with(['\r', '\n'])) {
                l.trim_start().strip_prefix('*').unwrap_or(l)
            } else {
                l
            };
            text.strip_prefix(' ').unwrap_or(text).trim_end()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct Reader<'a> {
    src: &'a str,
    spans: Vec<Span>,
    comments: Vec<Comment>,
    output: Documentation,
    budget: usize,
}

impl Reader<'_> {
    fn word(&self, i: usize) -> &str {
        self.spans.get(i).map_or("", |s| &self.src[s.start..s.end])
    }

    fn inner(&self, start: usize, next: usize) -> String {
        let end = self.spans.get(next).map_or(self.src.len(), |s| s.start);
        let from = self.comments.partition_point(|c| c.start < start);
        self.comments[from..]
            .iter()
            .take_while(|c| c.start < end)
            .filter(|c| matches!(c.kind, CommentKind::InnerLine | CommentKind::InnerBlock))
            .map(|c| body(&self.src[c.start..c.end], c.is_line()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn preceding(&self, mut at: usize) -> String {
        let end = self.comments.partition_point(|c| c.end <= at);
        let mut lines = vec![];
        for c in self.comments[..end].iter().rev() {
            let gap = &self.src[c.end..at];
            if !matches!(c.kind, CommentKind::OuterLine | CommentKind::OuterBlock)
                || c.in_interpolation
                || !gap.trim().is_empty()
                || gap.matches('\n').count() > 1
            {
                break;
            }
            lines.push(body(&self.src[c.start..c.end], c.is_line()));
            at = c.start;
        }
        lines.reverse();
        lines.join("\n")
    }

    // Skip nested signatures, default expressions, and function bodies.
    // No descent into statements, even if they contain local constants.
    fn skip(&self, mut i: usize) -> usize {
        let mut depth = 0usize;
        while i < self.spans.len() {
            match self.word(i) {
                "{" | "(" | "[" => depth += 1,
                "}" | ")" | "]" => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
            if depth == 0 {
                break;
            }
        }
        i
    }

    fn scope(&mut self, mut i: usize, owner: &str, scope: &str, depth: usize) -> Result<usize> {
        if depth > 32 {
            return Err(crate::limit(self.spans[i - 1]));
        }
        let fields = matches!(scope, "struct" | "enum");
        while i < self.spans.len() {
            if self.word(i) == "}" {
                return Ok(i + 1);
            }
            if matches!(self.word(i), "," | ";") {
                i += 1;
                continue;
            }
            let begin = i;
            while self.word(i) == "#" && self.word(i + 1) == "[" {
                i = self.skip(i + 1);
            }
            let public = self.word(i) == "pub";
            i += usize::from(public);
            let imported = self.word(i) == "import" && self.word(i + 1) == "fn";
            i += usize::from(imported);
            let kind = match (scope, self.word(i)) {
                ("struct", _) => "field",
                ("enum", _) => "variant",
                (_, "fn") if matches!(scope, "impl" | "interface") => "method",
                (_, "fn") if imported => "import",
                (_, "fn") => "function",
                (_, "struct") => "struct",
                (_, "enum") => "enum",
                (_, "interface") => "interface",
                (_, "module") => "module",
                (_, "impl") => "impl",
                (_, "type") => "type",
                (_, "const") => "const",
                (_, "opaque") => "opaque",
                (_, "import") => {
                    while i < self.spans.len() && self.word(i) != ";" {
                        i += 1;
                    }
                    continue;
                }
                _ => {
                    i = self.skip(i);
                    continue;
                }
            };
            if !fields {
                i += 1;
            }
            let Some(&span) = self.spans.get(i) else {
                break;
            };
            let ident = self.word(i);
            if !ident.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                i += 1;
                continue;
            }
            let name = if owner.is_empty() {
                ident.to_owned()
            } else {
                format!("{owner}::{ident}")
            };
            self.budget = self
                .budget
                .checked_sub(name.len())
                .ok_or_else(|| crate::limit(span))?;
            i += 1;
            let mut angles = 0usize;
            let mut end = None;
            while i < self.spans.len() {
                match self.word(i) {
                    "}" | ";" => break,
                    "," if fields && angles == 0 => break,
                    "<" if fields && end.is_none() => angles += 1,
                    ">" => angles = angles.saturating_sub(1),
                    "=" if matches!(kind, "const" | "field") => {
                        end.get_or_insert(i);
                    }
                    "{" if !fields && kind != "const" && kind != "type" => break,
                    "(" | "[" | "{" => {
                        i = self.skip(i);
                        continue;
                    }
                    _ => {}
                }
                i += 1;
            }
            let start = self.spans[begin].start;
            let stop = self.spans[end.unwrap_or(i) - 1].end;
            let mut docs = self.preceding(start);
            if kind == "module" && self.word(i) == "{" {
                let inner = self.inner(self.spans[i].end, i + 1);
                if !docs.is_empty() && !inner.is_empty() {
                    docs.push('\n');
                }
                docs.push_str(&inner);
            }
            if kind != "impl" || !docs.is_empty() {
                self.output.items.push(Item {
                    name: name.clone(),
                    kind,
                    signature: self.src[start..stop].to_owned(),
                    docs,
                    public,
                    start: span.start,
                    end: span.end,
                });
            }
            if self.word(i) == "{" {
                if matches!(kind, "impl" | "interface" | "module" | "struct" | "enum") {
                    i = self.scope(i + 1, &name, kind, depth + 1)?;
                } else {
                    i = self.skip(i);
                }
            }
        }
        Ok(i)
    }
}

/// Extract source declarations without executing code or resolving dependencies.
/// Syntax recovery is best effort. Use compile for semantic diagnostics.
pub fn extract(src: &str) -> Result<Documentation> {
    let (spans, comments) = lex(src)?;
    let mut reader = Reader {
        src,
        spans,
        comments,
        output: Documentation::default(),
        budget: 4 * crate::MAX_BYTES,
    };
    reader.output.module = reader.inner(0, 0);
    reader.scope(0, "", "", 0)?;
    Ok(reader.output)
}
