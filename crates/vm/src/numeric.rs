//! Use i128 intermediates for checked integer
//! conversions; operations on floating-point values use their declared width.
use super::*;
pub(super) fn convert(value: Value, to: Type) -> Result<Value, Trap> {
    use Value::{F32, F64};
    let integer = || value.as_integer().ok_or(Trap::SignatureMismatch);
    Ok(match to {
        Type::F32 => F32(match value {
            F64(x) if x.is_nan() => f32::NAN,
            F64(x) => x as f32,
            _ => integer()? as f32,
        }),
        Type::F64 => F64(match value {
            F32(x) if x.is_nan() => f64::NAN,
            F32(x) => f64::from(x),
            _ => integer()? as f64,
        }),
        _ => {
            // Rust truncates toward zero. Infinities and very large finite
            // values saturate outside every Tyle integer's interval.
            let n = match value {
                F32(x) if !x.is_nan() => x as i128,
                F64(x) if !x.is_nan() => x as i128,
                F32(_) | F64(_) => return Err(Trap::Overflow),
                _ => integer()?,
            };
            to.integer(n).ok_or(Trap::Overflow)?
        }
    })
}

// Keep the width in the spare byte of the opcode. The hot path never
// decodes tagged Values or revisits the verifier's instruction stream.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Width {
    I8,
    I16,
    I32,
    U8,
    U16,
    U32,
    U64,
}
impl Width {
    pub fn of(t: Type) -> Self {
        match t {
            Type::I8 => Self::I8,
            Type::I16 => Self::I16,
            Type::I32 => Self::I32,
            Type::U8 => Self::U8,
            Type::U16 => Self::U16,
            Type::U32 => Self::U32,
            Type::U64 => Self::U64,
            _ => unreachable!("verified integer width"),
        }
    }
    #[inline(always)]
    pub fn arithmetic(self, op: bytecode::Code, x: u64, y: u64) -> Result<u64, Trap> {
        use bytecode::Code::*;
        macro_rules! checked {
            ($t:ty) => {{
                let (a, b) = (x as $t, y as $t);
                match op {
                    AddN(_) | AddMoveN(_) => a.checked_add(b),
                    SubN(_) => a.checked_sub(b),
                    MulN(_) => a.checked_mul(b),
                    DivN(_) if b == 0 => return Err(Trap::DivisionByZero),
                    DivN(_) => a.checked_div(b),
                    NegN(_) => a.checked_neg(),
                    _ => unreachable!(),
                }
                .ok_or(Trap::Overflow)? as u64
            }};
        }
        Ok(match self {
            Self::I8 => checked!(i8),
            Self::I16 => checked!(i16),
            Self::I32 => checked!(i32),
            Self::U8 => checked!(u8),
            Self::U16 => checked!(u16),
            Self::U32 => checked!(u32),
            Self::U64 => checked!(u64),
        })
    }
}
#[inline]
pub fn single(op: Bin, a: u64, b: u64) -> u64 {
    use Bin::*;
    let (x, y) = (f32::from_bits(a as u32), f32::from_bits(b as u32));
    let value = match op {
        Add => x + y,
        Sub => x - y,
        Mul => x * y,
        Div => x / y,
        Lt => return (x < y) as u64,
        Eq => return (x == y) as u64,
        Ne => return (x != y) as u64,
    };
    u64::from(if value.is_nan() { f32::NAN } else { value }.to_bits())
}
