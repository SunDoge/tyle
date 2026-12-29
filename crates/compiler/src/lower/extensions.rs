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
                    | Native::Channel(_)
                    | Native::ScopeBegin
                    | Native::CancelTask
                    | Native::ChannelClose
                    | Native::Start(..)
                    | Native::Suspend(..)
                    | Native::RefNew(_)
                    | Native::RefProject(..)
                    | Native::RefLoadField(_)
                    | Native::RefStoreField(_)
                    | Native::RefGet
                    | Native::RefSet
                    | Native::RefPush
                    | Native::RefInsertUnique
                    | Native::RefRemoveValue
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
    pub(super) fn debug_call(
        &mut self,
        label: &str,
        args: &[Expr<'a>],
        expected: Option<Annotation>,
        s: Span,
    ) -> Result<Reg> {
        if self.pure {
            return Err(pure::violation(s));
        }
        let value = match args {
            [] => None,
            [arg] => Some(self.contextual(arg, expected)?),
            _ => Some(self.tuple(args, expected, s)?),
        };
        *self.work = self
            .work
            .checked_sub(label.len() / 8)
            .ok_or_else(|| limit(s))?;
        let prefix = self.native(
            Native::Literal(Type::Str, label.as_bytes().into()),
            vec![],
            s,
        )?;
        let message = if let Some(r) = value {
            let text = self.native(Native::Library(Library::Format(Format::Debug)), vec![r], s)?;
            self.native(Native::Concat, vec![prefix, text], s)?
        } else {
            prefix
        };
        let unit = self.types.lookup("void").ok_or_else(|| mismatch(s))?;
        let result = self.native(
            Native::Host("io::eprintln".into(), Box::new([Type::Str]), unit),
            vec![message],
            s,
        )?;
        Ok(value.unwrap_or(result))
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
            Some(Kind::Array(t) | Kind::Ref(t) | Kind::MutRef(t)) => Some(Annotation::plain(*t)),
            _ => None,
        };
        let regs = args
            .iter()
            .map(|arg| self.contextual(arg, expected))
            .collect::<Result<Vec<_>>>()?;
        let n = match name {
            "build::action" => Native::Action,
            "schema::validate_all" => {
                let [value] = regs.as_slice() else {
                    return Err(arity(s));
                };
                return self.validate_all(*value, s);
            }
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
                    Some(Kind::Channel(_)) => Native::Channel(ty),
                    Some(Kind::Array(_)) => Native::Array(ty),
                    Some(Kind::Ref(_) | Kind::MutRef(_)) => Native::RefNew(ty),
                    Some(Kind::Map(..)) if regs.is_empty() => Native::Map(ty),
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
        let source = self.field_source(e)?;
        if let Some((k, _)) = self.scalar_ref_field(source, name)? {
            return self.native(Native::RefLoadField(k), vec![source], s);
        }
        let (source, _) = self.deref_receiver(source, s)?;
        let (index, ty) = self.struct_field(self.regs[source], name)?;
        self.read_field(source, index, ty, s)
    }
}
