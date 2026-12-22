//! Browser / Node host for the same verified register VM used by the CLI.
//! Only explicitly enabled bounded output buffers are exposed to scripts.
use serde_json::json;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};
use tyle_compiler::{Diagnostic, compile, compile_script};
use tyle_vm::{Frame, OutputStream, Slot, Span, Trap, Type, Value, VerifiedModule, Vm};
use wasm_bindgen::prelude::*;

#[derive(Default)]
struct Capture(String);
impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > 64 * 1024 - self.0.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        let text = std::str::from_utf8(buf).map_err(|_| io::ErrorKind::InvalidData)?;
        self.0.push_str(text);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
const DEPTH: usize = 128;

fn error(code: &str, message: &str, span: Span) -> String {
    json!({"code":code,"message":message,"start":span.start,"end":span.end}).to_string()
}
fn diagnostic(d: Diagnostic) -> String {
    error(d.code, &d.message, d.span)
}
fn allocation() -> String {
    error(
        "T000",
        "cannot allocate execution workspace",
        Span::default(),
    )
}

#[wasm_bindgen]
pub fn check(source: &str) -> Result<(), String> {
    compile(source.as_bytes()).map(drop).map_err(diagnostic)
}

#[wasm_bindgen]
pub struct Program {
    module: VerifiedModule,
    slots: Vec<Slot>,
    frames: Vec<Frame>,
    stdout: Arc<Mutex<Capture>>,
    stderr: Arc<Mutex<Capture>>,
}

#[wasm_bindgen]
impl Program {
    #[wasm_bindgen(constructor)]
    pub fn new(source: &str) -> Result<Program, String> {
        let module = compile_script(source.as_bytes()).map_err(diagnostic)?;
        let count = module.slots_for_depth(DEPTH).ok_or_else(allocation)?;
        let mut slots = Vec::new();
        slots.try_reserve_exact(count).map_err(|_| allocation())?;
        slots.resize(count, Slot::default());
        Ok(Self {
            module,
            slots,
            stdout: Default::default(),
            stderr: Default::default(),
            frames: vec![Frame::default(); DEPTH],
        })
    }

    pub fn take_stdout(&self) -> String {
        std::mem::take(&mut self.stdout.lock().unwrap().0)
    }
    pub fn take_stderr(&self) -> String {
        std::mem::take(&mut self.stderr.lock().unwrap().0)
    }

    pub fn run(&mut self, fuel: u64, stdout: bool, stderr: bool) -> Result<String, String> {
        // Reuse verified code and workspace. Heap handles never cross runs.
        let mut vm = Vm::new(&self.module, &mut self.slots, &mut self.frames);
        self.stdout.lock().unwrap().0.clear();
        self.stderr.lock().unwrap().0.clear();
        if stdout {
            vm.runtime.grant_output(
                self.module.registry(),
                OutputStream::Stdout,
                self.stdout.clone(),
            );
        }
        if stderr {
            vm.runtime.grant_output(
                self.module.registry(),
                OutputStream::Stderr,
                self.stderr.clone(),
            );
        }
        let value = vm
            .call("main", &[], fuel)
            .map_err(|e| error(e.trap.code(), &e.trap.to_string(), e.span))?;
        let types = self.module.registry();
        let ty = types.name(value.ty());
        let invalid = |trap: Trap| error(trap.code(), &trap.to_string(), Span::default());
        // Transport numbers as text to preserve 64-bit integers, -0 and infinities.
        let data = match value {
            Value::Bool(b) => json!(b),
            Value::Type(t) => json!(types.name(t)),
            Value::Ref(_) if matches!(value.ty(), Type::Str | Type::Atom) => {
                json!(vm.runtime.heap.as_str(value).map_err(invalid)?)
            }
            Value::Ref(_) if value.ty() == Type::Bytes => {
                use std::fmt::Write;
                let bytes = vm.runtime.heap.as_bytes(value).map_err(invalid)?;
                let mut hex = String::with_capacity(bytes.len() * 2);
                for byte in bytes {
                    let _ = write!(hex, "{byte:02x}");
                }
                json!(hex)
            }
            Value::Ref(_) if ty == "void" => json!(null),
            Value::Ref(_) => {
                return Err(error(
                    "W001",
                    &format!("cannot export {ty}; return a scalar or encode it with json::encode"),
                    Span::default(),
                ));
            }
            Value::F32(n) => json!(n.to_string()),
            Value::F64(n) => json!(n.to_string()),
            n => json!(
                n.as_integer()
                    .ok_or_else(|| invalid(Trap::SignatureMismatch))?
                    .to_string()
            ),
        };
        Ok(json!({"type":ty,"value":data}).to_string())
    }
}
