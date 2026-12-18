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
            "get" => Native::Get,
            "len" => Native::Length,
            "push" => Native::Push,
            "put" => Native::Put,
            "keys" => {
                let Some(Kind::Map(k, _)) = kind else {
                    return Err(mismatch(s));
                };
                Native::Keys(self.specialization("Array", &[*k], s)?)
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
                "split" => Split(self.specialization("Array", &[Type::Str], s)?),
                "join" => Join,
                "slice" => Slice,
                "sort" => Sort,
                "reverse" => Reverse,
                "insert" => Insert,
                "remove" => Remove,
                "contains_key" => ContainsKey,
                "values" | "entry" => {
                    let Some(Kind::Map(_, v)) = kind else {
                        return Err(mismatch(s));
                    };
                    if key == "values" {
                        Values(self.specialization("Array", &[*v], s)?)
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
