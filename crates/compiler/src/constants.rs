//! Mandatory staging. Reconstruct immutable data in the target heap, never
//! embed handles owned by the evaluator. Verify again after rewriting calls.
use super::*;

struct Snapshot<'a> {
    types: &'a Registry,
    heap: &'a Heap<'static>,
    bytes: &'a mut usize,
    span: Span,
    regs: Vec<Type>,
    code: Vec<Instruction>,
}

impl Snapshot<'_> {
    fn emit(&mut self, ty: Type, op: impl FnOnce(Reg) -> Op) -> Result<Reg> {
        let r = self.regs.len();
        if r >= 256 {
            return Err(limit(self.span));
        }
        self.regs.push(ty);
        self.code.push(Instruction {
            op: op(r),
            span: self.span,
        });
        Ok(r)
    }

    fn save(&mut self, v: Value, depth: usize) -> Result<Reg> {
        let ty = v.ty();
        if !matches!(v, Value::Ref(_)) {
            return self.emit(ty, |r| Op::Const(r, v));
        }
        let span = self.span;
        let invalid = || diag("E257", "constant must be immutable data", span);
        if depth >= 32 {
            return Err(limit(span));
        }
        if matches!(ty, Type::Str | Type::Bytes) {
            let bytes = self.heap.as_bytes(v).map_err(|_| invalid())?;
            charge(self.bytes, bytes.len(), span)?;
            return self.emit(ty, |r| {
                Op::Native(r, Native::Literal(ty, bytes.into()), Box::new([]))
            });
        }
        let data = self.heap.values(v).map_err(|_| invalid())?;
        if self.types.inline(ty) {
            return self.pack(ty, data, depth);
        }
        match self.types.descriptor(ty).map(|d| &d.kind) {
            Some(Kind::Array(_)) => {
                let mut args = vec![];
                for &value in data {
                    args.push(self.save(value, depth + 1)?);
                }
                self.emit(ty, |r| Op::Native(r, Native::Array(ty), args.into()))
            }
            Some(Kind::Map(..)) => {
                let mut map = self.emit(ty, |r| Op::Native(r, Native::Map(ty), Box::new([])))?;
                for pair in data.as_chunks::<2>().0 {
                    let key = self.save(pair[0], depth + 1)?;
                    let value = self.save(pair[1], depth + 1)?;
                    map = self.emit(ty, |r| {
                        Op::Native(r, Native::Put, Box::new([map, key, value]))
                    })?;
                }
                Ok(map)
            }
            _ => Err(invalid()),
        }
    }

    fn pack(&mut self, ty: Type, data: &[Value], depth: usize) -> Result<Reg> {
        let span = self.span;
        if depth >= 32 {
            return Err(limit(span));
        }
        let invalid = || diag("E257", "invalid constant layout", span);
        let Some(&Value::I64(tag)) = data.first() else {
            return Err(invalid());
        };
        let tag = tag as usize;
        let fields = self
            .types
            .variant(ty, tag)
            .ok_or_else(invalid)?
            .fields
            .len();
        let mut args = vec![];
        for i in 0..fields {
            let (offset, t) = self.types.field(ty, tag, i).ok_or_else(invalid)?;
            args.push(if self.types.inline(t) {
                self.pack(t, data.get(offset..).ok_or_else(invalid)?, depth + 1)?
            } else {
                self.save(*data.get(offset).ok_or_else(invalid)?, depth + 1)?
            });
        }
        self.emit(ty, |r| Op::Pack(r, tag, args.into()))
    }
}

fn charge(bytes: &mut usize, len: usize, span: Span) -> Result<()> {
    *bytes = bytes.checked_sub(len).ok_or_else(|| limit(span))?;
    Ok(())
}

pub(super) fn fold(module: VerifiedIr) -> Result<VerifiedIr> {
    if !module
        .functions()
        .iter()
        .any(|f| f.name.starts_with("$const"))
    {
        return Ok(module);
    }
    let module = VerifiedModule::from_ir(module);
    let mut bytes = MAX_BYTES;
    let mut replacements = vec![];
    for (id, f) in module.functions().iter().enumerate() {
        if !f.name.starts_with("$const") {
            continue;
        }
        let span = f.code.last().unwrap().span;
        let (v, heap) = evaluate_constant(&module, id, 4096).map_err(|e| Diagnostic {
            code: "E257",
            message: format!("constant evaluation failed: {:?}", e.trap).into(),
            span: if e.span == Span::default() {
                span
            } else {
                e.span
            },
        })?;
        let mut snapshot = Snapshot {
            types: module.registry(),
            heap: &heap,
            bytes: &mut bytes,
            span,
            regs: vec![],
            code: vec![],
        };
        let r = snapshot.save(v, 0)?;
        snapshot.code.push(Instruction {
            op: Op::Return(r),
            span,
        });
        replacements.push((id, snapshot.regs, snapshot.code));
    }
    let (types, mut ir) = module.into_ir();
    let mut literals = std::collections::BTreeMap::new();
    for (id, regs, code) in replacements {
        if code.len() == 2 {
            literals.insert(id, code[0].op.clone());
        }
        ir[id].regs = regs.into();
        ir[id].code = code.into();
    }
    for f in &mut ir {
        for i in &mut f.code {
            if let Op::Call(dst, id, _) = i.op {
                match literals.get(&id) {
                    Some(Op::Const(_, v)) => i.op = Op::Const(dst, *v),
                    Some(Op::Native(_, Native::Literal(ty, b), _)) => {
                        charge(&mut bytes, b.len(), i.span)?;
                        i.op = Op::Native(dst, Native::Literal(*ty, b.clone()), Box::new([]));
                    }
                    _ => {}
                }
            }
        }
    }
    // Remove unused literal helpers at the end without renumbering closure
    // dispatchers, whose indices also occur in registry descriptors.
    let mut ir = ir.into_vec();
    while !ir.is_empty() && literals.contains_key(&(ir.len() - 1)) {
        ir.pop();
    }
    verify_with(types, ir.into()).map_err(Into::into)
}
