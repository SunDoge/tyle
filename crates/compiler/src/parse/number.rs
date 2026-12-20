//! Keep the original decimal until the expected width is known. This avoids
//! rounding f32 literals through an intermediate f64 and preserves -0.0.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Number<'a> {
    digits: &'a str,
    negative: bool,
    pub suffix: Option<Type>,
    pub real: bool,
}
fn invalid(span: Span) -> Diagnostic {
    diag("E104", "invalid or out-of-range numeric literal", span)
}
impl<'a> Number<'a> {
    pub(super) fn parse(t: Token<'a>, negative: bool) -> Result<Self> {
        let (digits, suffix) = if let Some(i) = t.text.find(['i', 'u', 'f']) {
            let (digits, name) = t.text.split_at(i);
            let ty = builtin(name)
                .filter(|t| t.is_numeric())
                .ok_or_else(|| invalid(t.span))?;
            (digits, Some(ty))
        } else {
            (t.text, None)
        };
        Ok(Self {
            digits,
            suffix,
            negative,
            real: digits.contains(['.', 'e', 'E']),
        })
    }
    pub fn default_type(self) -> Type {
        self.suffix
            .unwrap_or(if self.real { Type::F64 } else { Type::I64 })
    }
    pub fn value(self, expected: Option<Type>, span: Span) -> Result<Value> {
        let ty = self
            .suffix
            .or(expected.filter(|t| t.is_numeric() && (!self.real || !t.is_integer())))
            .unwrap_or(self.default_type());
        let fail = || invalid(span);
        if self.real {
            return match ty {
                Type::F32 => {
                    let f = self
                        .digits
                        .parse::<f32>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .ok_or_else(fail)?;
                    Ok(Value::F32(if self.negative { -f } else { f }))
                }
                Type::F64 => {
                    let f = self
                        .digits
                        .parse::<f64>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .ok_or_else(fail)?;
                    Ok(Value::F64(if self.negative { -f } else { f }))
                }
                _ => Err(fail()),
            };
        }
        let magnitude = self.digits.parse::<u64>().map_err(|_| fail())?;
        if self.negative && !ty.can_negate() {
            return Err(fail());
        }
        let n = if self.negative {
            -i128::from(magnitude)
        } else {
            i128::from(magnitude)
        };
        if ty.is_integer() {
            return ty.integer(n).ok_or_else(fail);
        }
        let negative = self.negative;
        match ty {
            Type::F32 if (n as f32) as i128 == n => {
                let x = magnitude as f32;
                Ok(Value::F32(if negative { -x } else { x }))
            }
            Type::F64 if (n as f64) as i128 == n => {
                let x = magnitude as f64;
                Ok(Value::F64(if negative { -x } else { x }))
            }
            _ => {
                let name = ty.name();
                Err(Diagnostic {
                    code: "E229",
                    message: format!("integer literal is not exactly representable as {name}; use {name}(...) for explicit rounding").into(),
                    span,
                })
            }
        }
    }
}
