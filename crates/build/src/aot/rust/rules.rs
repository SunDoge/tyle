//! A build rule receives borrowed, typed data and a transaction-local action
//! log. Neither operation needs an executable function pointer from the user.
use super::*;

#[derive(Default)]
pub(super) struct Providers {
    slots: BTreeMap<u16, (usize, String)>,
    pub fields: String,
}
impl Bridge {
    pub(in crate::aot) fn provider_count(&self) -> usize {
        self.providers.slots.len()
    }
    pub(in crate::aot) fn provider(&mut self, types: &Registry, t: Type) -> Result<(), String> {
        let id = codec::id(t);
        if self.providers.slots.contains_key(&id) {
            return Ok(());
        }
        let name = types.name(t);
        let mut field = String::new();
        let mut chars = name.chars().peekable();
        while let Some(c) = chars.next() {
            if !c.is_ascii_alphanumeric() {
                if !field.ends_with('_') {
                    field.push('_');
                }
                continue;
            }
            if c.is_ascii_uppercase()
                && !field.is_empty()
                && !field.ends_with('_')
                && (field.ends_with(|c: char| c.is_ascii_lowercase())
                    || chars.peek().is_some_and(char::is_ascii_lowercase))
            {
                field.push('_');
            }
            field.push(c.to_ascii_lowercase());
        }
        let field = ident(field.trim_end_matches('_'))?;
        if self.providers.slots.values().any(|(_, f)| *f == field) {
            return Err(format!("conflicting provider name {name}"));
        }
        let ty = self.codecs.ty(types, t, true)?;
        let slot = self.provider_count();
        let opcode = 3 + slot;
        writeln!(self.providers.fields, "    pub {field}: Option<{ty}>,").unwrap();
        // Negative dispatch IDs are reserved for the private runtime protocol.
        writeln!(
            self.dispatch,
            r#"
                n if n==usize::MAX-{opcode} => {{
                    let providers=ctx.access.providers.ok_or("missing Providers")?;
                    let (tag,data)=match &providers.{field} {{
                        Some(v)=>(0,enc{id}(v,&mut ctx.arena,budget)?),
                        None=>(1,Raw::view(b"provider absent")),
                    }};
                    Ok(ctx.arena.record(2,tag,vec![data]))
                }}"#
        )
        .unwrap();
        self.providers.slots.insert(id, (slot, field));
        Ok(())
    }
    pub(in crate::aot) fn provider_slot(&self, t: Type) -> usize {
        self.providers.slots[&codec::id(t)].0
    }
}

// Effects compose through recursion and task spawning. A pending host
// request also requires the ordinary host argument.
pub(in crate::aot) const HOST: u8 = 1;
pub(in crate::aot) const ASYNC: u8 = 2;
pub(in crate::aot) const PROVIDERS: u8 = 4;
pub(in crate::aot) const ACTIONS: u8 = 8;
