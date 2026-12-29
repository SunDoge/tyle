//! Two directions at an expression boundary. Inference synthesizes the type;
//! checking also passes the expected type into introduction forms. Only an
//! uncommitted literal can acquire a different numeric representation.
use super::*;

impl Expr<'_> {
    // Only inspect syntax. Do not evaluate a sibling, resolve names outside
    // their branch scope, or change inference for already typed expressions.
    pub(super) fn needs_constructor_hint(&self) -> bool {
        matches!(
            self.kind,
            Expression::Record(..)
                | Expression::MapLiteral(None, _)
                | Expression::Construct(None, ..)
        )
    }

    pub(super) fn constructor_type(&self) -> Option<Type> {
        match self.kind {
            Expression::Construct(Some(t), ..)
            | Expression::MapLiteral(Some(t), _)
            | Expression::Update(t, ..) => Some(t),
            _ => None,
        }
    }
}

impl Annotation {
    pub(super) fn plain(ty: Type) -> Self {
        Self { ty, exact: None }
    }

    fn display(self, types: &Registry) -> String {
        match self.exact {
            Some(t) => format!("Type<{}>", types.name(t)),
            None => types.name(self.ty).into(),
        }
    }
}

impl<'a> Builder<'a> {
    pub(super) fn annotation(&self, r: Reg) -> Annotation {
        Annotation {
            ty: self.regs[r],
            exact: self.known[r],
        }
    }
    pub(super) fn require(&self, r: Reg, expected: Annotation, span: Span) -> Result<Reg> {
        let actual = self.annotation(r);
        if actual.ty != expected.ty || expected.exact.is_some() && actual.exact != expected.exact {
            return Err(Diagnostic {
                code: "E202",
                message: format!(
                    "expected {}, found {}",
                    expected.display(self.types),
                    actual.display(self.types)
                )
                .into(),
                span,
            });
        }
        Ok(r)
    }
    pub(super) fn check(&mut self, e: &Expr<'a>, ty: Type) -> Result<Reg> {
        self.annotated(e, Annotation::plain(ty))
    }
    pub(super) fn annotated(&mut self, e: &Expr<'a>, expected: Annotation) -> Result<Reg> {
        let r = self.elaborate(e, Some(expected))?;
        self.coerce_interface(r, expected, e.span)
    }
    pub(super) fn contextual(&mut self, e: &Expr<'a>, expected: Option<Annotation>) -> Result<Reg> {
        match expected {
            Some(t) => self.annotated(e, t),
            None => self.infer(e),
        }
    }
    pub(super) fn infer(&mut self, e: &Expr<'a>) -> Result<Reg> {
        self.elaborate(e, None)
    }

    // Unsuffixed operands can take the other operand's width, but an
    // integer token and a floating token never silently promote each other.
    pub(super) fn operands(
        &mut self,
        left: &Expr<'a>,
        right: &Expr<'a>,
        hint: Option<Annotation>,
    ) -> Result<(Reg, Reg)> {
        use Expression::Number;
        let compatible = |real: bool, ty: Type| ty.is_numeric() && real != ty.is_integer();
        if let Number(n) = left.kind
            && n.suffix.is_none()
        {
            // Keep the PC of the first operand, even if the second traps.
            let a = self.reg(n.default_type(), left.span)?;
            let pc = self.emit(Op::Const(a, Value::I64(0)), left.span);
            let context = hint.filter(|t| compatible(n.real, t.ty));
            let b = if matches!(right.kind,Number(other) if other.real!=n.real && other.suffix.is_none())
            {
                self.infer(right)?
            } else {
                self.contextual(right, context)?
            };
            let ty = self.regs[b];
            let v = n.value(compatible(n.real, ty).then_some(ty), left.span)?;
            self.code[pc].op = Op::Const(a, v);
            self.regs[a] = v.ty();
            self.require(a, Annotation::plain(ty), left.span)?;
            Ok((a, b))
        } else {
            let a = self.contextual(left, hint)?;
            let ty = self.regs[a];
            let b = if matches!(right.kind,Number(n) if !compatible(n.real,ty)) {
                let b = self.infer(right)?;
                self.require(b, Annotation::plain(ty), right.span)?
            } else {
                self.check(right, ty)?
            };
            Ok((a, b))
        }
    }
}
