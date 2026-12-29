//! Private execution format. One word per verified PC keeps branch destinations
//! and diagnostic positions stable, even for the second half of a fused pair.
use super::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

use numeric::Width;
// A process-wide decoder keeps the four-byte format independent of Rust
// enum layout. The top bit selects AD, a long jump or an AUX operand.
macro_rules! opcodes {
    ($($name:ident,)* ; $($typed:ident),*) => {
        #[repr(u8)]
        #[derive(Clone,Copy,Debug,PartialEq,Eq)]
        pub(crate) enum Code {
            $($name,)*
            Single(Bin), $($typed(Width),)*
        }
        #[cfg(feature="compact-bytecode")]
        const OPCODES:&[Code]=&[
            $(Code::$name,)*
            Code::Single(Bin::Add),Code::Single(Bin::Sub),Code::Single(Bin::Mul),Code::Single(Bin::Div),
            Code::Single(Bin::Lt),Code::Single(Bin::Eq),Code::Single(Bin::Ne),
            $(
                Code::$typed(Width::I8), Code::$typed(Width::I16), Code::$typed(Width::I32),
                Code::$typed(Width::U8), Code::$typed(Width::U16), Code::$typed(Width::U32),
                Code::$typed(Width::U64),
            )*
        ];
    }
}
opcodes!(
    Reduce,
    Recurrence,
    Imm,
    ImmLtBranch,
    ImmSub,
    ImmAddMove,
    MoveLtBranch,
    MoveTriple,
    LoadBlock,
    Constant,
    Move,
    Neg,
    FNeg,
    Convert,
    SingleNeg,
    UnsignedLt,
    UnsignedLtBranch,
    ToInt,
    ToFloat,
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Eq,
    Ne,
    FAdd,
    FSub,
    FMul,
    FDiv,
    FLt,
    FEq,
    FNe,
    TextEq,
    TextNe,
    AddMove,
    LtBranch,
    Jump,
    Branch,
    Call,
    CallOne,
    Select,
    Spawn,
    Yield,
    Return,
    Pack,
    Is,
    InterfaceDispatch,
    ReadSlot,
    Read,
    Invalid,
    Literal,
    Concat,
    Indexed,
    FixedGet,
    ArrayGet,
    MapGetI64,
    BitAnd,
    BitOr,
    BitXor,
    ScalarArray,
    SmallArray,
    IntegerSlice,
    SetField, RefLoadField, RefStoreField,
    RefPlain,
    RefGet,
    RefSet,
    ClosureIs,
    Capture,
    Native,
    ; NegN, AddN, AddMoveN, SubN, MulN, DivN
);
#[cfg(feature = "compact-bytecode")]
static DECODE: [Code; 128] = {
    assert!(OPCODES.len() <= 128);
    let mut table = [Code::Invalid; 128];
    let mut i = 0;
    while i < OPCODES.len() {
        table[i] = OPCODES[i];
        i += 1;
    }
    table
};
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Word(pub Code, pub u16, pub u16, pub u16);
const _: () =
    assert!(size_of::<Word>() == 8 && MAX_FRAME <= u16::MAX as usize && MAX_CODE <= 65536);
#[derive(Debug)]
pub(crate) struct Stream {
    pub read_only_provider: bool,
    pub return_below: Option<i16>,
    pub recurrences: Box<[reduction::Recurrence]>,
    pub reductions: Box<[reduction::Reduction]>,
    words: Words,
    pub dispatch: Box<[u16]>,
    pub leaf: Option<Leaf>,
    pub pair: Option<Bin>,
    pub constants: Box<[Slot]>,
}

