//! Lossless cold IR for execution-only hosts. Common instructions need only
//! logical registers for later reconstruction. Runtime payloads stay borrowed.
use super::*;

#[derive(Debug, Clone, Copy)]
enum Recipe {
    Side(u16),
    Integer(u16, i16),
    Bool(u16, bool),
    Move(u16, u16),
    TypeOf(u16, u16),
    Neg(u16, u16),
    Binary(u16, Bin, u16, u16),
    Jump(u16),
    Branch(u16, u16),
    Return(u16),
    Invalid,
}

#[derive(Debug)]
struct Record {
    op: Recipe,
    start: u32,
    end: u32,
}
const _: () = assert!(size_of::<Record>() == 16);

#[derive(Debug)]
struct Archive {
    records: Box<[Record]>,
    side: Box<[Op]>,
}

#[derive(Debug, Default)]
pub struct Source {
    archive: Option<Box<Archive>>,
}
impl Source {
    fn archive(&mut self, f: &mut Function) {
        // Keep the tiny scalar-return and host-forwarding patterns intact.
        let forward = (2..=6).contains(&f.code.len())
            && matches!(f.code[f.code.len() - 2].op, Op::Call(..))
            && matches!(f.code.last().unwrap().op, Op::Return(_));
        if f.code.len() == 2 || forward || f.code.iter().any(|i| i.span.end > u32::MAX as usize) {
            return;
        }
        let mut records = Vec::with_capacity(f.code.len());
        let mut count = 0;
        for i in &f.code {
            // Verification bounds logical registers and branch destinations.
            let op = match i.op {
                Op::Const(d, Value::I64(v)) if i16::try_from(v).is_ok() => {
                    Recipe::Integer(d as u16, v as i16)
                }
                Op::Const(d, Value::Bool(v)) => Recipe::Bool(d as u16, v),
                Op::Move(d, s) => Recipe::Move(d as u16, s as u16),
                Op::TypeOf(d, s) => Recipe::TypeOf(d as u16, s as u16),
                Op::Neg(d, s) => Recipe::Neg(d as u16, s as u16),
                Op::Binary(d, b, x, y) if !matches!(f.regs[x], Type::Str | Type::Bytes) => {
                    Recipe::Binary(d as u16, b, x as u16, y as u16)
                }
                Op::Jump(p) => Recipe::Jump(p as u16),
                Op::JumpIfFalse(r, p) => Recipe::Branch(r as u16, p as u16),
                Op::Return(r) => Recipe::Return(r as u16),
                Op::InvalidVariant => Recipe::Invalid,
                _ => {
                    let index = count;
                    count += 1;
                    Recipe::Side(index as u16)
                }
            };
            records.push(Record {
                op,
                start: i.span.start as u32,
                end: i.span.end as u32,
            });
        }
        if size_of::<Archive>() + records.len() * size_of::<Record>() + count * size_of::<Op>()
            >= size_of_val(&*f.code)
        {
            return;
        }
        let mut side = Vec::with_capacity(count);
        for (i, record) in std::mem::take(&mut f.code)
            .into_vec()
            .into_iter()
            .zip(&records)
        {
            if matches!(record.op, Recipe::Side(_)) {
                side.push(i.op);
            }
        }
        self.archive = Some(Box::new(Archive {
            records: records.into(),
            side: side.into(),
        }));
    }

    #[inline]
    pub fn span(&self, f: &Function, pc: usize) -> Span {
        match &self.archive {
            None => f.code[pc].span,
            Some(a) => a.records[pc].span(),
        }
    }

    #[inline]
    pub fn payload<'a>(&'a self, f: &'a Function, pc: usize) -> &'a Op {
        let Some(a) = &self.archive else {
            return &f.code[pc].op;
        };
        let Recipe::Side(i) = a.records[pc].op else {
            unreachable!("opcode has no runtime payload")
        };
        &a.side[i as usize]
    }
}

