//! Bounded cache of normalized, grouped source syntax. Names, imports, and
//! types are resolved again against the current graph.
use super::*;
use std::{collections::VecDeque, ops::Range};

const MAX_BYTES: usize = 4 << 20;
const MAX_FILES: usize = 128;
pub(super) const MAX_FILE_TOKENS: usize = 2048;

#[derive(Default)]
pub(super) struct Cache {
    pub(super) prefix: Prefix,
    files: VecDeque<Entry>,
    bytes: usize,
    pub(super) hits: usize,
}

struct Entry {
    path: String,
    source: Vec<u8>,
    text: String,
    groups: Vec<Vec<FrozenToken>>,
    token_count: usize,
    bytes: usize,
}

struct FrozenToken {
    token: Token<'static>,
    text: Range<usize>,
    assertion: Option<Vec<Self>>,
}

impl FrozenToken {
    fn freeze(token: Token<'_>, text: &mut String) -> Self {
        let start = text.len();
        text.push_str(token.text);
        let range = start..text.len();
        Self {
            token: Token {
                text: "",
                assertion: None,
                ..token
            },
            text: range,
            assertion: token.assertion.map(|tokens| {
                tokens
                    .iter()
                    .map(|&token| Self::freeze(token, text))
                    .collect()
            }),
        }
    }

    fn thaw<'a>(&self, text: &'a str, arena: &'a Bump, start: usize) -> Token<'a> {
        let assertion = self.assertion.as_ref().map(|tokens| {
            &*arena.alloc_slice_fill_iter(tokens.iter().map(|token| token.thaw(text, arena, start)))
        });
        let mut token = Token {
            text: &text[self.text.clone()],
            assertion,
            ..self.token
        };
        shift_span(&mut token.span, start);
        token
    }

    fn size(&self) -> usize {
        size_of::<Self>()
            + self
                .assertion
                .iter()
                .flatten()
                .map(Self::size)
                .sum::<usize>()
    }
}

pub(super) fn shift_span(span: &mut Span, start: usize) {
    span.start += start;
    span.end += start;
}

pub(super) fn shift_token<'a>(token: &mut Token<'a>, start: usize, arena: &'a Bump) {
    shift_span(&mut token.span, start);
    if let Some(assertion) = token.assertion {
        let assertion = arena.alloc_slice_copy(assertion);
        for token in &mut *assertion {
            shift_token(token, start, arena);
        }
        token.assertion = Some(assertion);
    }
}

impl Cache {
    pub(super) fn get<'a>(
        &mut self,
        file: &File,
        arena: &'a Bump,
        remaining_tokens: usize,
        at: Span,
    ) -> Result<Option<(usize, Vec<Vec<Token<'a>>>)>> {
        let Some(index) = self
            .files
            .iter()
            .position(|entry| entry.path == file.path && entry.source == file.bytes)
        else {
            return Ok(None);
        };
        let entry = self.files.remove(index).unwrap();
        let count = entry.token_count;
        if count > remaining_tokens {
            self.files.push_back(entry);
            return Err(limit(at));
        }
        let text = arena.alloc_str(&entry.text);
        let groups = entry
            .groups
            .iter()
            .map(|group| {
                group
                    .iter()
                    .map(|token| token.thaw(text, arena, file.start))
                    .collect()
            })
            .collect();
        self.files.push_back(entry);
        self.hits += 1;
        Ok(Some((count, groups)))
    }

    pub(super) fn insert(&mut self, file: &File, token_count: usize, groups: &[Vec<Token<'_>>]) {
        let mut text = String::new();
        let groups: Vec<Vec<_>> = groups
            .iter()
            .map(|group| {
                group
                    .iter()
                    .map(|&token| FrozenToken::freeze(token, &mut text))
                    .collect()
            })
            .collect();
        let bytes = file.bytes.len()
            + file.path.len()
            + text.capacity()
            + size_of::<Entry>()
            + groups.capacity() * size_of::<Vec<FrozenToken>>()
            + groups
                .iter()
                .flatten()
                .map(FrozenToken::size)
                .sum::<usize>();
        if bytes > MAX_BYTES {
            return;
        }
        if let Some(index) = self.files.iter().position(|entry| entry.path == file.path) {
            self.bytes -= self.files.remove(index).unwrap().bytes;
        }
        while self.files.len() >= MAX_FILES || self.bytes + bytes > MAX_BYTES {
            self.bytes -= self.files.pop_front().unwrap().bytes;
        }
        self.files.push_back(Entry {
            path: file.path.clone(),
            source: file.bytes.clone(),
            text,
            groups,
            token_count,
            bytes,
        });
        self.bytes += bytes;
    }
}

// Cache lexical data only. A changed declaration can invalidate types even
// before the edit, so expansion and checking always run over the full input.
#[derive(Default)]
pub(super) struct Prefix {
    source: String,
    text: String,
    tokens: Vec<(Span, Range<usize>)>,
    checkpoints: Vec<(usize, usize)>,
    pub(super) reused: usize,
}

impl Prefix {
    pub(super) fn lex<'a>(
        &mut self,
        src: &'a str,
        arena: &'a Bump,
        target: Target,
    ) -> Result<Vec<Token<'a>>> {
        let common = self
            .source
            .bytes()
            .zip(src.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let keep = self.checkpoints.partition_point(|&(pos, _)| pos <= common);
        self.checkpoints.truncate(keep);
        let (pos, count) = self.checkpoints.last().copied().unwrap_or_default();
        self.tokens.truncate(count);
        self.text
            .truncate(self.tokens.last().map_or(0, |(_, r)| r.end));
        self.source.truncate(pos);
        let text = arena.alloc_str(&self.text);
        let mut tokens: Vec<_> = self
            .tokens
            .iter()
            .map(|(span, r)| Token::new(&text[r.clone()], *span))
            .collect();
        self.reused = count;
        if let Err(error) = scan(
            src,
            pos,
            Some(arena),
            0,
            &mut tokens,
            ScanMode::default(),
            Some(&mut self.checkpoints),
        ) {
            self.checkpoints.truncate(keep);
            return Err(error);
        }
        normalize_widths(&mut tokens[count..], arena, target);
        // Keep only complete restart points and cap the extra token storage.
        self.checkpoints.retain(|&(_, n)| n <= 16384);
        let (end, total) = self.checkpoints.last().copied().unwrap_or_default();
        self.source.push_str(&src[pos..end]);
        for t in &tokens[count..total] {
            let offset = self.text.len();
            self.text.push_str(t.text);
            self.tokens.push((t.span, offset..self.text.len()));
        }
        tokens.push(Token::new(
            "",
            Span {
                start: src.len(),
                end: src.len(),
            },
        ));
        Ok(tokens)
    }
}