// Recycle only one-slot temporaries confined to a single straight-line block.
// An incoming edge can never bypass the first write. Arguments, live-through
// variables and wide payloads have dedicated storage.
pub(super) fn allocate(f: &Function, types: &Registry) -> (Layout, Vec<bool>) {
    let mut entry = vec![false; f.code.len()];
    for (pc, i) in f.code.iter().enumerate() {
        match i.op {
            Op::Jump(p) | Op::JumpIfFalse(_, p) => entry[p] = true,
            Op::Select(ref cases, fallback) => {
                for c in cases {
                    entry[c.target] = true;
                }
                if let Some(p) = fallback {
                    entry[p] = true;
                }
            }
            Op::Return(_) | Op::InvalidVariant => {}
            _ => continue,
        }
        if pc + 1 < entry.len() {
            entry[pc + 1] = true
        }
    }
    let mut ranges = vec![(usize::MAX, 0); f.regs.len()];
    let mut pinned: Vec<_> = f
        .regs
        .iter()
        .enumerate()
        .map(|(r, &t)| r < f.params || types.width(t) != 1)
        .collect();
    let mut block = 0;
    for (pc, i) in f.code.iter().enumerate() {
        if entry[pc] {
            block = pc
        }
        let mut visit = |r: Reg, write: bool| {
            let (start, last) = &mut ranges[r];
            if *start == usize::MAX {
                *start = pc;
                pinned[r] |= !write
            }
            pinned[r] |= *start < block;
            *last = pc;
        };
        use Op::*;
        match &i.op {
            Const(d, _) => visit(*d, true),
            Move(d, s)
            | TypeOf(d, s)
            | Convert(d, s)
            | Neg(d, s)
            | Is(d, s, _)
            | Read(d, s, ..) => {
                visit(*s, false);
                visit(*d, true);
            }
            SetField(a, _, b) => {
                visit(*a, false);
                visit(*b, false);
            }
            Binary(d, _, a, b) => {
                visit(*a, false);
                visit(*b, false);
                visit(*d, true)
            }
            Pack(d, _, args) | Fork(d, _, args) | Call(d, _, args) | Native(d, _, args) => {
                for &r in args {
                    visit(r, false)
                }
                visit(*d, true)
            }
            Select(cases, _) => {
                for c in cases {
                    for &r in &c.args {
                        visit(r, false);
                    }
                    visit(c.dest, true);
                }
            }
            Spawn(_, args) => {
                for &r in args {
                    visit(r, false);
                }
            }
            Exchange(d, s) => {
                if let Some(s) = s {
                    visit(*s, false)
                }
                visit(*d, true)
            }
            Yield(Some(s)) | Return(s) | JumpIfFalse(s, _) => visit(*s, false),
            Yield(None) | Jump(_) | InvalidVariant => {}
        }
    }
    let mut offsets = vec![0; f.regs.len()];
    let mut size = 0;
    let mut intervals = vec![];
    for (r, (start, end)) in ranges.into_iter().enumerate() {
        if pinned[r] || start == usize::MAX {
            offsets[r] = size;
            size += types.width(f.regs[r]);
        } else {
            intervals.push((start, end, r))
        }
    }
    intervals.sort_unstable();
    // A recycled slot must have the same GC classification at every PC.
    // Inline records containing references are wide and always pinned.
    let mut classes = [BinaryHeap::new(), BinaryHeap::new()];
    for (start, end, r) in intervals {
        let active = &mut classes[usize::from(types.references(f.regs[r]))];
        let slot = if let Some(&Reverse((last, slot))) = active.peek()
            // Scalar ALU instructions read both operands before writing.
            // A dying temporary may share its slot with the new result.
            && (last < start || last==start && !types.references(f.regs[r]) &&
                matches!(f.code[start].op, Op::Binary(..)|Op::Neg(..)|Op::Convert(..)))
        {
            active.pop();
            slot
        } else {
            size += 1;
            size - 1
        };
        offsets[r] = slot;
        active.push(Reverse((end, slot)));
    }
    let mut seen = vec![false; size];
    let mut roots = Vec::new();
    for (r, &ty) in f.regs.iter().enumerate() {
        if types.references(ty) && !std::mem::replace(&mut seen[offsets[r]], true) {
            roots.push(r as u16);
        }
    }
    (
        Layout {
            roots: crate::liveness::RootMap::build(f, types, roots),
            offsets: offsets.into(),
            size,
        },
        pinned,
    )
}

#[derive(Debug, Copy, Clone)]
pub(crate) enum Leaf {
    Identity,
    Offset(i64),
    Square,
}

