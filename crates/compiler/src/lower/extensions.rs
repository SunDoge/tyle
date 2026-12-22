use super::*;
impl<'a> Builder<'a> {
    pub(super) fn native(&mut self, n: Native, inputs: Vec<Reg>, s: Span) -> Result<Reg> {
        if matches!(n, Native::Length)
            && let [r] = inputs.as_slice()
            && let Some((_, len)) = self.types.fixed_array(self.regs[*r])
        {
            return self.literal(Value::I64(len as i64), s);
        }
        if self.pure
            && matches!(
                n,
                Native::Provider(..)
                    | Native::Action
                    | Native::Host(..)
                    | Native::Defer(..)
                    | Native::Start(..)
                    | Native::Suspend(..)
                    | Native::CellNew(_)
                    | Native::CellGet
                    | Native::CellSet
                    | Native::CellPush
                    | Native::CellInsertUnique
                    | Native::CellRemoveValue
                    | Native::Intern
            )
        {
            return Err(pure::violation(s));
        }
        let ts = inputs.iter().map(|&r| self.regs[r]).collect::<Vec<_>>();
        let t = n.signature(self.types, &ts).ok_or_else(|| mismatch(s))?;
        let r = self.reg(t, s)?;
        self.emit(Op::Native(r, n, inputs.into()), s);
        Ok(r)
    }
    pub(super) fn builtin(&mut self, name: &str, args: &[Expr<'a>], s: Span) -> Result<Reg> {
        if let Some(output) = OUTPUT_FUNCTIONS.iter().find(|f| f.name == name) {
            let [arg] = args else { return Err(arity(s)) };
            let input = self.check(arg, Type::Str)?;
            let unit = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
            return self.native(
                Native::Host(output.import.into(), Box::new([Type::Str]), unit),
                vec![input],
                s,
            );
        }
        if let Some(op) = library::function(name, s)? {
            return self.library_function(op, args, s);
        }
        let expected = match self
            .types
            .lookup(name)
            .and_then(|t| self.types.descriptor(t))
            .map(|d| &d.kind)
        {
            Some(Kind::Array(t) | Kind::Cell(t)) => Some(Annotation::plain(*t)),
            _ => None,
        };
        let regs = args
            .iter()
            .map(|arg| self.contextual(arg, expected))
            .collect::<Result<Vec<_>>>()?;
        let n = match name {
            "build::action" => Native::Action,
            "schema::validate" => {
                let [value] = regs.as_slice() else {
                    return Err(arity(s));
                };
                let t = self.regs[*value];
                let r = self.reg(self.result_type(t, Type::Str, s)?, s)?;
                self.emit(Op::Pack(r, 0, Box::new([*value])), s);
                self.validate_decoded(r, t, s)?;
                return Ok(r);
            }
            "json::encode" => Native::Encode(self.result_type(Type::Str, Type::Str, s)?),
            "json::decode" | "dep::get" => {
                let t = regs
                    .first()
                    .and_then(|&r| self.known[r].as_ref())
                    .ok_or_else(|| {
                        diag(
                            "E221",
                            "a statically known or narrowed schema is required",
                            s,
                        )
                    })?;
                let out = self.result_type(*t, Type::Str, s)?;
                if name == "dep::get" {
                    Native::Provider(*t, out)
                } else {
                    Native::Decode(*t, out)
                }
            }
            _ => {
                let ty = self.types.lookup(name).ok_or_else(|| unknown(name, s))?;
                match self.types.descriptor(ty).map(|d| &d.kind) {
                    Some(Kind::Array(_)) => Native::Array(ty),
                    Some(Kind::Cell(_)) => Native::CellNew(ty),
                    Some(Kind::Map(..)) => Native::Map(ty),
                    _ => return Err(mismatch(s)),
                }
            }
        };
        let decoded = if let Native::Decode(t, _) = n {
            Some(t)
        } else {
            None
        };
        let r = self.native(n, regs, s)?;
        if let Some(t) = decoded {
            self.validate_decoded(r, t, s)?;
        }
        Ok(r)
    }
    pub(super) fn field(&mut self, e: &Expr<'a>, name: Token, s: Span) -> Result<Reg> {
        if let Expression::Call("type_info", args) = &e.kind {
            let [arg] = args.as_slice() else {
                return Err(arity(e.span));
            };
            let source = self.check(arg, Type::Type)?;
            let n = match name.text {
                "fields" => Native::Fields,
                "variants" => Native::Variants,
                "methods" => Native::Methods,
                "name" => Native::Name,
                _ => return Err(unknown(name.text, name.span)),
            };
            return self.native(n, vec![source], s);
        }
        let source = self.infer(e)?;
        let t = self.regs[source];
        let Some(Kind::Struct(v)) = self.types.descriptor(t).map(|d| &d.kind) else {
            return Err(mismatch(s));
        };
        let (index, (_, ty)) = v
            .fields
            .iter()
            .enumerate()
            .find(|(_, f)| f.0 == name.text)
            .ok_or_else(|| unknown(name.text, name.span))?;
        let r = self.reg(*ty, s)?;
        self.emit(Op::Read(r, source, 0, index), s);
        Ok(r)
    }
}
