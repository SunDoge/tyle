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
                "validator must be a #[pure] function from the annotated type to bool",
                span,
            )
        };
        let (_, f) = signatures.get(name.as_str()).ok_or_else(invalid)?;

        if !f.pure
            || f.callback.is_some()
            || f.result.ty != Type::Bool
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

impl Builder<'_> {
    pub(super) fn validate_decoded(&mut self, out: Reg, t: Type, s: Span) -> Result<()> {
        if !self.validated.contains(&t) {
            return Ok(());
        }
        let test = self.reg(Type::Bool, s)?;
        self.emit(Op::Is(test, out, 0), s);
        let mut exits = vec![self.emit(Op::JumpIfFalse(test, 0), s)];
        let value = self.reg(t, s)?;
        self.emit(Op::Read(value, out, 0, 0), s);
        self.validate_tree(value, out, &mut exits, s, 0)?;
        for pc in exits {
            self.patch(pc);
        }
        Ok(())
    }
    fn validate_tree(
        &mut self,
        value: Reg,
        out: Reg,
        exits: &mut Vec<usize>,
        s: Span,
        depth: usize,
    ) -> Result<()> {
        let t = self.regs[value];
        if !self.validated.contains(&t) {
            return Ok(());
        }
        if depth >= 32 {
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
            self.validate_tree(item, out, exits, s, depth + 1)?;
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
                self.validate_tree(field, out, exits, s, depth + 1)?;
                if let Some(f) = validate {
                    let path = format!("{}.{}", desc.name, self.types.wire_name(t, i, name));
                    self.run_validator(f, field, out, exits, s, &path)?;
                }
            }
            self.patch(skip);
        }
        if let Some(f) = self.types.validator(t) {
            self.run_validator(f, value, out, exits, s, &desc.name)?;
        }
        Ok(())
    }
    fn run_validator(
        &mut self,
        f: &str,
        value: Reg,
        out: Reg,
        exits: &mut Vec<usize>,
        s: Span,
        path: &str,
    ) -> Result<()> {
        let ok = self.reg(Type::Bool, s)?;
        self.emit(Op::Call(ok, self.signatures[f].0, Box::new([value])), s);
        let fail = self.emit(Op::JumpIfFalse(ok, 0), s);
        let pass = self.emit(Op::Jump(0), s);
        self.patch(fail);
        let message = format!("validation failed at {path}");
        let err = self.native(
            Native::Literal(Type::Str, message.into_bytes().into()),
            vec![],
            s,
        )?;
        self.emit(Op::Pack(out, 1, Box::new([err])), s);
        exits.push(self.emit(Op::Jump(0), s));
        self.patch(pass);
        Ok(())
    }
}