#[derive(Debug)]
enum Words {
    Full(Box<[Word]>),
    #[cfg(feature = "compact-bytecode")]
    Packed(Box<[[u8; 4]]>),
}
impl Words {
    fn new(words: Vec<Word>) -> Self {
        #[cfg(feature = "compact-bytecode")]
        if let Some(packed) = Self::pack(&words) {
            return packed;
        }
        Self::Full(words.into())
    }
    // One primary word per verified PC. AUX is indexed, so jumping, fused
    // lookahead and resume never require translating PCs or counting escapes.
    #[cfg(feature = "compact-bytecode")]
    fn pack(words: &[Word]) -> Option<Self> {
        let mut aux = Vec::new();
        let mut small = Vec::with_capacity(words.len());
        for &Word(code, a, b, c) in words {
            let tag = OPCODES.iter().position(|op| *op == code)? as u8;
            if a.max(b).max(c) <= 255 {
                small.push([tag, a as u8, b as u8, c as u8]);
                continue;
            }
            if code == Code::Jump {
                let [lo, hi] = a.to_le_bytes();
                small.push([tag | 128, 0, lo, hi]);
                continue;
            }
            let a = u8::try_from(a).ok()?;
            if matches!(code, Code::Imm | Code::Constant | Code::Branch | Code::Call) {
                let [lo, hi] = b.to_le_bytes();
                small.push([tag | 128, a, lo, hi]);
            } else {
                let [lo, hi] = (aux.len() as u16).to_le_bytes();
                let [x, y] = b.to_le_bytes();
                let [z, w] = c.to_le_bytes();
                aux.push([x, y, z, w]);
                small.push([tag | 128, a, lo, hi]);
            }
        }
        if aux.len() >= words.len() {
            return None;
        }
        // Count extensions from the end so the index fits even at MAX_CODE.
        small.extend(aux.into_iter().rev());
        Some(Self::Packed(small.into()))
    }

    #[inline(always)]
    fn get(&self, pc: usize) -> Word {
        match self {
            Self::Full(words) => words[pc],
            #[cfg(feature = "compact-bytecode")]
            Self::Packed(words) => {
                let [tag, a, b, c] = words[pc];
                let op = DECODE[(tag & 127) as usize];
                if tag < 128 {
                    return Word(op, a.into(), b.into(), c.into());
                }
                let d = u16::from_le_bytes([b, c]);
                match op {
                    Code::Jump => Word(op, d, 0, 0),
                    Code::Imm | Code::Constant | Code::Branch | Code::Call => {
                        Word(op, a.into(), d, 0)
                    }
                    _ => {
                        let [x, y, z, w] = words[words.len() - 1 - d as usize];
                        Word(
                            op,
                            a.into(),
                            u16::from_le_bytes([x, y]),
                            u16::from_le_bytes([z, w]),
                        )
                    }
                }
            }
        }
    }
}

// Index dense tag tests only after verification and slot allocation. A failed
// test may skip an arbitrary arm but must write exactly the same scratch slot
// and test the same tag slot at every step. Keep all original PCs resumable.
// A global scan budget also bounds work for overlapping chains in hostile IR.
fn index_dispatch(f: &Function, types: &Registry, words: &mut [Word]) -> Box<[u16]> {
    use Code::*;
    let mut targets = Vec::new();
    let mut budget = words.len();
    for pc in 0..words.len() {
        let Word(Is, flag, src, 0) = words[pc] else {
            continue;
        };
        let Op::Is(_, receiver, _) = f.code[pc].op else {
            continue;
        };
        let Some(Kind::Interface(cases)) = types.descriptor(f.regs[receiver]).map(|d| &d.kind)
        else {
            continue;
        };
        let n = cases.len();
        if flag == src || n < 3 || n > budget || targets.len() + 1 + n > u16::MAX as usize {
            continue;
        }
        let base = targets.len();
        targets.push(n as u16);
        let mut here = pc;
        for tag in 0..n {
            budget -= 1;
            let Some([Word(Is, d, s, k), Word(Branch, test, next, _)]) = words.get(here..here + 2)
            else {
                break;
            };
            if (*d, *s, *k, *test) != (flag, src, tag as u16, flag)
                || usize::from(*next) <= here + 1
            {
                break;
            }
            targets.push((here + 2) as u16);
            here = usize::from(*next);
        }
        if targets.len() == base + 1 + n {
            words[pc] = Word(InterfaceDispatch, flag, src, base as u16);
        } else {
            targets.truncate(base);
        }
    }
    targets.into()
}

