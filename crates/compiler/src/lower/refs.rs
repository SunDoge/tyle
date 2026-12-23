//! Scalar fields can be loaded and stored without materializing a record.
//! No interior pointer survives a call, collection or suspension.
use super::*;

impl<'a> Builder<'a> {
    // Resolve only the type. In particular, never evaluate an index while
    // deciding whether the method needs an implicit address.
    pub(super) fn receiver_type(&self, mut t: Type, path: &[Option<&str>]) -> Option<Type> {
        for step in path.iter().rev() {
            while let Some(Kind::Ref(inner) | Kind::MutRef(inner)) =
                self.types.descriptor(t).map(|d| &d.kind)
            {
                t = *inner;
            }
            t = match (step, &self.types.descriptor(t)?.kind) {
                (Some(name), Kind::Struct(v)) => v.fields.iter().find(|f| f.0 == *name)?.1,
                (None, Kind::Array(e)) => *e,
                (None, _) => self.types.fixed_array(t)?.0,
                _ => return None,
            };
        }
        Some(t)
    }
    // Allocate once at the declaration, including on each loop iteration.
    // Conditional address-taking must never split the storage of a binding.
    pub(super) fn promote(&mut self, name: Token, reg: Reg, mutable: bool) -> Result<()> {
        let Some(uses) = self
            .addressed
            .and_then(|names| names.get(local_name(name.text)))
        else {
            return Ok(());
        };
        *self.work = self
            .work
            .checked_sub(uses.len())
            .ok_or_else(|| limit(name.span))?;
        if name.text == "self"
            || (!mutable && !uses.contains(&None))
            || !uses.iter().any(|m| match m {
                None => true,
                Some((method, path)) => self
                    .receiver_type(self.regs[reg], path)
                    .is_some_and(|ty| self.generics.interfaces.takes_ref(ty, method)),
            })
        {
            return Ok(());
        }
        if self.known[reg].is_some() {
            return Err(diag(
                "E268",
                "cannot take the address of an exact type value",
                name.span,
            ));
        }
        let ty = self.specialization(
            if mutable { "&mut" } else { "&" },
            &[self.regs[reg]],
            name.span,
        )?;
        let handle = self.native(Native::RefNew(ty), vec![reg], name.span)?;
        self.addresses.insert(reg, handle);
        Ok(())
    }
    pub(super) fn load_local(&mut self, reg: Reg, s: Span) -> Result<Reg> {
        if let Some(&handle) = self.addresses.get(&reg) {
            self.native(Native::RefGet, vec![handle], s)
        } else {
            Ok(reg)
        }
    }
    pub(super) fn store_local(&mut self, reg: Reg, value: Reg, s: Span) -> Result<()> {
        if let Some(&handle) = self.addresses.get(&reg) {
            self.native(Native::RefSet, vec![handle, value], s)?;
        } else {
            self.emit(Op::Move(reg, value), s);
        }
        Ok(())
    }

