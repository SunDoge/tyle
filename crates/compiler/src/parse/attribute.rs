//! Resolve compiler-owned attributes before name qualification, generic
//! substitution and staging. The marker stays on the declaration's fn token.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "incremental", derive(serde::Serialize))]
pub(crate) enum Attribute {
    Extension(u16),
    Test { ignored: bool, case: bool },
    TestTemplate { ignored: bool },
    TypePosition,
    GenericType { explicit: bool },
    NoEscape,
    NoSuspend,
    Sendable,
    Suspend,
    State,
    DeriveEq,
    Pure,
    Trailing,
}

pub(super) fn misplaced(span: Span) -> Diagnostic {
    diag(
        "E109",
        "function attribute requires a function definition",
        span,
    )
}

pub(super) fn prefix(src: &[Token], i: &mut usize) -> Result<Option<Attribute>> {
    prefix_with(src, i, None)
}
pub(super) fn prefix_with(
    src: &[Token],
    i: &mut usize,
    extensions: Option<&extension::Compiler>,
) -> Result<Option<Attribute>> {
    let mut found = None;
    while let Some(hash) = src.get(*i).filter(|t| t.text == "#") {
        if src.get(*i + 2).is_some_and(|t| t.text == "derive") {
            if found.is_some()
                || !src[*i..]
                    .iter()
                    .take(7)
                    .map(|t| t.text)
                    .eq(["#", "[", "derive", "(", "Eq", ")", "]"])
                || !matches!(src.get(*i + 7).map(|t| t.text), Some("struct" | "enum"))
            {
                return Err(diag(
                    "E106",
                    "expected #[derive(Eq)] on a struct or enum",
                    hash.span,
                ));
            }
            *i += 7;
            return Ok(Some(Attribute::DeriveEq));
        }
        let malformed = || diag("E106", "expected #[name] without arguments", hash.span);
        let [_, left, name, right, ..] = &src[*i..] else {
            return Err(malformed());
        };
        if left.text != "[" || right.text != "]" || !ident(name.text.as_bytes()[0]) {
            return Err(malformed());
        }
        let attr = match name.text {
            "sendable" => Attribute::Sendable,
            "no_suspend" => Attribute::NoSuspend,
            "suspend" => Attribute::Suspend,
            "state" => Attribute::State,
            "test" => Attribute::Test {
                ignored: false,
                case: false,
            },
            "pure" => Attribute::Pure,
            "trailing" => Attribute::Trailing,
            _ if let Some(id) = extensions.and_then(|c| c.id(name.text)) => {
                Attribute::Extension(id)
            }
            _ => {
                return Err(Diagnostic {
                    code: "E105",
                    message: format!("unknown attribute #[{}]", name.text).into(),
                    span: name.span,
                });
            }
        };
        if let Some(previous) = found {
            return Err(if previous == attr {
                diag("E107", "duplicate attribute", name.span)
            } else {
                diag("E108", "function attributes cannot be combined", name.span)
            });
        }
        found = Some(attr);
        *i += 4;
        if attr == Attribute::State {
            if src.get(*i).is_none_or(|t| t.text != "struct")
                || src.get(*i + 2).is_none_or(|t| t.text != "{")
            {
                return Err(diag(
                    "E237",
                    "state requires a non-generic struct",
                    hash.span,
                ));
            }
        } else if matches!(attr, Attribute::Extension(_))
            && src.get(*i).is_some_and(|t| t.text == "struct")
        {
            if src.get(*i + 2).is_none_or(|t| t.text != "{") {
                return Err(misplaced(hash.span));
            }
        } else if attr == Attribute::Suspend
            || matches!(attr, Attribute::Trailing | Attribute::NoSuspend)
                && src.get(*i).is_some_and(|t| t.text == "import")
        {
            if src.get(*i).is_none_or(|t| t.text != "import") {
                return Err(misplaced(hash.span));
            }
        } else if !matches!(src.get(*i).map(|t| t.text), Some("fn" | "#" | "pub")) {
            return Err(misplaced(hash.span));
        }
    }
    Ok(found)
}