impl Stream {
    pub fn code_bytes(&self) -> usize {
        size_of_val(&*self.dispatch)
            + match &self.words {
                Words::Full(words) => size_of_val(&**words),
                #[cfg(feature = "compact-bytecode")]
                Words::Packed(words) => size_of_val(&**words),
            }
    }
    #[inline(always)]
    pub fn word(&self, pc: usize) -> Word {
        self.words.get(pc)
    }

    pub fn lower(f: &Function, types: &Registry, layout: &Layout, pinned: &[bool]) -> Self {
        let at = |r: Reg| layout.offsets[r] as u16;
        let mut constants = vec![];
        let mut words = Vec::with_capacity(f.code.len());
        for (pc, i) in f.code.iter().enumerate() {
            let next = f.code.get(pc + 1).map(|i| &i.op);
            use Code::*;
            let word = match i.op {
                Op::Const(d, v) => {
                    let bits = Slot::encode(v).0;
                    if bits as i16 as i64 as u64 == bits {
                        Word(Imm, at(d), bits as u16, 0)
                    } else {
                        let k = constants.len();
                        constants.push(Slot(bits));
                        Word(Constant, at(d), k as u16, 0)
                    }
                }
                Op::TypeOf(d, s) => Word(Imm, at(d), Registry::encode_type(f.regs[s]), 0),
                Op::Move(d, s) => Word(Move, at(d), at(s), types.width(f.regs[s]) as u16),
                Op::Neg(d, s) if !matches!(f.regs[s], Type::I64 | Type::F64) => Word(
                    if f.regs[s] == Type::F32 {
                        SingleNeg
                    } else {
                        NegN(Width::of(f.regs[s]))
                    },
                    at(d),
                    at(s),
                    0,
                ),
                Op::Convert(d, s)
                    if !matches!(
                        (f.regs[d], f.regs[s]),
                        (Type::I64, Type::F64) | (Type::F64, Type::I64)
                    ) =>
                {
                    Word(Convert, at(d), at(s), 0)
                }
                Op::Neg(d, s) => Word(
                    if f.regs[s] == Type::F64 { FNeg } else { Neg },
                    at(d),
                    at(s),
                    0,
                ),
                Op::Convert(d, s) => Word(
                    if f.regs[s] == Type::F64 {
                        ToInt
                    } else {
                        ToFloat
                    },
                    at(d),
                    at(s),
                    0,
                ),
                Op::Binary(d, b, l, r) => {
                    let code = match (f.regs[l], b) {
                        (Type::F32, op) => Single(op),
                        (Type::U64, Bin::Lt) if matches!(next,Some(Op::JumpIfFalse(s,_)) if *s==d) => {
                            UnsignedLtBranch
                        }
                        (Type::U64, Bin::Lt) => UnsignedLt,
                        // Signed slots are sign-extended and the other unsigned
                        // widths fit positive i64, so comparisons can be shared.
                        (t, op)
                            if t != Type::I64
                                && t.is_integer()
                                && matches!(op, Bin::Add | Bin::Sub | Bin::Mul | Bin::Div) =>
                        {
                            let w = Width::of(t);
                            match op {
                                Bin::Add if matches!(next,Some(Op::Move(_,s)) if *s==d) => {
                                    AddMoveN(w)
                                }
                                Bin::Add => AddN(w),
                                Bin::Sub => SubN(w),
                                Bin::Mul => MulN(w),
                                Bin::Div => DivN(w),
                                _ => unreachable!(),
                            }
                        }
                        (Type::F64, Bin::Add) => FAdd,
                        (Type::F64, Bin::Sub) => FSub,
                        (Type::F64, Bin::Mul) => FMul,
                        (Type::F64, Bin::Div) => FDiv,
                        (Type::F64, Bin::Lt) => FLt,
                        (Type::F64, Bin::Eq) => FEq,
                        (Type::F64, Bin::Ne) => FNe,
                        (Type::Str | Type::Bytes, Bin::Eq) => TextEq,
                        (Type::Str | Type::Bytes, Bin::Ne) => TextNe,
                        (_, Bin::Add) if matches!(next,Some(Op::Move(_,s)) if *s==d) => AddMove,
                        (_, Bin::Lt) if matches!(next,Some(Op::JumpIfFalse(s,_)) if *s==d) => {
                            LtBranch
                        }
                        (_, Bin::Add) => Add,
                        (_, Bin::Sub) => Sub,
                        (_, Bin::Mul) => Mul,
                        (_, Bin::Div) => Div,
                        (_, Bin::Lt) => Lt,
                        (_, Bin::Eq) => Eq,
                        (_, Bin::Ne) => Ne,
                    };
                    Word(code, at(d), at(l), at(r))
                }
                Op::Jump(p) => Word(Jump, p as u16, 0, 0),
                Op::JumpIfFalse(s, p) => Word(Branch, at(s), p as u16, 0),
                Op::Select(..) => Word(Select, 0, 0, 0),
                Op::Spawn(..) | Op::Fork(..) => Word(Spawn, 0, 0, 0),
                Op::Yield(_) | Op::Exchange(..) => Word(Yield, 0, 0, 0),
                Op::Return(r) => Word(Return, at(r), types.width(f.result) as u16, 0),
                Op::Is(d, r, t) => Word(Is, at(d), at(r), t as u16),
                // Precompute the field offset once. Keep the expected tag
                // in the high byte so every access still checks the variant.
                Op::Read(d, r, t, k) if t <= 255 && types.width(f.regs[d]) == 1 => {
                    let offset = types.field(f.regs[r], t, k).unwrap().0;
                    if offset <= 255 {
                        Word(ReadSlot, at(d), at(r), ((t as u16) << 8) | offset as u16)
                    } else {
                        Word(Read, at(d), at(r), t as u16)
                    }
                }
                Op::Read(d, r, t, _) => Word(Read, at(d), at(r), t as u16),
                Op::SetField(dst, k, v) => Word(
                    SetField,
                    at(dst) + types.field(f.regs[dst], 0, k).unwrap().0 as u16,
                    at(v),
                    types.width(f.regs[v]) as u16,
                ),
                Op::Native(
                    d,
                    crate::Native::RefLoadField(k) | crate::Native::RefStoreField(k),
                    ref args,
                ) => {
                    let (Kind::Ref(t) | Kind::MutRef(t)) =
                        types.descriptor(f.regs[args[0]]).unwrap().kind
                    else {
                        unreachable!()
                    };
                    Word(
                        if args.len() == 1 {
                            RefLoadField
                        } else {
                            RefStoreField
                        },
                        at(d),
                        at(args[0]),
                        types.field(t, 0, k).unwrap().0 as u16,
                    )
                }
                Op::Pack(d, t, _) => Word(Pack, at(d), t as u16, types.width(f.regs[d]) as u16),
                Op::Call(d, id, ref args)
                    if args.len() == 1 && types.width(f.regs[args[0]]) == 1 =>
                {
                    Word(CallOne, at(d), id as u16, at(args[0]))
                }
                Op::Call(d, id, _) => Word(Call, at(d), id as u16, 0),
                Op::Native(
                    d,
                    crate::Native::Library(
                        op @ (Library::BitAnd | Library::BitOr | Library::BitXor),
                    ),
                    ref args,
                ) => {
                    let code = match op {
                        Library::BitAnd => BitAnd,
                        Library::BitOr => BitOr,
                        _ => BitXor,
                    };
                    Word(code, at(d), at(args[0]), at(args[1]))
                }
                Op::Native(d, crate::Native::Get, ref args)
                    if f.regs[args[1]] == Type::I64
                        && !types.inline(f.regs[d])
                        && matches!(
                            types.descriptor(f.regs[args[0]]).map(|t| &t.kind),
                            Some(Kind::Map(..))
                        ) =>
                {
                    Word(MapGetI64, at(d), at(args[0]), at(args[1]))
                }
                Op::Native(d, crate::Native::RefGet, ref args)
                    if types.inline(f.regs[d])
                        || f.regs[d].is_numeric()
                        || f.regs[d] == Type::Bool =>
                {
                    Word(
                        RefPlain,
                        at(d),
                        at(args[0]),
                        Registry::encode_type(f.regs[d]),
                    )
                }
                Op::Native(d, crate::Native::RefGet, ref args) => {
                    Word(RefGet, at(d), at(args[0]), types.width(f.regs[d]) as u16)
                }
                Op::Native(d, crate::Native::RefSet, ref args) => {
                    Word(RefSet, at(d), at(args[0]), at(args[1]))
                }
                Op::Native(d, crate::Native::ClosureIs(site), ref args)
                    if site <= u16::MAX as usize =>
                {
                    Word(ClosureIs, at(d), at(args[0]), site as u16)
                }
                Op::Native(d, crate::Native::Capture(_, index), ref args)
                    if index <= u16::MAX as usize =>
                {
                    Word(Capture, at(d), at(args[0]), index as u16)
                }
                Op::Native(d, crate::Native::Literal(..), _) => Word(Literal, at(d), 0, 0),
                Op::Native(d, crate::Native::Concat, ref args) => {
                    Word(Concat, at(d), at(args[0]), at(args[1]))
                }
                Op::Native(d, crate::Native::Array(_), ref args)
                    if args
                        .first()
                        .is_some_and(|&r| f.regs[r].is_numeric() || f.regs[r] == Type::Bool) =>
                {
                    let start = at(args[0]);
                    if f.regs[args[0]] == Type::I64
                        && args
                            .iter()
                            .enumerate()
                            .all(|(j, &r)| at(r) == start + j as u16)
                    {
                        Word(IntegerSlice, at(d), start, args.len() as u16)
                    } else {
                        Word(ScalarArray, at(d), 0, 0)
                    }
                }
                Op::Native(d, crate::Native::Array(_), ref args) if args.len() <= 4 => {
                    Word(SmallArray, at(d), 0, 0)
                }
                Op::Native(d, crate::Native::Get, ref args)
                    if types.fixed_array(f.regs[args[0]]).is_some() =>
                {
                    Word(FixedGet, at(d), at(args[0]), at(args[1]))
                }
                Op::Native(d, crate::Native::Get, ref args)
                    if !types.inline(f.regs[d])
                        && (f.regs[args[0]] == Type::Bytes
                            || matches!(
                                types.descriptor(f.regs[args[0]]).map(|t| &t.kind),
                                Some(Kind::Array(_))
                            )) =>
                {
                    Word(
                        if f.regs[args[0]] == Type::Bytes {
                            Indexed
                        } else {
                            ArrayGet
                        },
                        at(d),
                        at(args[0]),
                        at(args[1]),
                    )
                }
                Op::Native(d, ..) => Word(Native, at(d), 0, 0),
                Op::InvalidVariant => Word(Invalid, 0, 0, 0),
            };
            words.push(word);
        }
        let mut recurrences = vec![];
        let mut reductions = vec![];
        if cfg!(feature = "loop-specialization") {
            for (end, i) in f.code.iter().enumerate() {
                if let Op::Jump(start) = i.op
                    && let Some(r) =
                        reduction::Reduction::detect(f, layout, pinned, start, end, words[start])
                {
                    words[start] = Word(Code::Reduce, reductions.len() as u16, 0, 0);
                    reductions.push(r);
                } else if let Op::Jump(start) = i.op
                    && let Some(r) =
                        reduction::Recurrence::detect(f, layout, pinned, start, end, words[start])
                {
                    words[start] = Word(Code::Recurrence, recurrences.len() as u16, 0, 0);
                    recurrences.push(r);
                }
            }
        }
        use Code::*;
        // Keep each original PC independently executable. Only the first
        // instruction of a fused range needs a different dispatch tag.
        let mut pc = 0;
        while pc < words.len() {
            if let Word(Move, d, src, 1) = words[pc] {
                match words.get(pc + 1..pc + 3) {
                    Some([Word(LtBranch, _, lhs, rhs), Word(Branch, ..)]) if *lhs == d => {
                        words[pc] = Word(MoveLtBranch, d, src, *rhs);
                    }
                    Some([Word(Move, _, _, 1), Word(Move, _, _, 1)]) => {
                        words[pc] = Word(MoveTriple, d, src, 1);
                    }
                    _ => {}
                }
            }
            let Word(Imm, d, n, _) = words[pc] else {
                pc += 1;
                continue;
            };
            let mut count = 1;
            while matches!(words.get(pc+count),Some(Word(Imm,x,..)) if *x as usize==d as usize+count)
            {
                count += 1;
            }
            if count >= 3 && constants.len() + count <= u16::MAX as usize {
                let start = constants.len();
                constants.extend(
                    words[pc..pc + count]
                        .iter()
                        .map(|word| Slot(word.2 as i16 as i64 as u64)),
                );
                words[pc] = Word(LoadBlock, d, start as u16, count as u16);
                pc += count;
                continue;
            }
            match words.get(pc + 1) {
                Some(&Word(LtBranch, _, x, y)) if y == d && x != d => {
                    words[pc] = Word(ImmLtBranch, d, n, x)
                }
                Some(&Word(AddMove, _, x, y)) if y == d && x != d => {
                    words[pc] = Word(ImmAddMove, d, n, x)
                }
                Some(&Word(Sub, _, x, y)) if y == d && x != d => words[pc] = Word(ImmSub, d, n, x),
                _ => (),
            }
            pc += 1;
        }
        // A leaf guard returning the single argument unchanged. The call
        // still needs a physical frame and five units of fuel (call + guard).
        let return_below = match words.as_slice() {
            [
                Word(ImmLtBranch, _, n, 0),
                Word(LtBranch, flag, ..),
                Word(Branch, ..),
                Word(Return, 0, 1, _),
                ..,
            ] if f.params == 1 && *flag != 0 => Some(*n as i16),
            _ => None,
        };
        let leaf = match words.as_slice() {
            [Word(Return, 0, 1, _)] if f.params == 1 => Some(Leaf::Identity),
            [Word(Mul, d, 0, 0), Word(Return, r, 1, _)] if d == r => Some(Leaf::Square),
            [
                Word(Imm, t, k, _),
                Word(Add, d, 0, s),
                Word(Return, r, 1, _),
            ] if t == s && *t != 0 && d == r => Some(Leaf::Offset(*k as i16 as i64)),
            _ => None,
        };
        let pair = match &*f.code {
            [
                Instruction {
                    op: Op::Binary(d, op @ (Bin::Add | Bin::Sub | Bin::Mul), 0, 1),
                    ..
                },
                Instruction {
                    op: Op::Return(r), ..
                },
            ] if d == r && f.params == 2 && f.result == Type::I64 => Some(*op),
            _ => None,
        };
        Self {
            pair,
            leaf,
            return_below,
            read_only_provider: provider::eligible(f),
            reductions: reductions.into(),
            recurrences: recurrences.into(),
            dispatch: index_dispatch(f, types, &mut words),
            words: Words::new(words),
            constants: constants.into(),
        }
    }
}

#[cfg(all(test, feature = "compact-bytecode"))]
#[test]
fn packed_word_roundtrip_and_large_register_fallback() {
    use Code::*;
    let mut words = vec![
        Word(Imm, 255, 65535, 0),
        Word(Branch, 255, 65535, 0),
        Word(Jump, 65535, 0, 0),
        Word(ImmSub, 3, 65534, 262),
        Word(Read, 222, 300, 400),
        Word(Single(Bin::Div), 23, 34, 45),
    ];
    let packed = Words::pack(&words).unwrap();
    for (pc, &Word(code, a, b, c)) in words.iter().enumerate() {
        let Word(op, x, y, z) = packed.get(pc);
        assert_eq!((op, x, y, z), (code, a, b, c));
    }
    words.push(Word(Add, 256, 0, 1));
    assert!(matches!(Words::new(words), Words::Full(_)));
}