    pub(super) fn is_ref(&self, r: Reg) -> bool {
        matches!(
            self.types.descriptor(self.regs[r]).map(|d| &d.kind),
            Some(Kind::Ref(_) | Kind::MutRef(_))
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

    // A direct struct access consumes the field before evaluating any
    // later operands. Avoid snapshotting the rest of a mutable binding.
    pub(super) fn field_source(&mut self, e: &Expr<'a>) -> Result<Reg> {
        if let Expression::Name(name) = e.kind
            && let Some(b) = self.lookup(name)
            && b.mutable
            && b.handle.is_none()
            && b.constant.is_none()
            && matches!(
                self.types.descriptor(self.regs[b.reg]).map(|d| &d.kind),
                Some(Kind::Struct(_))
            )
        {
            self.record_local(e.span, b.declaration, b.reg);
            return Ok(self.addresses.get(&b.reg).copied().unwrap_or(b.reg));
        }
        self.infer(e)
    }

    pub(super) fn scalar_ref_field(&self, r: Reg, name: Token) -> Result<Option<(usize, Type)>> {
        if let Some(Kind::Ref(inner) | Kind::MutRef(inner)) =
            self.types.descriptor(self.regs[r]).map(|d| &d.kind)
            && matches!(
                self.types.descriptor(*inner).map(|d| &d.kind),
                Some(Kind::Struct(_))
            )
        {
            let (k, t) = self.struct_field(*inner, name)?;
            if t.is_numeric() || t == Type::Bool {
                return Ok(Some((k, t)));
            }
        }
        Ok(None)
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
        let local = match base.kind {
            Expression::Name(n) => self.lookup(n).filter(|b| b.mutable).map(|b| b.reg),
            _ => None,
        };
        let mut source = if let Expression::Deref(pointer) = &base.kind {
            let r = self.infer(pointer)?;
            if !self.is_ref(r) {
                return Err(mismatch(base.span));
            }
            r
        } else {
            self.field_source(base)?
        };
        let mut owner = None;
        let mut path = Vec::new();
        while let Some(field) = names.pop() {
            if names.is_empty()
                && let Some((k, t)) = self.scalar_ref_field(source, field)?
            {
                // Capture the compound operand before the RHS, but write only
                // the selected field so mutations to siblings survive.
                let updated = if let Some(op) = op {
                    let before = self.native(Native::RefLoadField(k), vec![source], name.span)?;
                    let right = self.check(rhs, t)?;
                    self.binary_op(&op, before, right, s)?
                } else {
                    self.check(rhs, t)?
                };
                self.native(Native::RefStoreField(k), vec![source, updated], s)?;
                return Ok(());
            }
            // A direct store only needs the payload after the RHS runs.
            if names.is_empty()
                && op.is_none()
                && let Some(Kind::Ref(inner) | Kind::MutRef(inner)) =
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
        if owner.is_none() && local.is_none() {
            return Err(diag(
                "E269",
                "field assignment requires a mutable binding or &mut receiver",
                name.span,
            ));
        }
        let (index, ty) = path.pop().unwrap();
        let mut updated = if let Some(op) = op {
            let before = self.read_field(source, index, ty, name.span)?;
            let right = self.check(rhs, ty)?;
            self.binary_op(&op, before, right, s)?
        } else {
            self.check(rhs, ty)?
        };
        if path.is_empty()
            && owner.is_none()
            && let Some(r) = local
            && !self.addresses.contains_key(&r)
        {
            self.emit(Op::SetField(r, index, updated), s);
            return Ok(());
        }
        // RHS may have changed siblings through an alias. Rebuild from the
        // latest payload, keeping the original receiver and compound operand.
        let mut current = match owner {
            Some(handle) => self.native(Native::RefGet, vec![handle], s)?,
            None => self.load_local(local.unwrap(), s)?,
        };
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
        if let Some(handle) = owner {
            self.native(Native::RefSet, vec![handle, updated], s)?;
        } else {
            self.store_local(local.unwrap(), updated, s)?;
        }
        Ok(())
    }
}

impl<'a> Builder<'a> {
    pub(super) fn fixed_index(index: &Expr, n: usize) -> Result<Option<usize>> {
        if let Expression::Number(num) = index.kind
            && let Value::I64(i) = num.value(None, index.span)?
        {
            return usize::try_from(i)
                .ok()
                .filter(|&k| k < n)
                .map(Some)
                .ok_or_else(|| diag("E262", "fixed array index out of bounds", index.span));
        }
        Ok(None)
    }

    pub(super) fn address(&mut self, place: &Expr<'a>) -> Result<Reg> {
        use Expression::*;
        let s = place.span;
        let base = match &place.kind {
            Name(name) => {
                let b = self.lookup(name).ok_or_else(|| unknown(name, s))?;
                self.record_local(s, b.declaration, b.reg);
                if b.constant.is_some() || b.handle.is_some() {
                    return Err(diag("E268", "binding has no address", s));
                }
                if let Some(&r) = self.addresses.get(&b.reg) {
                    return Ok(r);
                }
                if b.mutable {
                    return Err(diag("E268", "binding has no shared storage", s));
                }
                let t = self.specialization("&", &[self.regs[b.reg]], s)?;
                return self.native(Native::RefNew(t), vec![b.reg], s);
            }
            Field(base, _) | Method(base, _, _) => base,
            _ => return Err(mismatch(s)),
        };
        // An existing reference already anchors the path. Avoid allocating
        // a temporary reference to the handle for p[i] and p.field.
        let mut handle = if let Name(name) = base.kind
            && self.lookup(name).is_some_and(|b| self.is_ref(b.reg))
        {
            self.infer(base)?
        } else {
            self.address(base)?
        };
        loop {
            let (kind, t) = match self.types.descriptor(self.regs[handle]).map(|d| &d.kind) {
                Some(Kind::Ref(t)) => ("&", *t),
                Some(Kind::MutRef(t)) => ("&mut", *t),
                _ => return Err(mismatch(s)),
            };
            if matches!(
                self.types.descriptor(t).map(|d| &d.kind),
                Some(Kind::Ref(_) | Kind::MutRef(_))
            ) {
                handle = self.native(Native::RefGet, vec![handle], s)?;
                continue;
            }
            let mut args = vec![handle];
            let (field, element) = match &place.kind {
                Field(_, n) => {
                    let (i, ty) = self.struct_field(t, *n)?;
                    (Some(i), ty)
                }
                Method(_, n, indices) if n.text == "[]" => {
                    let ty = match self.types.descriptor(t).map(|d| &d.kind) {
                        Some(Kind::Array(e)) => *e,
                        _ => {
                            let (element, len) = self.types.fixed_array(t).ok_or_else(|| {
                                diag("E268", "only Vec and Array elements have addresses", s)
                            })?;
                            Self::fixed_index(&indices[0], len)?;
                            element
                        }
                    };
                    args.push(self.check(&indices[0], Type::I64)?);
                    (None, ty)
                }
                _ => return Err(mismatch(s)),
            };
            let dest = self.specialization(kind, &[element], s)?;
            return self.native(Native::RefProject(dest, field), args, s);
        }
    }
}