// Strip only parameter attributes in the outer function signature. Keep the
// direct callback signature for annotation parsing (including exact Type<T>).
pub(super) fn parameters(item: &mut Vec<Token>) -> Result<()> {
    let mut depth = 0usize;
    let mut read = 0;
    let mut write = 0;
    while read < item.len() {
        match item[read].text {
            "{" if depth == 0 => break,
            "(" => depth += 1,
            ")" if depth == 1 => break,
            ")" => depth = depth.saturating_sub(1),
            "#" if depth == 1 && matches!(item[read - 1].text, "(" | ",") => {
                let [hash, l, attr, r, _, colon, ty, ..] = &item[read..] else {
                    return Err(misplaced(item[read].span));
                };
                if (l.text, attr.text, r.text, colon.text, ty.text)
                    != ("[", "noescape", "]", ":", "fn")
                    || item[0].public
                    || item[2].text == "<"
                    || !matches!(
                        item[0].attribute,
                        None | Some(Attribute::Trailing | Attribute::NoSuspend)
                    )
                {
                    return Err(diag(
                        "E109",
                        "expected #[noescape] on the final callback of a concrete local function",
                        hash.span,
                    ));
                }
                read += 4;
                item[read].attribute = Some(Attribute::NoEscape);
            }
            _ => {}
        }
        item[write] = item[read];
        write += 1;
        read += 1;
    }
    item.copy_within(read.., write);
    item.truncate(write + item.len() - read);
    Ok(())
}

pub(super) struct FieldAttribute<'a> {
    rule: JsonField,
    use_field_default: bool,
    default: Option<(bool, Token<'a>)>,
}
fn invalid_field(s: Span) -> Diagnostic {
    diag("E242", "invalid or duplicate JSON field rule", s)
}
impl FieldAttribute<'_> {
    pub(super) fn resolve(mut self, ty: Type, field: Option<&Expr>) -> Result<JsonField> {
        if self.use_field_default {
            let err = || {
                diag(
                    "E242",
                    "#[json(default)] requires a numeric, bool or str field default",
                    self.rule.span,
                )
            };
            let expr = field.ok_or_else(err)?;
            self.rule.default = Some(match &expr.kind {
                Expression::Literal(Value::Bool(b)) if ty == Type::Bool => {
                    JsonDefault::Scalar(Value::Bool(*b))
                }
                Expression::Number(n) if ty.is_numeric() => {
                    JsonDefault::Scalar(n.value(Some(ty), expr.span)?)
                }
                Expression::Data(Type::Str, data) if ty == Type::Str => {
                    JsonDefault::Text(String::from_utf8(data.to_vec()).map_err(|_| err())?)
                }
                _ => return Err(err()),
            });
        }
        if let Some((negative, t)) = self.default {
            if field.is_some() {
                return Err(diag(
                    "E242",
                    "use #[json(default)] to reuse the field default",
                    t.span,
                ));
            }
            let d = match t.text {
                "true" | "false" if !negative && ty == Type::Bool => {
                    JsonDefault::Scalar(Value::Bool(t.text == "true"))
                }
                s if !negative && ty == Type::Str => {
                    JsonDefault::Text(serde_json::from_str(s).map_err(|_| invalid_field(t.span))?)
                }
                s if ty.is_numeric() && s.starts_with(|c: char| c.is_ascii_digit()) => {
                    let v = number::Number::parse(t, negative)?.value(Some(ty), t.span)?;
                    if v.ty() != ty {
                        return Err(invalid_field(t.span));
                    }
                    JsonDefault::Scalar(v)
                }
                _ => return Err(invalid_field(t.span)),
            };
            self.rule.default = Some(d);
        }
        Ok(self.rule)
    }
}
impl<'a> Parser<'a> {
    pub(super) fn json_attribute(&mut self) -> Result<FieldAttribute<'a>> {
        let span = self.take()?.span;
        for token in ["[", "json", "("] {
            self.expect(token)?;
        }
        let mut attr = FieldAttribute {
            rule: JsonField {
                span,
                ..Default::default()
            },
            use_field_default: false,
            default: None,
        };
        loop {
            let key = self.take()?;
            if key.text != "default" {
                self.expect("=")?;
            }
            match key.text {
                "rename" if attr.rule.rename.is_none() => {
                    attr.rule.rename = Some(
                        serde_json::from_str(self.take()?.text)
                            .map_err(|_| invalid_field(key.span))?,
                    );
                }
                "validate" if attr.rule.validate.is_none() => {
                    attr.rule.validate = Some(self.name()?.text.into())
                }
                "default" if attr.default.is_none() && !attr.use_field_default => {
                    if self.eat("=") {
                        attr.default = Some((self.eat("-"), self.take()?));
                    } else {
                        attr.use_field_default = true;
                    }
                }
                _ => return Err(invalid_field(key.span)),
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        self.expect("]")?;
        Ok(attr)
    }
}
