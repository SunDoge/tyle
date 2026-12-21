//! Build Tyle modules in Cargo build scripts, or use the same native backend
//! as the Tyle CLI with already verified register IR.
#[cfg(feature = "aot")]
mod aot;
#[cfg(feature = "aot")]
mod native;
pub mod package;
#[cfg(feature = "aot")]
pub use aot::target_width;
#[cfg(feature = "aot")]
pub use native::Native;

#[cfg(feature = "aot")]
mod cargo;
#[cfg(feature = "aot")]
pub use cargo::{Builder, compile};

#[cfg(feature = "aot")]
fn zig() -> std::ffi::OsString {
    std::env::var_os("TYLE_ZIG").unwrap_or_else(|| "zig".into())
}