impl Record {
    fn span(&self) -> Span {
        Span {
            start: self.start as usize,
            end: self.end as usize,
        }
    }
    fn restore(&self, side: &mut impl Iterator<Item = Op>) -> Instruction {
        use Recipe::*;
        let op = match self.op {
            Side(_) => side.next().unwrap(),
            Integer(d, v) => Op::Const(d.into(), Value::I64(v.into())),
            Bool(d, v) => Op::Const(d.into(), Value::Bool(v)),
            Move(d, s) => Op::Move(d.into(), s.into()),
            TypeOf(d, s) => Op::TypeOf(d.into(), s.into()),
            Neg(d, s) => Op::Neg(d.into(), s.into()),
            Binary(d, b, x, y) => Op::Binary(d.into(), b, x.into(), y.into()),
            Jump(p) => Op::Jump(p.into()),
            Branch(r, p) => Op::JumpIfFalse(r.into(), p.into()),
            Return(r) => Op::Return(r.into()),
            Invalid => Op::InvalidVariant,
        };
        Instruction {
            op,
            span: self.span(),
        }
    }
}

impl VerifiedModule {
    /// Trade a small post-verification pass for lower resident memory. The VM
    /// never needs to expand the packed IR. Asking for functions() caches a
    /// full copy for tools that inspect or translate the module.
    pub fn compact_ir(mut self) -> Self {
        // An earlier consumer may have inspected the entire module.
        self.clear_expansion();
        if self.archives.is_empty() {
            self.archives = (0..self.functions.len())
                .map(|_| Source::default())
                .collect();
            for (f, s) in self.functions.iter_mut().zip(&mut self.archives) {
                s.archive(f);
            }
            if self.archives.iter().all(|s| s.archive.is_none()) {
                self.archives = Box::default();
            }
        }
        self
    }

    /// Drop a cached expansion without changing how the IR was stored.
    pub fn clear_expansion(&mut self) {
        self.expanded.take();
    }

    /// Direct access for interpreters. Packed functions retain their signature
    /// but may have empty code. Use functions() for full instruction traversal.
    #[doc(hidden)]
    pub fn stored_functions(&self) -> &[Function] {
        &self.functions
    }
    #[doc(hidden)]
    #[inline]
    pub fn source(&self, id: usize) -> &Source {
        static UNPACKED: Source = Source { archive: None };
        self.archives.get(id).unwrap_or(&UNPACKED)
    }
    pub fn function_count(&self) -> usize {
        self.functions.len()
    }

    /// Name, parameter types and result without materializing the IR.
    pub fn signature(&self, id: usize) -> Option<(&str, &[Type], Type)> {
        let f = self.functions.get(id)?;
        Some((&f.name, &f.regs[..f.params], f.result))
    }

    pub fn functions(&self) -> &[Function] {
        if self.archives.is_empty() {
            return &self.functions;
        };
        self.expanded.get_or_init(|| {
            self.functions
                .iter()
                .zip(&self.archives)
                .map(|(f, s)| {
                    let code = if let Some(a) = &s.archive {
                        let mut side = a.side.iter().cloned();
                        a.records.iter().map(|r| r.restore(&mut side)).collect()
                    } else {
                        f.code.clone()
                    };
                    Function {
                        name: f.name.clone(),
                        params: f.params,
                        result: f.result,
                        regs: f.regs.clone(),
                        code,
                    }
                })
                .collect()
        })
    }

    /// Consume the verification proof, moving side payloads back into the IR.
    pub fn into_ir(mut self) -> (Registry, Box<[Function]>) {
        if let Some(fs) = self.expanded.into_inner() {
            return (self.types, fs);
        }
        for (f, s) in self.functions.iter_mut().zip(&mut self.archives) {
            if let Some(a) = s.archive.take() {
                let mut side = a.side.into_vec().into_iter();
                f.code = a.records.iter().map(|r| r.restore(&mut side)).collect();
            }
        }
        (self.types, self.functions)
    }
}
