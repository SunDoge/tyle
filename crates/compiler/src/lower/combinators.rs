use super::*;

// Evaluate argument expressions in the preheader, but only invoke a mapping
// function on the matching variant. All field accesses remain checked IR.
impl<'a> Builder<'a> {
    pub(super) fn combinator(
        &mut self,
        x: Reg,
        name: Token,
        args: &[Expr<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Option<Reg>> {
        let t = self.regs[x];
        let (ok, err) = if let Some(a) = self.types.option_element(t) {
            (a, None)
        } else if let Some((a, b)) = self.types.result_parts(t) {
            (a, Some(b))
        } else {
            return Ok(None);
        };
        let op = match (name.text, err) {
            ("context", None) => "ok_or",
            ("with_context", None) => "ok_or_else",
            ("with_context", Some(_)) => "map_err",
            (op, _) => op,
        };
        if matches!(
            (op, err),
            ("is_none" | "is_some", None) | ("is_ok" | "is_err", Some(_))
        ) {
            if !args.is_empty() {
                return Err(arity(s));
            }
            let flag = self.reg(Type::Bool, s)?;
            self.emit(
                Op::Is(flag, x, usize::from(matches!(op, "is_none" | "is_err"))),
                s,
            );
            return Ok(Some(flag));
        }
        match op {
            "flatten" | "transpose" | "ok" | "err" => {
                if !args.is_empty() {
                    return Err(arity(s));
                }
                let out = match op {
                    "flatten" => self.flatten(x, ok, err, s)?,
                    "transpose" => self.transpose(x, ok, err, s)?,
                    _ => {
                        let e = err.ok_or_else(|| mismatch(s))?;
                        let (tag, ty) = if op == "ok" { (0, ok) } else { (1, e) };
                        let option = self.specialization("Option", &[ty], s)?;
                        let dest = self.reg(option, s)?;
                        let miss = self.unless_tag(x, tag, s)?;
                        let v = self.payload(x, tag, s)?;
                        self.emit(Op::Pack(dest, 0, Box::new([v])), s);
                        let done = self.otherwise(miss, s);
                        self.emit(Op::Pack(dest, 1, Box::new([])), s);
                        self.patch(done);
                        dest
                    }
                };
                return Ok(Some(out));
            }
            "filter" | "ok_or" | "ok_or_else" if err.is_some() => return Ok(None),
            "context" | "filter" | "ok_or" | "ok_or_else" | "unwrap_or_else" | "or_else"
            | "unwrap_or" | "map" | "and_then" | "map_err" => {}
            _ => return Ok(None),
        }
        let [arg] = args else {
            return Err(arity(s));
        };
        match op {
            "filter" => self.filter_option(x, ok, arg, s),
            "ok_or" | "ok_or_else" | "unwrap_or_else" | "or_else" => {
                self.recover(x, (ok, err), op, arg, expected, s)
            }
            _ => self.map_variant(x, ok, err, op, arg, s),
        }
        .map(Some)
    }

    // A selector is a qualified unary enum variant, not a first-class
    // constructor. Pack it only on the Err edge, preserving the original source.
    fn wrap_source(&mut self, source: Reg, arg: &Expr<'a>) -> Result<Reg> {
        let invalid = || {
            diag(
                "E211",
                "Result.context expects Error::Variant with one source field; use with_context for a callback",
                arg.span,
            )
        };
        let Expression::Construct(Some(ty), name, Shape::Unit, _, false) = &arg.kind else {
            return Err(invalid());
        };
        let Some(Kind::Enum(variants)) = self.types.descriptor(*ty).map(|d| &d.kind) else {
            return Err(invalid());
        };
        let tag = variants
            .iter()
            .position(|v| v.name == name.text)
            .ok_or_else(invalid)?;
        let variant = &variants[tag];
        let [(_, source_ty)] = variant.fields.as_slice() else {
            return Err(invalid());
        };
        if variant.shape != Shape::Tuple {
            return Err(invalid());
        }
        self.require(source, Annotation::plain(*source_ty), arg.span)?;
        let wrapped = self.reg(*ty, arg.span)?;
        self.emit(Op::Pack(wrapped, tag, Box::new([source])), arg.span);
        Ok(wrapped)
    }

    fn filter_option(&mut self, x: Reg, ok: Type, arg: &Expr<'a>, s: Span) -> Result<Reg> {
        let t = self.regs[x];
        let cb = self.prepare_callback(arg, &[ok])?;
        let dest = self.reg(t, s)?;
        let empty = self.unless_tag(x, 0, s)?;
        let value = self.payload(x, 0, s)?;
        let keep = self.apply(arg, cb, &[value], Some(Annotation::plain(Type::Bool)))?;
        self.require(keep, Annotation::plain(Type::Bool), arg.span)?;
        let rejected = self.emit(Op::JumpIfFalse(keep, 0), s);
        self.emit(Op::Move(dest, x), s);
        let done = self.otherwise(rejected, s);
        self.patch(empty);
        self.emit(Op::Pack(dest, 1, Box::new([])), s);
        self.patch(done);
        Ok(dest)
    }

    fn recover(
        &mut self,
        x: Reg,
        parts: (Type, Option<Type>),
        op: &str,
        arg: &Expr<'a>,
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        let (ok, err) = parts;
        let t = self.regs[x];
        let result_hint =
            expected.and_then(|a| self.types.result_parts(a.ty).map(|(_, e)| (a.ty, e)));
        let hint = match op {
            "unwrap_or_else" => Some(ok),
            "or_else" if err.is_none() => Some(t),
            "or_else" => result_hint.map(|(result, _)| result),
            _ => result_hint.map(|(_, error)| error),
        }
        .map(Annotation::plain);
        // Lower the failure arm first: its callback can determine a new error type.
        let eager = if op == "ok_or" {
            Some(self.contextual(arg, hint)?)
        } else {
            None
        };
        let cb = if eager.is_none() {
            self.prepare_callback(arg, err.as_slice())?
        } else {
            None
        };
        let success = self.unless_tag(x, 1, s)?;
        let fallback = if let Some(r) = eager {
            r
        } else {
            let input = err.map(|_| self.payload(x, 1, s)).transpose()?;
            self.apply(arg, cb, input.as_slice(), hint)?
        };
        let ty = self.regs[fallback];
        let dest = match op {
            "ok_or" | "ok_or_else" => {
                let out = self.result_type(ok, ty, s)?;
                let dest = self.reg(out, s)?;
                self.emit(Op::Pack(dest, 1, Box::new([fallback])), s);
                dest
            }
            _ => {
                if op == "unwrap_or_else" {
                    self.require(fallback, Annotation::plain(ok), arg.span)?;
                } else if err.is_none() {
                    self.require(fallback, Annotation::plain(t), arg.span)?;
                } else if !matches!(self.types.result_parts(ty), Some((a, _)) if a == ok) {
                    return Err(mismatch(arg.span));
                }
                let dest = self.reg(ty, s)?;
                self.emit(Op::Move(dest, fallback), s);
                dest
            }
        };
        let done = self.otherwise(success, s);
        if op == "or_else" && ty == t {
            self.emit(Op::Move(dest, x), s);
        } else {
            let v = self.payload(x, 0, s)?;
            if op == "unwrap_or_else" {
                self.emit(Op::Move(dest, v), s);
            } else {
                self.emit(Op::Pack(dest, 0, Box::new([v])), s);
            }
        }
        self.patch(done);
        Ok(dest)
    }

    fn map_variant(
        &mut self,
        x: Reg,
        ok: Type,
        err: Option<Type>,
        op: &str,
        arg: &Expr<'a>,
        s: Span,
    ) -> Result<Reg> {
        let tag = usize::from(matches!(op, "map_err" | "context"));
        let input = if tag == 0 {
            ok
        } else {
            err.ok_or_else(|| mismatch(s))?
        };
        let fallback = if op == "unwrap_or" {
            Some(self.check(arg, ok)?)
        } else {
            None
        };
        let message = if op == "context"
            && input == Type::Str
            && !matches!(
                arg.kind,
                Expression::Construct(Some(_), _, Shape::Unit, _, false)
            ) {
            Some(self.check(arg, Type::Str)?)
        } else {
            None
        };
        let cb = if fallback.is_none() && op != "context" {
            self.prepare_callback(arg, &[input])?
        } else {
            None
        };
        let miss = self.unless_tag(x, tag, s)?;
        let payload = self.payload(x, tag, s)?;
        let dest = if fallback.is_some() {
            let dest = self.reg(ok, s)?;
            self.emit(Op::Move(dest, payload), s);
            dest
        } else {
            let y = if let Some(message) = message {
                let sep = self.text_reg(": ", s)?;
                self.native(
                    Native::Library(Library::Pieces),
                    vec![message, sep, payload],
                    s,
                )?
            } else if op == "context" {
                self.wrap_source(payload, arg)?
            } else {
                self.apply(arg, cb, &[payload], None)?
            };
            let mapped = self.regs[y];
            if op == "and_then" {
                let valid = match err {
                    None => self.types.option_element(mapped).is_some(),
                    Some(e) => self
                        .types
                        .result_parts(mapped)
                        .is_some_and(|(_, other)| e == other),
                };
                if !valid {
                    return Err(mismatch(arg.span));
                }
                let dest = self.reg(mapped, s)?;
                self.emit(Op::Move(dest, y), s);
                dest
            } else {
                let ty = match err {
                    None => self.specialization("Option", &[mapped], s)?,
                    Some(_) if tag == 1 => self.result_type(ok, mapped, s)?,
                    Some(e) => self.result_type(mapped, e, s)?,
                };
                let dest = self.reg(ty, s)?;
                self.emit(Op::Pack(dest, tag, Box::new([y])), s);
                dest
            }
        };
        let done = self.otherwise(miss, s);
        if let Some(r) = fallback {
            self.emit(Op::Move(dest, r), s);
        } else {
            let field = err.map(|_| self.payload(x, 1 - tag, s)).transpose()?;
            self.emit(Op::Pack(dest, 1 - tag, field.as_slice().into()), s);
        }
        self.patch(done);
        Ok(dest)
    }

    fn unless_tag(&mut self, x: Reg, tag: usize, s: Span) -> Result<usize> {
        let flag = self.reg(Type::Bool, s)?;
        self.emit(Op::Is(flag, x, tag), s);
        Ok(self.emit(Op::JumpIfFalse(flag, 0), s))
    }
    fn otherwise(&mut self, miss: usize, s: Span) -> usize {
        let done = self.emit(Op::Jump(0), s);
        self.patch(miss);
        done
    }
    fn payload(&mut self, x: Reg, tag: usize, s: Span) -> Result<Reg> {
        let ty = self
            .types
            .variant(self.regs[x], tag)
            .and_then(|v| v.fields.first())
            .ok_or_else(|| mismatch(s))?
            .1;
        let r = self.reg(ty, s)?;
        self.emit(Op::Read(r, x, tag, 0), s);
        Ok(r)
    }
    fn flatten(&mut self, x: Reg, inner: Type, err: Option<Type>, s: Span) -> Result<Reg> {
        let valid = match err {
            None => self.types.option_element(inner).is_some(),
            Some(e) => self
                .types
                .result_parts(inner)
                .is_some_and(|(_, other)| e == other),
        };
        if !valid {
            return Err(mismatch(s));
        }
        let dest = self.reg(inner, s)?;
        let miss = self.unless_tag(x, 0, s)?;
        self.emit(Op::Read(dest, x, 0, 0), s);
        let done = self.otherwise(miss, s);
        self.copy_failure(x, dest, err, s)?;
        self.patch(done);
        Ok(dest)
    }
    // Both enums use tag 0 for the value. Tag 1 carries a field only for Result.
    fn copy_failure(&mut self, x: Reg, dest: Reg, err: Option<Type>, s: Span) -> Result<()> {
        let field = err.map(|_| self.payload(x, 1, s)).transpose()?;
        self.emit(Op::Pack(dest, 1, field.as_slice().into()), s);
        Ok(())
    }
    fn transpose(&mut self, x: Reg, inner: Type, err: Option<Type>, s: Span) -> Result<Reg> {
        let (value, error) = if let Some(e) = err {
            (
                self.types
                    .option_element(inner)
                    .ok_or_else(|| mismatch(s))?,
                e,
            )
        } else {
            self.types.result_parts(inner).ok_or_else(|| mismatch(s))?
        };
        let option = self.specialization("Option", &[value], s)?;
        let result = self.result_type(value, error, s)?;
        let (nested, output) = if err.is_some() {
            (result, self.specialization("Option", &[result], s)?)
        } else {
            (option, self.result_type(option, error, s)?)
        };
        let dest = self.reg(output, s)?;
        let wrapped = self.reg(nested, s)?;
        let outer_failure = self.unless_tag(x, 0, s)?;
        let y = self.payload(x, 0, s)?;
        let inner_failure = self.unless_tag(y, 0, s)?;
        let v = self.payload(y, 0, s)?;
        self.emit(Op::Pack(wrapped, 0, Box::new([v])), s);
        let wrap = self.otherwise(outer_failure, s);
        self.copy_failure(x, wrapped, err, s)?;
        self.patch(wrap);
        self.emit(Op::Pack(dest, 0, Box::new([wrapped])), s);
        let done = self.otherwise(inner_failure, s);
        self.copy_failure(y, dest, self.types.result_parts(inner).map(|(_, e)| e), s)?;
        self.patch(done);
        Ok(dest)
    }
}
