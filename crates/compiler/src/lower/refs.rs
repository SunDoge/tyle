//! Ref member access lowers to the existing traced get/set operations.
//! No interior pointer survives a call, collection or suspension.
use super::*;

impl<'a> Builder<'a> {
    pub(super) fn is_ref(&self, r: Reg) -> bool {
        matches!(
            self.types.descriptor(self.regs[r]).map(|d| &d.kind),
            Some(Kind::Ref(_))
        )
    }

    pub(super) fn deref_receiver(&mut self, mut r: Reg, s: Span) -> Result<(Reg, Option<Reg>)> {
        let mut owner = None;
        while self.is_ref(r) {
            owner = Some(r);
            r = self.native(Native::RefGet, vec![r], s)?;
        }
        Ok((r, owner))
    }

    pub(super) fn struct_field(&self, t: Type, name: Token) -> Result<(usize, Type)> {
        let Some(Kind::Struct(v)) = self.types.descriptor(t).map(|d| &d.kind) else {
            return Err(mismatch(name.span));
        };
        v.fields
            .iter()
            .enumerate()
            .find(|(_, f)| f.0 == name.text)
            .map(|(index, (_, ty))| (index, *ty))
            .ok_or_else(|| unknown(name.text, name.span))
    }

    pub(super) fn read_field(
        &mut self,
        source: Reg,
        index: usize,
        ty: Type,
        s: Span,
    ) -> Result<Reg> {
        let r = self.reg(ty, s)?;
        self.emit(Op::Read(r, source, 0, index), s);
        Ok(r)
    }

    pub(super) fn assign_field(
        &mut self,
        mut base: &Expr<'a>,
        name: Token<'a>,
        op: Option<Infix>,
        rhs: &Expr<'a>,
        s: Span,
    ) -> Result<()> {
        let mut names = vec![name];
        while let Expression::Field(inner, field) = &base.kind {
            names.push(*field);
            base = inner;
        }
        // Evaluate the receiver once and retain only the path inside the
        // innermost reference. Crossing another Ref changes the write target.
        let mut source = self.infer(base)?;
        let mut owner = None;
        let mut path = Vec::new();
        while let Some(field) = names.pop() {
            // A direct store only needs the payload after the RHS runs.
            if names.is_empty()
                && op.is_none()
                && let Some(Kind::Ref(inner)) =
                    self.types.descriptor(self.regs[source]).map(|d| &d.kind)
                && matches!(
                    self.types.descriptor(*inner).map(|d| &d.kind),
                    Some(Kind::Struct(_))
                )
            {
                owner = Some(source);
                path.clear();
                path.push(self.struct_field(*inner, field)?);
                break;
            }
            let (value, handle) = self.deref_receiver(source, field.span)?;
            if handle.is_some() {
                owner = handle;
                path.clear();
            }
            let (index, ty) = self.struct_field(self.regs[value], field)?;
            path.push((index, ty));
            if names.is_empty() {
                source = value;
            } else {
                source = self.read_field(value, index, ty, field.span)?;
            }
        }
        let owner = owner.ok_or_else(|| {
            diag(
                "E269",
                "field assignment requires a Ref receiver",
                name.span,
            )
        })?;
        let (index, ty) = path.pop().unwrap();
        let mut updated = if let Some(op) = op {
            let before = self.read_field(source, index, ty, name.span)?;
            let right = self.check(rhs, ty)?;
            self.binary_op(&op, before, right, s)?
        } else {
            self.check(rhs, ty)?
        };
        // RHS may have changed siblings through an alias. Rebuild from the
        // latest payload, keeping the original receiver and compound operand.
        let mut current = self.native(Native::RefGet, vec![owner], s)?;
        let mut parents = Vec::new();
        for (i, t) in path {
            parents.push((current, i));
            current = self.read_field(current, i, t, s)?;
        }
        parents.push((current, index));
        for (parent, index) in parents.into_iter().rev() {
            let t = self.regs[parent];
            let Some(Kind::Struct(v)) = self.types.descriptor(t).map(|d| &d.kind) else {
                return Err(mismatch(s));
            };
            let mut fields = Vec::with_capacity(v.fields.len());
            for (i, (_, ty)) in v.fields.iter().enumerate() {
                fields.push(if i == index {
                    updated
                } else {
                    self.read_field(parent, i, *ty, s)?
                });
            }
            updated = self.reg(t, s)?;
            self.emit(Op::Pack(updated, 0, fields.into()), s);
        }
        self.native(Native::RefSet, vec![owner, updated], s)?;
        Ok(())
    }
}
