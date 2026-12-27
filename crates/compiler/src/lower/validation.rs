//! Lower schema checks to ordinary verified calls. Only visit subtrees
//! that can contain a validator. A malformed input never enters user code.
use super::*;
use std::collections::BTreeSet;

pub(super) fn check(types: &Registry, signatures: &Signatures) -> Result<BTreeSet<Type>> {
    let mut pending = vec![];
    let fields = types.json_rules().filter_map(|(&(t, i), rule)| {
        Some((
            t,
            types.field(t, 0, i)?.1,
            rule.validate.as_ref()?,
            rule.span,
        ))
    });
    let objects = types.validators().map(|(&t, (name, s))| (t, t, name, *s));
    for (t, ty, name, span) in fields.chain(objects) {
        let invalid = || {
            diag(
                "E243",
                "validator must be a #[pure] function from the annotated type to bool or Option<str>",
                span,
            )
        };
        let (_, f) = signatures.get(name.as_str()).ok_or_else(invalid)?;

        if !f.pure
            || f.callback.is_some()
            || (f.result.ty != Type::Bool && types.option_element(f.result.ty) != Some(Type::Str))
            || !matches!(f.params.as_slice(),[(_,a)] if a.ty==ty && a.exact.is_none())
        {
            return Err(invalid());
        }
        pending.push(t);
    }
    let mut needed = BTreeSet::new();
    if pending.is_empty() {
        return Ok(needed);
    }
    let mut parents = BTreeMap::<Type, Vec<Type>>::new();
    for t in types.declarations() {
        let Some(desc) = types.descriptor(t) else {
            continue;
        };
        match desc.kind {
            Kind::Map(_, v) | Kind::Array(v) => parents.entry(v).or_default().push(t),
            _ => {
                for v in desc.variants() {
                    for (_, child) in &v.fields {
                        parents.entry(*child).or_default().push(t);
                    }
                }
            }
        }
    }
    while let Some(t) = pending.pop() {
        if needed.insert(t)
            && let Some(ps) = parents.get(&t)
        {
            pending.extend(ps);
        }
    }
    Ok(needed)
}

