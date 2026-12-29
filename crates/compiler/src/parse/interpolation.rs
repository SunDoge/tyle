//! Emit synthetic calls before name resolution, preserving byte spans on all
//! user expressions. Embedded expressions use the ordinary bounded lexer.
use super::*;
use bumpalo::Bump;
fn fragment<'a>(arena: &'a Bump, src: &str, start: usize, end: usize, tokens: &mut Vec<Token<'a>>) {
    if start != end {
        let span = Span { start, end };
        let quoted = arena.alloc_str(&format!("\"{}\"", &src[start..end]));
        tokens.push(Token::new(quoted, span));
        tokens.push(Token::new(",", span));
    }
}

pub(super) fn string<'a>(
    arena: &'a Bump,
    src: &'a str,
    start: usize,
    depth: usize,
    tokens: &mut Vec<Token<'a>>,
    mut comments: Option<&mut Vec<docs::Comment>>,
) -> Result<usize> {
    let bytes = src.as_bytes();
    let mut pos = start + 1;
    let mut piece = pos;
    let mut active = false;
    while let Some(&c) = bytes.get(pos) {
        let span = Span {
            start: pos,
            end: pos + 1,
        };
        if tokens.len() >= MAX_TOKENS {
            return Err(limit(span));
        }
        match c {
            b'\\' => pos += 2,
            b'"' => {
                if active {
                    fragment(arena, src, piece, pos, tokens);
                    tokens.pop(); // last separator
                    tokens.push(Token::new(")", span));
                } else {
                    tokens.push(Token::new(
                        &src[start..=pos],
                        Span {
                            start,
                            end: pos + 1,
                        },
                    ));
                }
                return Ok(pos + 1);
            }
            b'$' if bytes.get(pos + 1) == Some(&b'{') => {
                if depth >= 16 {
                    return Err(limit(span));
                }
                if !active {
                    let open = Span {
                        start,
                        end: start + 1,
                    };
                    tokens.extend([Token::new("fmt#pieces", open), Token::new("(", open)]);
                    active = true;
                }
                fragment(arena, src, piece, pos, tokens);
                let mark = tokens.len();
                tokens.extend([Token::new("fmt#display", span), Token::new("(", span)]);
                pos = scan(
                    src,
                    pos + 2,
                    Some(arena),
                    depth + 1,
                    tokens,
                    ScanMode {
                        raw: false,
                        comments: comments.as_deref_mut(),
                    },
                    None,
                )?;
                if mark + 2 == tokens.len() {
                    return Err(syntax(span));
                }
                if bytes.get(pos) == Some(&b':') {
                    let fmt = pos + 1;
                    pos = fmt;
                    while pos < bytes.len() && bytes[pos] != b'}' {
                        pos += 1;
                    }
                    if pos == fmt || pos - fmt > 8 {
                        return Err(diag("E241", "invalid format specifier", span));
                    }
                    tokens[mark].text = arena.alloc_str(&format!("fmt#spec{}", &src[fmt..pos]));
                }
                if bytes.get(pos) != Some(&b'}') {
                    return Err(syntax(span));
                }
                let close = Span {
                    start: pos,
                    end: pos + 1,
                };
                tokens.extend([Token::new(")", close), Token::new(",", close)]);
                pos += 1;
                piece = pos;
            }
            _ => pos += 1,
        }
    }
    Err(syntax(Span {
        start,
        end: src.len(),
    }))
}
