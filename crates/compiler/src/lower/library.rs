use super::*;

pub(super) fn function(name: &str, span: Span) -> Result<Option<Library>> {
    Ok(Some(match name {
        "fmt#pieces" => Library::Pieces,
        "fmt#display" | "fmt::display" => Library::Format(Format::Display),
        "fmt::debug" => Library::Format(Format::Debug),
        "math::pow" => Library::Math(Math::Pow),
        "math::trunc" => Library::Math(Math::Trunc),
        "math::abs" => Library::Math(Math::Abs),
        "math::min" => Library::Math(Math::Min),
        "math::max" => Library::Math(Math::Max),
        "math::clamp" => Library::Math(Math::Clamp),
        "math::floor" => Library::Math(Math::Floor),
        "math::ceil" => Library::Math(Math::Ceil),
        "math::round" => Library::Math(Math::Round),
        "math::sqrt" => Library::Math(Math::Sqrt),
        "math::sin" => Library::Math(Math::Sin),
        "math::cos" => Library::Math(Math::Cos),
        _ if name.starts_with("fmt#spec") => {
            let spec = &name[8..];
            let invalid = || {
                diag(
                    "E241",
                    "expected ?, .precision or width followed by x",
                    span,
                )
            };
            let number = |n: &str| n.parse::<u8>().map_err(|_| invalid());
            Library::Format(if spec == "?" {
                Format::Debug
            } else if let Some(n) = spec.strip_prefix('.') {
                Format::Fixed(number(n)?)
            } else if let Some(n) = spec.strip_suffix('x') {
                Format::Hex(if n.is_empty() { 0 } else { number(n)? })
            } else {
                return Err(invalid());
            })
        }
        _ => return Ok(None),
    }))
}

fn endian(name: &str) -> Option<Library> {
    let (op, rest) = name.split_once('_')?;
    let (elem, order) = rest.split_once('_')?;
    let t = builtin(elem).filter(|t| t.is_integer())?;
    let le = match order {
        "le" => true,
        "be" => false,
        _ => return None,
    };
    match op {
        "read" => Some(Library::Read(t, le)),
        "write" => Some(Library::Write(t, le)),
        _ => None,
    }
}