enum Segment {
    Field(String),
    Index(Reg),
}
struct Validation {
    out: Reg,
    exits: Vec<usize>,
    issue: Option<Type>,
    path: Vec<Segment>,
}
impl Builder<'_> {
    pub(super) fn validate_all(&mut self, value: Reg, s: Span) -> Result<Reg> {
        let issue = self
            .types
            .lookup("ValidationIssue")
            .ok_or_else(|| mismatch(s))?;
        let ty = self.specialization("Vec", &[issue], s)?;
        let out = self.native(Native::Array(ty), vec![], s)?;
        self.validate_tree(
            value,
            &mut Validation {
                out,
                exits: vec![],
                issue: Some(issue),
                path: vec![],
            },
            s,
        )?;
        self.native(Native::CollectFinish, vec![out], s)
    }
    pub(super) fn validate_decoded(&mut self, out: Reg, t: Type, s: Span) -> Result<()> {
        if !self.validated.contains(&t) {
            return Ok(());
        }
        let test = self.reg(Type::Bool, s)?;
        self.emit(Op::Is(test, out, 0), s);
        let mut state = Validation {
            out,
            exits: vec![self.emit(Op::JumpIfFalse(test, 0), s)],
            issue: None,
            path: vec![],
        };
        let value = self.reg(t, s)?;
        self.emit(Op::Read(value, out, 0, 0), s);
        self.validate_tree(value, &mut state, s)?;
        for pc in state.exits {
            self.patch(pc);
        }
        Ok(())
    }
    fn validate_tree(&mut self, value: Reg, state: &mut Validation, s: Span) -> Result<()> {
        let t = self.regs[value];
        if !self.validated.contains(&t) {
            return Ok(());
        }
        if state.path.len() >= 32 {
            return Err(diag(
                "E244",
                "recursive or too deeply nested validation schema",
                s,
            ));
        }
        let desc = self.types.descriptor(t).ok_or_else(|| mismatch(s))?;
        if matches!(desc.kind, Kind::Map(..) | Kind::Array(_)) {
            let get = if matches!(desc.kind, Kind::Array(_)) {
                Native::Get
            } else {
                Native::ValueAt
            };
            let len = self.native(Native::Length, vec![value], s)?;
            let index = self.literal(Value::I64(0), s)?;
            let one = self.literal(Value::I64(1), s)?;
            let test = self.reg(Type::Bool, s)?;
            let start = self.emit(Op::Binary(test, Bin::Lt, index, len), s);
            let end = self.emit(Op::JumpIfFalse(test, 0), s);
            let item = self.native(get, vec![value, index], s)?;
            let key = if state.issue.is_some() && matches!(desc.kind, Kind::Map(..)) {
                self.native(Native::KeyAt, vec![value, index], s)?
            } else {
                index
            };
            state.path.push(Segment::Index(key));
            self.validate_tree(item, state, s)?;
            state.path.pop();
            self.update(index, Bin::Add, one, s)?;
            self.emit(Op::Jump(start), s);
            self.patch(end);
            return Ok(());
        }
        for (tag, v) in desc.variants().iter().enumerate() {
            *self.work = self
                .work
                .checked_sub(v.fields.len() + 1)
                .ok_or_else(|| limit(s))?;
            let test = self.reg(Type::Bool, s)?;
            self.emit(Op::Is(test, value, tag), s);
            let skip = self.emit(Op::JumpIfFalse(test, 0), s);
            for (i, (name, ty)) in v.fields.iter().enumerate() {
                let validate = self
                    .types
                    .json_rule(t, i)
                    .and_then(|r| r.validate.as_deref());
                if validate.is_none() && !self.validated.contains(ty) {
                    continue;
                }
                let field = self.reg(*ty, s)?;
                self.emit(Op::Read(field, value, tag, i), s);
                let wire = self.types.wire_name(t, i, name);
                state.path.push(Segment::Field(wire.to_owned()));
                self.validate_tree(field, state, s)?;
                if let Some(f) = validate {
                    let path = format!("{}.{}", desc.name, self.types.wire_name(t, i, name));
                    self.run_validator(f, field, state, s, &path)?;
                }
                state.path.pop();
            }
            self.patch(skip);
        }
        if let Some(f) = self.types.validator(t) {
            self.run_validator(f, value, state, s, &desc.name)?;
        }
        Ok(())
    }
    fn text_reg(&mut self, text: &str, s: Span) -> Result<Reg> {
        self.native(
            Native::Literal(Type::Str, text.as_bytes().into()),
            vec![],
            s,
        )
    }
    // Materialize the path only on failure. Loop counters are still live here.
    fn issue_path(&mut self, path: &[Segment], s: Span) -> Result<Reg> {
        let mut parts = Vec::new();
        let mut text = String::new();
        for segment in path {
            match segment {
                Segment::Field(name) => {
                    if name.is_empty() {
                        continue;
                    }
                    if !text.is_empty() || !parts.is_empty() {
                        text.push('.');
                    }
                    text.push_str(name);
                }
                Segment::Index(key) => {
                    text.push('[');
                    parts.push(self.text_reg(&text, s)?);
                    text.clear();
                    parts.push(self.native(
                        Native::Library(Library::Format(Format::Debug)),
                        vec![*key],
                        s,
                    )?);
                    text.push(']');
                }
            }
        }
        if parts.is_empty() {
            return self.text_reg(if text.is_empty() { "$" } else { &text }, s);
        }
        parts.push(self.text_reg(&text, s)?);
        self.native(Native::Library(Library::Pieces), parts, s)
    }
    fn run_validator(
        &mut self,
        f: &str,
        value: Reg,
        state: &mut Validation,
        s: Span,
        path: &str,
    ) -> Result<()> {
        let (id, sig) = &self.signatures[f];
        let result = self.reg(sig.result.ty, s)?;
        self.emit(Op::Call(result, *id, Box::new([value])), s);
        let custom = sig.result.ty != Type::Bool;
        let ok = if custom {
            let none = self.reg(Type::Bool, s)?;
            self.emit(Op::Is(none, result, 1), s);
            none
        } else {
            result
        };
        let fail = self.emit(Op::JumpIfFalse(ok, 0), s);
        let pass = self.emit(Op::Jump(0), s);
        self.patch(fail);
        let message = if custom {
            let msg = self.reg(Type::Str, s)?;
            self.emit(Op::Read(msg, result, 0, 0), s);
            msg
        } else {
            self.text_reg(&format!("validation failed at {path}"), s)?
        };
        let out = state.out;
        if let Some(ty) = state.issue {
            let key = self.issue_path(&state.path, s)?;
            let issue = self.reg(ty, s)?;
            self.emit(Op::Pack(issue, 0, Box::new([key, message])), s);
            let next = self.native(Native::CollectPush, vec![out, issue], s)?;
            self.emit(Op::Move(out, next), s);
        } else {
            self.emit(Op::Pack(out, 1, Box::new([message])), s);
            state.exits.push(self.emit(Op::Jump(0), s));
        }
        self.patch(pass);
        Ok(())
    }
}
