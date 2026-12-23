//! Expand test cases before module qualification so normal call resolution,
//! argument checking and source mapping also apply to generated entries.
use super::*;
use std::collections::BTreeSet;

// Bound expansion of a single parameterized test independently of its module.
const MAX_CASES_PER_TEST: usize = 512;

pub(super) struct Case<'a> {
    label: Option<&'a str>,
    span: Span,
    call: Vec<Token<'a>>,
}

fn invalid(span: Span) -> Diagnostic {
    diag(
        "E256",
        "expected #[test], optional #[ignore] and #[case(...)] or #[case::name(...)]",
        span,
    )
}

pub(super) fn prefix<'a>(src: &[Token<'a>], i: &mut usize) -> Result<(Attribute, Vec<Case<'a>>)> {
    let start = src[*i].span;
    let (mut test, mut ignored) = (false, false);
    let mut names = BTreeSet::new();
    let mut cases = vec![];
    while let Some(hash) = src.get(*i).filter(|t| t.text == "#") {
        let get = |n| src.get(n).map(|t: &Token| t.text);
        if get(*i + 1) != Some("[") {
            return Err(invalid(hash.span));
        }
        match get(*i + 2) {
            Some("test" | "ignore") if get(*i + 3) == Some("]") => {
                let flag = if src[*i + 2].text == "test" {
                    &mut test
                } else {
                    &mut ignored
                };
                if std::mem::replace(flag, true) {
                    return Err(diag("E107", "duplicate attribute", hash.span));
                }
                *i += 4;
            }
            Some("case") => {
                *i += 3;
                let label = if get(*i) == Some("::") {
                    let t = src.get(*i + 1).ok_or_else(|| invalid(hash.span))?;
                    if !project::valid(t.text) {
                        return Err(invalid(t.span));
                    }
                    if !names.insert(t.text) {
                        return Err(diag("E256", "duplicate test case name", t.span));
                    }
                    *i += 2;
                    Some(t.text)
                } else {
                    None
                };
                if get(*i) != Some("(") {
                    return Err(invalid(hash.span));
                }
                let end = expand::end(src, *i, "(", ")")?;
                if get(end + 1) != Some("]") {
                    return Err(invalid(hash.span));
                }
                if cases.len() >= MAX_CASES_PER_TEST {
                    return Err(limit(hash.span));
                }
                let mut call = src[*i..=end].to_vec();
                for j in 1..call.len() - 1 {
                    call[j].protected =
                        matches!(call[j - 1].text, "." | "::") || call[j + 1].text == ":";
                }
                cases.push(Case {
                    label,
                    span: Span {
                        start: hash.span.start,
                        end: src[end + 1].span.end,
                    },
                    call,
                });
                *i = end + 2;
            }
            _ => return Err(diag("E108", "incompatible test attribute", hash.span)),
        }
    }
    if !test || *i >= src.len() {
        return Err(invalid(start));
    }
    let attr = if cases.is_empty() {
        Attribute::Test {
            ignored,
            case: false,
        }
    } else {
        Attribute::TestTemplate { ignored }
    };
    Ok((attr, cases))
}

impl<'a> Case<'a> {
    pub(super) fn wrapper(
        self,
        target: Token<'a>,
        index: usize,
        ignored: bool,
        arena: &'a bumpalo::Bump,
    ) -> Result<Vec<Token<'a>>> {
        let s = self.span;
        if target.text.len() > 256 || self.label.is_some_and(|l| l.len() > 256) {
            return Err(limit(s));
        }
        let id = match self.label {
            Some(label) => format!("{}::{label}", target.text),
            None => format!("{}[{index}]", target.text),
        };
        let tok = |text: &'a str| Token::new(text, s);
        let mut item = vec![
            tok("fn"),
            tok(arena.alloc_str(&id)),
            tok("("),
            tok(")"),
            tok("->"),
            tok("bool"),
            tok("{"),
            tok("return"),
            tok(target.text),
        ];
        item[0].attribute = Some(Attribute::Test {
            ignored,
            case: true,
        });
        item.extend(self.call);
        item.extend([tok(";"), tok("}")]);
        Ok(item)
    }
}
