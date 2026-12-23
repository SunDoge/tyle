//! Only cell specializations visible at the Rust boundary use local Rc
//! handles. Script-only cells retain the ordinary C heap implementation.
use super::*;

const NEW: usize = 0;
const GET: usize = 1;
const SET: usize = 2;
const PUSH: usize = 3;
const UNIQUE: usize = 4;
const REMOVE: usize = 5;
const LEN: usize = 6;

// Keep these apart from low host import IDs and high scheduler/provider IDs.
fn opcode(n: u16, operation: usize) -> usize {
    usize::from(n) * 8 + operation
}

impl Bridge {
    pub(in crate::aot) fn rust_cell(&self, t: Type) -> bool {
        self.codecs.cells.contains(&codec::id(t))
    }
    pub(in crate::aot) fn cell_store_field(&self, t: Type, cell: Reg) -> String {
        format!(
            "ty_rust_import(s,SIZE_MAX/2+{},(TyRaw[]){{ty_raw(r[{cell}]),ty_raw(next)}})",
            opcode(codec::id(t), SET)
        )
    }
    pub(in crate::aot) fn cell_call(&self, t: Type, op: &Native, args: &[Reg]) -> Option<String> {
        let operation = match op {
            Native::RefNew(_) => NEW,
            Native::RefGet => GET,
            Native::RefSet => SET,
            Native::RefPush => PUSH,
            Native::RefInsertUnique => UNIQUE,
            Native::RefRemoveValue => REMOVE,
            _ => return None,
        };
        let id = codec::id(t);
        if !self.codecs.cells.contains(&id) {
            return None;
        }
        let args = args
            .iter()
            .map(|r| format!("ty_raw(r[{r}])"))
            .collect::<Vec<_>>()
            .join(",");
        let call = format!(
            "ty_rust_import(s,SIZE_MAX/2+{},(TyRaw[]){{{args}}})",
            opcode(id, operation)
        );
        // Debit before scanning or shifting. Both dispatches run synchronously
        // on the same thread without invoking user code in between.
        if matches!(operation, UNIQUE | REMOVE) {
            let len = opcode(id, LEN);
            Some(format!(
                "(ty_debit(s,ty_rust_import(s,SIZE_MAX/2+{len},(TyRaw[]){{{args}}}).bits),{call})"
            ))
        } else {
            Some(call)
        }
    }
}

impl codec::Codecs {
    pub(super) fn cell_ops(&mut self, types: &Registry, n: u16, inner: Type) {
        let elem = codec::id(inner);
        self.cells.insert(n);
        let mut emit = |op, body: String| {
            let code = opcode(n, op);
            let get = if op == NEW {
                String::new()
            } else {
                format!("let cell=dec{n}(unsafe{{*args}},budget)?;")
            };
            writeln!(
                self.cell_dispatch,
                "i if i==usize::MAX/2+{code}=>{{{get}{body}}},"
            )
            .unwrap();
        };
        emit(
            NEW,
            format!(
                r#"
            let value=dec{elem}(unsafe{{*args}},budget)?;
            budget.keep_cell(&value)?;
            let cell=std::rc::Rc::new(std::cell::RefCell::new(value));
            enc{n}(&cell,&mut ctx.arena,budget)"#
            ),
        );
        // The table owns a strong reference. Its backing data stays alive
        // through ty_load_raw, which copies synchronously without callbacks.
        emit(
            GET,
            format!(
                r#"
            let value=cell.try_borrow().map_err(|_|"Ref already mutably borrowed")?;
            enc{elem}(&value,&mut ctx.arena,budget)"#
            ),
        );
        let borrow =
            r#"let mut current=cell.try_borrow_mut().map_err(|_|"Ref already borrowed")?;"#;
        emit(
            SET,
            format!(
                r#"
            let value=dec{elem}(unsafe{{*args.add(1)}},budget)?;
            budget.keep_cell(&value)?;
            {borrow} *current=value; Ok(Raw::num(1))"#
            ),
        );
        let Some(Kind::Array(item)) = types.descriptor(inner).map(|d| &d.kind) else {
            return;
        };
        let prepare = format!(
            "let item=dec{}(unsafe{{*args.add(1)}},budget)?;{borrow}",
            codec::id(*item)
        );
        let push = r#"if current.len()>=65536{return Err("T009 HeapLimit".into());}
                    budget.keep_cell(&item)?;
                    current.try_reserve(1).map_err(|_|"T016 OutOfMemory")?;
                    current.push(item); Ok(Raw::num(1))"#;
        emit(PUSH, format!("{prepare}{push}"));
        if *item == Type::I64 {
            emit(
                LEN,
                r#"let current=cell.try_borrow().map_err(|_|"Ref already borrowed")?;
                Ok(Raw::num(current.len() as u64))"#
                    .into(),
            );
            emit(
                UNIQUE,
                format!("{prepare} if current.contains(&item){{return Ok(Raw::num(0));}} {push}"),
            );
            emit(
                REMOVE,
                format!(
                    "{prepare} if let Some(i)=current.iter().position(|x|*x==item){{current.remove(i);Ok(Raw::num(1))}}else{{Ok(Raw::num(0))}}"
                ),
            );
        }
    }
}
