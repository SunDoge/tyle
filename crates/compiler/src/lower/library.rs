use super::*;

pub(super) fn function(name: &str, span: Span) -> Result<Option<Library>> {
    Ok(Some(match name {
        "fmt#pieces" => Library::Pieces,
        "fmt#display" | "fmt::display" => Library::Format(Format::Display),
        "fmt::debug" => Library::Format(Format::Debug),
        "path::join" => Library::PathJoin,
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
    pub(super) fn text_reg(&mut self, text: &str, s: Span) -> Result<Reg> {
        self.native(
            Native::Literal(Type::Str, text.as_bytes().into()),
            vec![],
            s,
        )
    }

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
        if let Some(Kind::Ref(element) | Kind::MutRef(element)) = kind {
            return match (name.text, args) {
                ("get", []) => self.native(Native::RefGet, vec![r], s).map(Some),
                ("set", [value]) => {
                    let x = self.contextual(value, Some(Annotation::plain(*element)))?;
                    self.native(Native::RefSet, vec![r, x], s)?;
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
                        "push" => Native::RefPush,
                        "insert_unique" => Native::RefInsertUnique,
                        _ => Native::RefRemoveValue,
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
        if t == Type::Str && matches!(name.text, "strip_prefix" | "strip_suffix") {
            let [arg] = args else {
                return Err(arity(s));
            };
            let pattern = self.check(arg, Type::Str)?;
            let option = self.specialization("Option", &[Type::Str], s)?;
            let op = Library::Strip(option, name.text == "strip_suffix");
            return self
                .native(Native::Library(op), vec![r, pattern], s)
                .map(Some);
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
                    if let Some(k) = Self::fixed_index(index, n)? {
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
