//! Structural comparison lowers to ordinary verified reads and branches.
//! Never compare the raw slots of an aggregate (padding, floats, text handles).
use super::*;

fn structural(types: &Registry, t: Type) -> bool {
    types.inline(t)
        && (types.option_element(t).is_some()
            || types.fixed_array(t).is_some()
            || types.name(t).starts_with("Tuple<")
            || types.name(t).starts_with("Result<"))
}
pub(super) fn validate(types: &Registry, generics: &generic::Generics) -> Result<()> {
    // Option, Result, tuples and fixed arrays carry their elements inline.
    // Check each shared layout only once, even under repeated nesting.
    let mut checked = std::collections::BTreeSet::new();
    let mut pending = vec![];
    for (&ty, &span) in &generics.equality {
        pending.push((ty, span));
    }
    while let Some((ty, span)) = pending.pop() {
        if !checked.insert(ty) {
            continue;
        }
        for case in types.descriptor(ty).unwrap().variants() {
            for (name, t) in &case.fields {
                if !types.scalar_equality(*t) && !generics.equality.contains_key(t) {
                    if structural(types, *t) {
                        pending.push((*t, span));
                        continue;
                    }
                    return Err(Diagnostic {
                        code: "E264",
                        span,
                        message: format!(
                            "cannot derive Eq for {}: field {} has type {} without Eq",
                            types.name(ty),
                            name,
                            types.name(*t)
                        )
                        .into(),
                    });
                }
            }
        }
    }
    Ok(())
}

impl Builder<'_> {
    // Iterate with ordinary metered IR. Maps compare by key, independently
    // of insertion order. Guard the lookup before emitting a trapping Get.
    pub(super) fn collection_eq(&mut self, a: Reg, b: Reg, map: bool, s: Span) -> Result<Reg> {
        let n = self.native(Native::Length, vec![a], s)?;
        let m = self.native(Native::Length, vec![b], s)?;
        let out = self.reg(Type::Bool, s)?;
        self.emit(Op::Binary(out, Bin::Eq, n, m), s);
        let size_mismatch = self.emit(Op::JumpIfFalse(out, 0), s);
        let i = self.literal(Value::I64(0), s)?;
        let one = self.literal(Value::I64(1), s)?;
        let more = self.reg(Type::Bool, s)?;
        let head = self.emit(Op::Binary(more, Bin::Lt, i, n), s);
        let end = self.emit(Op::JumpIfFalse(more, 0), s);
        let mut missing = None;
        let (left, key) = if map {
            let key = self.native(Native::KeyAt, vec![a, i], s)?;
            let present = self.native(Native::Library(Library::ContainsKey), vec![b, key], s)?;
            self.emit(Op::Move(out, present), s);
            missing = Some(self.emit(Op::JumpIfFalse(out, 0), s));
            (self.native(Native::ValueAt, vec![a, i], s)?, key)
        } else {
            (self.native(Native::Get, vec![a, i], s)?, i)
        };
        let right = self.native(Native::Get, vec![b, key], s)?;
        if self.types.scalar_equality(self.regs[left]) {
            self.emit(Op::Binary(out, Bin::Eq, left, right), s);
        } else {
            let eq = self.derived_eq(left, right, Bin::Eq, s)?;
            self.emit(Op::Move(out, eq), s);
        }
        let different = self.emit(Op::JumpIfFalse(out, 0), s);
        self.update(i, Bin::Add, one, s)?;
        self.emit(Op::Jump(head), s);
        for pc in [Some(size_mismatch), Some(end), missing, Some(different)]
            .into_iter()
            .flatten()
        {
            self.patch(pc);
        }
        Ok(out)
    }

    pub(super) fn derived_eq(&mut self, a: Reg, b: Reg, op: Bin, s: Span) -> Result<Reg> {
        let out = self.reg(Type::Bool, s)?;
        let mut fail = vec![];
        self.compare_fields(a, b, &mut fail, s, 0)?;
        let equal = matches!(op, Bin::Eq);
        self.emit(Op::Const(out, Value::Bool(equal)), s);
        if !fail.is_empty() {
            let done = self.emit(Op::Jump(0), s);
            for branch in fail {
                self.patch(branch);
            }
            self.emit(Op::Const(out, Value::Bool(!equal)), s);
            self.patch(done);
        }
        Ok(out)
    }
    fn compare_fields(
        &mut self,
        a: Reg,
        b: Reg,
        fail: &mut Vec<usize>,
        s: Span,
        depth: usize,
    ) -> Result<()> {
        if depth > 64 {
            return Err(limit(s));
        }
        let ty = self.regs[a];
        if !self.generics.equality.contains_key(&ty) && !structural(self.types, ty) {
            return Err(not_comparable(self.types, ty, s));
        }
        let desc = self.types.descriptor(ty).unwrap();
        let mut done = vec![];
        for (tag, case) in desc.variants().iter().enumerate() {
            let next = if desc.variants().len() > 1 {
                let test = self.reg(Type::Bool, s)?;
                self.emit(Op::Is(test, a, tag), s);
                let next = self.emit(Op::JumpIfFalse(test, 0), s);
                self.emit(Op::Is(test, b, tag), s);
                fail.push(self.emit(Op::JumpIfFalse(test, 0), s));
                Some(next)
            } else {
                None
            };
            for (i, &(_, ty)) in case.fields.iter().enumerate() {
                let x = self.reg(ty, s)?;
                let y = self.reg(ty, s)?;
                self.emit(Op::Read(x, a, tag, i), s);
                self.emit(Op::Read(y, b, tag, i), s);
                if self.types.inline(ty) {
                    self.compare_fields(x, y, fail, s, depth + 1)?;
                } else {
                    if !self.types.scalar_equality(ty) {
                        return Err(not_comparable(self.types, ty, s));
                    }
                    let test = self.reg(Type::Bool, s)?;
                    self.emit(Op::Binary(test, Bin::Eq, x, y), s);
                    fail.push(self.emit(Op::JumpIfFalse(test, 0), s));
                }
            }
            if let Some(next) = next {
                done.push(self.emit(Op::Jump(0), s));
                self.patch(next);
            }
        }
        for branch in done {
            self.patch(branch);
        }
        Ok(())
    }
}

pub(super) fn not_comparable(types: &Registry, ty: Type, span: Span) -> Diagnostic {
    Diagnostic {
        code: "E202",
        span,
        message: format!(
            "operator requires comparable operands, found {}",
            types.name(ty)
        )
        .into(),
    }
}
