//! Optional native backends for explicitly selected synchronous Tyle entries.

pub use tyle_ir::VerifiedModule;
use tyle_ir::{Failure, Value};

#[cfg(feature = "cranelift")]
pub mod cranelift;
#[cfg(feature = "cranelift")]
pub use cranelift::Cranelift;

/// A trusted host compiler. Return Ok(None) to leave unsupported functions
/// interpreted. Compilation errors are reported before the script is used.
pub trait Engine: Send + Sync {
    fn compile(
        &self,
        module: &VerifiedModule,
        name: &str,
    ) -> Result<Option<Box<dyn Executable>>, String>;
}

/// Owned code shared by all instances of one script. Implementations must
/// preserve the signature, fuel, traps and spans of the verified function.
/// Only accept self-contained functions requiring no VM heap or host grants.
pub trait Executable: Send + Sync {
    fn call(&self, args: &[Value], fuel: u64) -> Result<Value, Failure>;
    fn code_bytes(&self) -> usize;
}

#[cfg(feature = "xla")]
pub mod xla;
