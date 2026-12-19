//! The host selects the UI vocabulary and the typed layout artifact.
use tyle::{
    Diagnostic, Type, Value,
    extension::{Expr, Expression as E, Extension, FunctionView, Statement as S, Stmt},
    vm::Span,
};

pub struct Component<A>(Box<dyn Fn(FunctionView<'_>) -> Check<A>>);
impl<A> Component<A> {
    pub fn new(extract: impl Fn(FunctionView<'_>) -> Check<A> + 'static) -> Self {
        Self(Box::new(extract))
    }
}
impl<A: 'static> Extension for Component<A> {
    const ATTRIBUTE: &'static str = "component";
    type Artifact = A;
    fn extract(&self, f: FunctionView<'_>) -> Check<A> {
        (self.0)(f)
    }
}

pub type Check<T> = Result<T, Diagnostic>;
pub fn invalid(span: Span, message: &'static str) -> Diagnostic {
    Diagnostic {
        code: "PL001",
        span,
        message: message.into(),
    }
}
pub fn statement<'a>(s: &'a Stmt<'a>) -> Check<&'a Expr<'a>> {
    match &s.kind {
        S::VoidCall(expr) | S::Tail(expr) => Ok(expr),
        _ => Err(invalid(s.span, "expected a UI call")),
    }
}
pub fn one<'a>(body: &'a [Stmt<'a>], span: Span) -> Check<&'a Expr<'a>> {
    let [s] = body else {
        return Err(invalid(span, "expected one statement"));
    };
    statement(s)
}
pub fn integer(e: &Expr, min: i64, max: i64) -> Check<i64> {
    if let E::Number(n) = e.kind
        && let Value::I64(v) = n.value(Some(Type::I64), e.span)?
        && (min..=max).contains(&v)
    {
        return Ok(v);
    }
    Err(invalid(e.span, "expected a static integer in range"))
}
pub fn literal(e: &Expr) -> Check<String> {
    if let E::Data(Type::Str, data) = &e.kind {
        return String::from_utf8(data.to_vec()).map_err(|_| invalid(e.span, "invalid text"));
    }
    Err(invalid(e.span, "expected a string literal"))
}
pub fn named(e: &Expr, name: &str) -> Check<()> {
    if matches!(e.kind,E::Name(n) if n==name) {
        Ok(())
    } else {
        Err(invalid(e.span, "unexpected binding input"))
    }
}