impl<'a> Builder<'a> {
    pub(super) fn library_function(
        &mut self,
        op: Library,
        args: &[Expr<'a>],
        s: Span,
    ) -> Result<Reg> {
        let mut regs = Vec::with_capacity(args.len());
        let mut hint = None;
        for arg in args {
            let r = self.contextual(arg, hint)?;
            if matches!(op, Library::Math(_)) {
                hint = Some(Annotation::plain(self.regs[r]));
            }
            regs.push(r);
        }
        self.native(Native::Library(op), regs, s)
    }

    pub(super) fn library_method(
        &mut self,
        r: Reg,
        name: Token,
        args: &[Expr<'a>],
        s: Span,
    ) -> Result<Option<Reg>> {
        use Library::*;
        let t = self.regs[r];
        let kind = self.types.descriptor(t).map(|d| &d.kind);
        if let Some(Kind::Cell(element)) = kind {
            return match (name.text, args) {
                ("get", []) => self.native(Native::CellGet, vec![r], s).map(Some),
                ("set", [value]) => {
                    let x = self.contextual(value, Some(Annotation::plain(*element)))?;
                    self.native(Native::CellSet, vec![r, x], s)?;
                    let unit =
                        self.reg(self.types.lookup("void").ok_or_else(|| mismatch(s))?, s)?;
                    self.emit(Op::Pack(unit, 0, Box::new([])), s);
                    Ok(Some(unit))
                }
                ("push" | "insert_unique" | "remove_value", [value]) => {
                    let Some(Kind::Array(item)) = self.types.descriptor(*element).map(|d| &d.kind)
                    else {
                        return Err(mismatch(s));
                    };
                    let x = self.contextual(value, Some(Annotation::plain(*item)))?;
                    let op = match name.text {
                        "push" => Native::CellPush,
                        "insert_unique" => Native::CellInsertUnique,
                        _ => Native::CellRemoveValue,
                    };
                    self.native(op, vec![r, x], s).map(Some)
                }
                ("get" | "set" | "push" | "insert_unique" | "remove_value", _) => Err(arity(s)),
                _ => Ok(None),
            };
        }
        if name.text == "content_eq" && matches!(kind, Some(Kind::Array(_) | Kind::Map(..))) {
            let [other] = args else {
                return Err(arity(s));
            };
            let map = matches!(kind, Some(Kind::Map(..)));
            let right = self.check(other, t)?;
            return self.collection_eq(r, right, map, s).map(Some);
        }
        if name.text == "get"
            && let [index] = args
        {
            let sequence = match kind {
                Some(Kind::Array(element)) => Some((*element, None)),
                _ if t == Type::Bytes => Some((Type::U8, None)),
                _ => self
                    .types
                    .fixed_array(t)
                    .map(|(element, n)| (element, Some(n))),
            };
            if let Some((element, size)) = sequence {
                let k = self.check(index, Type::I64)?;
                let result = self.specialization("Option", &[element], s)?;
                let out = self.reg(result, s)?;
                let zero = self.literal(Value::I64(0), s)?;
                let test = self.reg(Type::Bool, s)?;
                self.emit(Op::Binary(test, Bin::Lt, k, zero), s);
                let nonnegative = self.emit(Op::JumpIfFalse(test, 0), s);
                let negative = self.emit(Op::Jump(0), s);
                self.patch(nonnegative);
                let len = match size {
                    Some(n) => self.literal(Value::I64(n as i64), s)?,
                    None => self.native(Native::Length, vec![r], s)?,
                };
                self.emit(Op::Binary(test, Bin::Lt, k, len), s);
                let past_end = self.emit(Op::JumpIfFalse(test, 0), s);
                let item = self.native(Native::Get, vec![r, k], s)?;
                self.emit(Op::Pack(out, 0, Box::new([item])), s);
                let done = self.emit(Op::Jump(0), s);
                self.patch(negative);
                self.patch(past_end);
                self.emit(Op::Pack(out, 1, Box::new([])), s);
                self.patch(done);
                return Ok(Some(out));
            }
        }
        if let Some((element, n)) = self.types.fixed_array(t) {
            match (name.text, args) {
                ("len", []) => return self.literal(Value::I64(n as i64), s).map(Some),
                ("is_empty", []) => return self.literal(Value::Bool(false), s).map(Some),
                ("[]", [index]) => {
                    if let Expression::Number(num) = index.kind
                        && let Value::I64(i) = num.value(None, index.span)?
                    {
                        let k = usize::try_from(i).ok().filter(|&k| k < n).ok_or_else(|| {
                            diag("E262", "fixed array index out of bounds", index.span)
                        })?;
                        let out = self.reg(element, s)?;
                        self.emit(Op::Read(out, r, 0, k), s);
                        return Ok(Some(out));
                    }
                    let k = self.infer(index)?;
                    return self.native(Native::Get, vec![r, k], s).map(Some);
                }
                ("len" | "is_empty" | "get", _) => return Err(arity(s)),
                _ => {}
            }
        }
        if !matches!(t, Type::Bytes | Type::Str)
            && !matches!(kind, Some(Kind::Array(_) | Kind::Map(..)))
        {
            return Ok(None);
        }
        if name.text == "is_empty" && args.is_empty() {
            let len = self.native(Native::Length, vec![r], s)?;
            let zero = self.literal(Value::I64(0), s)?;
            let out = self.reg(Type::Bool, s)?;
            self.emit(Op::Binary(out, Bin::Eq, len, zero), s);
            return Ok(Some(out));
        }
        let op = match name.text {
            "intern" if t == Type::Str => Native::Intern,
            "bytes" if t == Type::Str => Native::Utf8,
            "[]" => Native::Get,
            "len" => Native::Length,
            "push" => Native::Push,
            "put" => Native::Put,
            "keys" => {
                let Some(Kind::Map(k, _)) = kind else {
                    return Err(mismatch(s));
                };
                Native::Keys(self.specialization("Vec", &[*k], s)?)
            }
            key => Native::Library(match key {
                "first" | "last" => {
                    let elem = match kind {
                        Some(Kind::Array(t)) => *t,
                        _ if t == Type::Bytes => Type::U8,
                        _ => return Err(mismatch(s)),
                    };
                    End(self.specialization("Option", &[elem], s)?, key == "last")
                }
                "trim_start" => TrimStart,
                "trim_end" => TrimEnd,
                "trim" => Trim,
                "to_lowercase" => Lower,
                "to_uppercase" => Upper,
                "starts_with" => StartsWith,
                "ends_with" => EndsWith,
                "find" => Find,
                "contains" => Contains,
                "replace" => Replace,
                "split" => Split(self.specialization("Vec", &[Type::Str], s)?),
                "join" => Join,
                "slice" => Slice,
                "sort" => Sort,
                "reverse" => Reverse,
                "insert" => Insert,
                "remove" => Remove,
                "contains_key" => ContainsKey,
                "values" | "entry" | "get" => {
                    let Some(Kind::Map(_, v)) = kind else {
                        return Err(mismatch(s));
                    };
                    if key == "values" {
                        Values(self.specialization("Vec", &[*v], s)?)
                    } else {
                        Entry(self.specialization("Option", &[*v], s)?)
                    }
                }
                _ => {
                    if let Some(op) = endian(key) {
                        op
                    } else {
                        return Ok(None);
                    }
                }
            }),
        };
        let mut regs = vec![r];
        for (i, a) in args.iter().enumerate() {
            let hint = match (&op, i, kind) {
                (_, 0, Some(Kind::Map(k, _))) => Some(*k),
                (Native::Put, 1, Some(Kind::Map(_, v))) => Some(*v),
                (Native::Push | Native::Library(Contains), 0, Some(Kind::Array(t)))
                | (Native::Library(Insert), 1, Some(Kind::Array(t))) => Some(*t),
                (Native::Library(Write(t, _)), 1, _) => Some(*t),
                _ => None,
            };
            regs.push(self.contextual(a, hint.map(Annotation::plain))?);
        }
        self.native(op, regs, s).map(Some)
    }
}

// Evaluate argument expressions in the preheader, but only invoke a mapping
// function on the matching variant. All field accesses remain checked IR.
impl<'a> Builder<'a> {
    pub(super) fn combinator(
        &mut self,
        x: Reg,
        name: Token,
        args: &[Expr<'a>],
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
        let op = name.text;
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
        if !matches!(op, "unwrap_or" | "map" | "and_then" | "map_err") {
            return Ok(None);
        }
        let [arg] = args else {
            return Err(arity(s));
        };
        let tag = usize::from(op == "map_err");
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
        let cb = if fallback.is_none() {
            self.prepare_callback(arg, &[input])?
        } else {
            None
        };
        let test = self.reg(Type::Bool, s)?;
        self.emit(Op::Is(test, x, tag), s);
        let miss = self.emit(Op::JumpIfFalse(test, 0), s);
        let payload = self.reg(input, s)?;
        self.emit(Op::Read(payload, x, tag, 0), s);
        let dest = if fallback.is_some() {
            let dest = self.reg(ok, s)?;
            self.emit(Op::Move(dest, payload), s);
            dest
        } else {
            let y = self.apply(arg, cb, &[payload], None)?;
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
        let done = self.emit(Op::Jump(0), s);
        self.patch(miss);
        if let Some(r) = fallback {
            self.emit(Op::Move(dest, r), s);
        } else {
            let mut fields = vec![];
            if let Some(e) = err {
                let r = self.reg(if tag == 1 { ok } else { e }, s)?;
                self.emit(Op::Read(r, x, 1 - tag, 0), s);
                fields.push(r);
            }
            self.emit(Op::Pack(dest, 1 - tag, fields.into()), s);
        }
        self.patch(done);
        Ok(Some(dest))
    }
}
