//! The only native boundary. No raw addresses escape the owning Code.
use super::*;
use cranelift_codegen::ir::{AbiParam, types::I64};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Linkage, Module, default_libcall_names};

type Entry = unsafe extern "C" fn(*mut u64, u64) -> i64;
struct Owner(Option<JITModule>);
impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(module) = self.0.take() {
            // SAFETY: the entry is private, invoked only under a borrow, and
            // contains no calls or references to other generated functions.
            unsafe { module.free_memory() }
        }
    }
}

pub(super) struct Code {
    // Cranelift modules are Send but not Sync. Only Drop touches the
    // module after finalization. Calls share immutable RX code without locking.
    _owner: std::sync::Mutex<Owner>,
    entry: Entry,
    pub(super) bytes: usize,
}

impl Code {
    pub(super) fn compile(f: &Function) -> Result<Self, String> {
        let builder = JITBuilder::with_flags(&[("opt_level", "speed")], default_libcall_names())
            .map_err(|e| e.to_string())?;
        let mut owner = Owner(Some(JITModule::new(builder)));
        let module = owner.0.as_mut().unwrap();
        let mut ctx = module.make_context();
        let ptr = module.target_config().pointer_type();
        ctx.func
            .signature
            .params
            .extend([AbiParam::new(ptr), AbiParam::new(I64)]);
        ctx.func.signature.returns.push(AbiParam::new(I64));
        let id = module
            .declare_function("tyle_leaf", Linkage::Local, &ctx.func.signature)
            .map_err(|e| e.to_string())?;
        emit::lower(f, &mut ctx.func, module.target_config());
        module
            .define_function(id, &mut ctx)
            .map_err(|e| e.to_string())?;
        let bytes = ctx.compiled_code().unwrap().code_buffer().len();
        module.finalize_definitions().map_err(|e| e.to_string())?;
        // SAFETY: the signature above uses the host C ABI, pointer + u64 -> i64.
        let entry =
            unsafe { std::mem::transmute::<*const u8, Entry>(module.get_finalized_function(id)) };
        Ok(Self {
            _owner: std::sync::Mutex::new(owner),
            entry,
            bytes,
        })
    }
    pub(super) fn run(&self, io: &mut [u64; MAX_ARGS], fuel: u64) -> i64 {
        // SAFETY: emit only reads constant argument offsets < MAX_ARGS and
        // stores one 64-bit result at offset zero. io lives through the call.
        unsafe { (self.entry)(io.as_mut_ptr(), fuel) }
    }
}
