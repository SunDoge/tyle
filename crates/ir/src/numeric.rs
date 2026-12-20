use super::*;

macro_rules! integers {
    ($($v:ident: $t:ty),+) => {
        impl Type {
            pub fn integer_bounds(self) -> Option<(i128, i128)> {
                match self {
                    $(Self::$v => Some((<$t>::MIN as i128, <$t>::MAX as i128)),)+
                    _ => None,
                }
            }
            pub fn is_integer(self) -> bool { matches!(self, $(Self::$v)|+) }
            pub fn integer(self, n: i128) -> Option<Value> {
                match self {
                    $(Self::$v => Some(Value::$v(<$t>::try_from(n).ok()?)),)+
                    _ => None,
                }
            }
            /// Decode a numeric slot using the verified type of its register.
            pub fn number_from_bits(self, bits: u64) -> Option<Value> {
                Some(match self {
                    $(Self::$v => Value::$v(bits as $t),)+
                    Self::F32 => Value::F32(f32::from_bits(bits as u32)),
                    Self::F64 => Value::F64(f64::from_bits(bits)),
                    _ => return None,
                })
            }
        }
        impl Value {
            pub fn as_integer(self) -> Option<i128> {
                match self {
                    $(Self::$v(x) => Some(i128::from(x)),)+
                    _ => None,
                }
            }
            /// Sign extend signed integers, zero extend unsigned and f32 bits.
            pub fn number_bits(self) -> Option<u64> {
                match self {
                    $(Self::$v(n) => Some(n as u64),)+
                    Self::F32(f) => Some(u64::from(f.to_bits())),
                    Self::F64(f) => Some(f.to_bits()),
                    _ => None,
                }
            }
        }
    }
}
integers!(I8: i8, I16: i16, I32: i32, I64: i64, U8: u8, U16: u16, U32: u32, U64: u64);

impl Type {
    pub fn is_numeric(self) -> bool {
        self.is_integer() || matches!(self, Self::F32 | Self::F64)
    }
    pub fn can_negate(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::F32 | Self::F64
        )
    }
}
