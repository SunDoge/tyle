use super::*;
#[cfg(feature = "bytecode")]
mod image;
#[cfg(feature = "bytecode")]
pub use image::{FunctionSnapshot, ImageError};
use std::sync::atomic::{AtomicU32, Ordering};

const INLINE_LIMIT: usize = 256;
// A fixed array may use the entire payload limit plus its internal tag.
pub const MAX_WIDTH: usize = INLINE_LIMIT + 1;
pub const MAX_TYPES: usize = 512;
pub const MAX_FRAME: usize = 16384;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id {
    owner: u32,
    index: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Shape {
    Unit,
    Tuple,
    Named,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct Variant {
    pub name: String,
    pub shape: Shape,
    pub fields: Vec<(String, Type)>,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum Kind {
    Enum(Vec<Variant>),
    Interface(Vec<Variant>),
    Struct(Variant),
    Ref(Type),
    MutRef(Type),
    Array(Type),
    Map(Type, Type),
    Opaque,
    Closure {
        inputs: Vec<Type>,
        result: Type,
        captures: Vec<Vec<Type>>,
        dispatch: Option<usize>,
    },
    Channel(Type),
}
#[derive(Debug, Clone)]
pub struct Descriptor {
    pub name: String,
    pub kind: Kind,
    width: usize,
    references: bool,
    sendable: bool,
}
impl Descriptor {
    fn fixed_array(&self) -> Option<(Type, usize)> {
        let Kind::Struct(v) = &self.kind else {
            return None;
        };
        if v.fields.len() > INLINE_LIMIT
            || !self.name.starts_with("Array<")
            || v.shape != Shape::Tuple
        {
            return None;
        }
        let element = v.fields.first()?.1;
        v.fields
            .iter()
            .all(|(_, ty)| *ty == element)
            .then_some((element, v.fields.len()))
    }

    pub fn variants(&self) -> &[Variant] {
        match &self.kind {
            Kind::Enum(v) | Kind::Interface(v) => v,
            Kind::Struct(v) => std::slice::from_ref(v),
            _ => &[],
        }
    }
    pub fn inline(&self) -> bool {
        matches!(
            self.kind,
            Kind::Enum(_) | Kind::Interface(_) | Kind::Struct(_)
        )
    }
}
#[derive(Debug)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub enum JsonDefault {
    Text(String),
    Scalar(Value),
}
#[derive(Debug, Default)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct JsonField {
    pub rename: Option<String>,
    pub default: Option<JsonDefault>,
    pub validate: Option<String>,
    pub span: Span,
}
/// Descriptive metadata only. A method grants no authority to invoke an import.
#[derive(Debug)]
#[cfg_attr(feature = "bytecode", derive(serde::Serialize, serde::Deserialize))]
pub struct MethodInfo {
    pub name: String,
    pub signature: String,
    pub imported: bool,
    pub no_suspend: bool,
    pub public: bool,
    pub span: Span,
}
#[derive(Debug)]
pub struct Registry {
    methods: std::collections::BTreeMap<
        Type,
        std::collections::BTreeMap<String, std::sync::Arc<MethodInfo>>,
    >,

    validators: std::collections::BTreeMap<Type, (String, Span)>,
    json: std::collections::BTreeMap<(Type, usize), JsonField>,
    owner: u32,
    types: Vec<Descriptor>,
    exports: std::collections::BTreeSet<String>,
    module: String,
    version: u32,
}
impl Default for Registry {
    fn default() -> Self {
        Self::new("main", 1)
    }
}
impl Registry {
    pub fn identity(&self) -> u32 {
        self.owner
    }
    pub fn new(module: &str, version: u32) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let owner = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .unwrap_or(0);
        Self {
            owner,
            types: vec![],
            methods: Default::default(),
            validators: Default::default(),
            json: Default::default(),
            exports: Default::default(),
            module: module.into(),
            version,
        }
    }
    /// Complete the capture table only once all bodies have been checked.
    pub fn define_captures(
        &mut self,
        ty: Type,
        entry: usize,
        shapes: Vec<Vec<Type>>,
    ) -> Result<(), Trap> {
        let Type::Named(id) = ty else {
            return Err(Trap::SignatureMismatch);
        };
        if id.owner != self.owner {
            return Err(Trap::SignatureMismatch);
        }
        let Some(Descriptor {
            kind: Kind::Closure {
                captures, dispatch, ..
            },
            ..
        }) = self.types.get_mut(id.index as usize)
        else {
            return Err(Trap::SignatureMismatch);
        };
        if dispatch.is_some() || !captures.is_empty() {
            return Err(Trap::SignatureMismatch);
        }
        *dispatch = Some(entry);
        *captures = shapes;
        Ok(())
    }
    pub fn expose(&mut self, name: &str) -> Result<(), Trap> {
        if name.len() > 512 || self.exports.len() >= MAX_CODE {
            return Err(Trap::HeapLimit);
        }
        self.exports.insert(name.into());
        Ok(())
    }
    pub fn is_public(&self, name: &str) -> bool {
        self.exports.contains(name)
    }
    fn id(&self, i: usize) -> Type {
        Type::Named(Id {
            owner: self.owner,
            index: i as u32,
        })
    }
    pub fn lookup(&self, name: &str) -> Option<Type> {
        self.types
            .iter()
            .position(|d| d.name == name)
            .map(|i| self.id(i))
    }
    /// Fixed arrays are homogeneous tuple records. Check the complete
    /// shape here because a host can supply arbitrary descriptor names.
    pub fn fixed_array(&self, t: Type) -> Option<(Type, usize)> {
        self.descriptor(t)?.fixed_array()
    }
    pub fn descriptor(&self, t: Type) -> Option<&Descriptor> {
        let Type::Named(id) = t else { return None };
        if id.owner != self.owner {
            return None;
        }
        self.types.get(id.index as usize)
    }
    pub fn name(&self, t: Type) -> &str {
        self.descriptor(t).map_or_else(|| t.name(), |d| &d.name)
    }
    pub fn record_name(&self, t: Type) -> Result<arrayvec::ArrayString<832>, Trap> {
        use std::fmt::Write;
        let mut name = arrayvec::ArrayString::new();
        if let Some(d) = self.descriptor(t) {
            write!(
                &mut name,
                "{}:{}:{}:{}",
                self.module.len(),
                self.module,
                self.version,
                d.name
            )
            .map_err(|_| Trap::HeapLimit)?;
        } else {
            name.try_push_str(t.name()).map_err(|_| Trap::HeapLimit)?;
        }
        Ok(name)
    }
    pub fn external_id(&self, t: Type) -> Option<String> {
        let d = self.descriptor(t)?;
        Some(format!(
            "{}:{}:{}:{}",
            self.module.len(),
            self.module,
            self.version,
            d.name
        ))
    }
    pub fn declare(&mut self, name: &str) -> Result<Type, &'static str> {
        if self.owner == 0
            || self.module.len() > 256
            || name.is_empty()
            || name.len() > 512
            || self.types.len() >= MAX_TYPES
            || self.lookup(name).is_some()
        {
            return Err("duplicate or invalid type declaration");
        }
        let ty = self.id(self.types.len());
        self.types.push(Descriptor {
            name: name.into(),
            kind: Kind::Opaque,
            width: 0,
            references: false,
            sendable: false,
        });
        Ok(ty)
    }
    pub fn define(&mut self, ty: Type, kind: Kind) -> Result<(), &'static str> {
        let Type::Named(id) = ty else {
            return Err("invalid declaration");
        };
        if self.descriptor(ty).is_none_or(|d| d.width != 0) {
            return Err("unknown or duplicate definition");
        }
        let d = &mut self.types[id.index as usize];
        d.kind = kind;
        d.width = usize::MAX;
        Ok(())
    }
    pub fn valid(&self, ty: Type) -> bool {
        !matches!(ty, Type::Named(_)) || self.descriptor(ty).is_some()
    }
    /// Scalar equality never exposes an allocation choice for a container or closure.
    pub fn scalar_equality(&self, t: Type) -> bool {
        !matches!(t, Type::Named(_))
            || matches!(self.descriptor(t).map(|d| &d.kind), Some(Kind::Opaque))
    }
    pub fn inline(&self, ty: Type) -> bool {
        self.descriptor(ty).is_some_and(Descriptor::inline)
    }
    /// Structural, module-local transfer eligibility after layout validation.
    pub fn is_sendable(&self, ty: Type) -> bool {
        match ty {
            Type::Named(_) => self.descriptor(ty).is_some_and(|d| d.sendable),
            _ => true,
        }
    }

    // Start with all data types eligible. Propagate exclusions to a fixed
    // point, including through cycles such as Node { children: Vec<Node> }.
    fn infer_sendable(&mut self) {
        for d in &mut self.types {
            d.sendable = matches!(
                d.kind,
                Kind::Struct(_) | Kind::Enum(_) | Kind::Array(_) | Kind::Map(..)
            );
        }
        loop {
            let mut changed = false;
            for i in 0..self.types.len() {
                let d = &self.types[i];
                if !d.sendable {
                    continue;
                }
                let ok = match d.kind {
                    Kind::Array(t) => self.is_sendable(t),
                    Kind::Map(k, v) => self.is_sendable(k) && self.is_sendable(v),
                    _ => d
                        .variants()
                        .iter()
                        .all(|v| v.fields.iter().all(|&(_, t)| self.is_sendable(t))),
                };
                if !ok {
                    self.types[i].sendable = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    pub fn references(&self, ty: Type) -> bool {
        match ty {
            Type::Str | Type::Bytes | Type::Atom => true,
            Type::Named(_) => self.descriptor(ty).is_some_and(|d| d.references),
            _ => false,
        }
    }
    pub fn width(&self, ty: Type) -> usize {
        self.descriptor(ty).map_or(1, |d| d.width)
    }
    /// Only the prelude Option layout has nullable JSON semantics.
    pub fn option_element(&self, ty: Type) -> Option<Type> {
        let d = self.descriptor(ty)?;
        if !d.name.starts_with("Option<") {
            return None;
        }
        let [some, none] = d.variants() else {
            return None;
        };
        if some.name != "Some"
            || some.shape != Shape::Tuple
            || some.fields.len() != 1
            || none.name != "None"
            || none.shape != Shape::Unit
            || !none.fields.is_empty()
        {
            return None;
        }
        Some(some.fields[0].1)
    }
    /// Payloads in the canonical prelude Result layout. The name alone
    /// cannot establish the tag order or the shape of a foreign descriptor.
    pub fn result_parts(&self, ty: Type) -> Option<(Type, Type)> {
        let d = self.descriptor(ty)?;
        let Kind::Enum(variants) = &d.kind else {
            return None;
        };
        let [ok, err] = variants.as_slice() else {
            return None;
        };
        if !d.name.starts_with("Result<")
            || ok.name != "Ok"
            || ok.shape != Shape::Tuple
            || ok.fields.len() != 1
            || err.name != "Err"
            || err.shape != Shape::Tuple
            || err.fields.len() != 1
        {
            return None;
        }
        Some((ok.fields[0].1, err.fields[0].1))
    }
    pub fn variant(&self, ty: Type, tag: usize) -> Option<&Variant> {
        self.descriptor(ty)?.variants().get(tag)
    }
    pub fn field(&self, ty: Type, tag: usize, index: usize) -> Option<(usize, Type)> {
        let v = self.variant(ty, tag)?;
        let field = v.fields.get(index)?.1;
        let offset = v.fields[..index]
            .iter()
            .try_fold(1usize, |a, (_, t)| a.checked_add(self.width(*t)))?;
        Some((offset, field))
    }
    pub fn methods(&self, t: Type) -> impl Iterator<Item = &MethodInfo> {
        self.methods
            .get(&t)
            .into_iter()
            .flat_map(|items| items.values().map(AsRef::as_ref))
    }
    pub fn add_method(&mut self, t: Type, info: MethodInfo) -> Result<(), &'static str> {
        if self.descriptor(t).is_none()
            || info.name.is_empty()
            || info.name.len() > 256
            || info.signature.len() > MAX_CODE
        {
            return Err("invalid method metadata");
        }
        let methods = self.methods.entry(t).or_default();
        if methods
            .insert(info.name.clone(), std::sync::Arc::new(info))
            .is_some()
        {
            return Err("duplicate method");
        }
        Ok(())
    }
    pub fn inherit_method(
        &mut self,
        receiver: Type,
        parent: Type,
        name: &str,
    ) -> Result<(), &'static str> {
        let info = self
            .methods
            .get(&parent)
            .and_then(|m| m.get(name))
            .ok_or("unknown parent method")?
            .clone();
        if !self.valid(receiver) {
            return Err("invalid method owner");
        }
        self.methods
            .entry(receiver)
            .or_default()
            .entry(name.to_owned())
            .or_insert(info);
        Ok(())
    }
    pub fn set_validator(&mut self, t: Type, name: String, s: Span) {
        self.validators.insert(t, (name, s));
    }
    pub fn validators(&self) -> impl Iterator<Item = (&Type, &(String, Span))> {
        self.validators.iter()
    }
    pub fn validator(&self, t: Type) -> Option<&str> {
        self.validators.get(&t).map(|(n, _)| n.as_str())
    }
    pub fn set_json_rule(&mut self, t: Type, i: usize, rule: JsonField) {
        self.json.insert((t, i), rule);
    }
    pub fn json_rules(&self) -> impl Iterator<Item = (&(Type, usize), &JsonField)> {
        self.json.iter()
    }
    pub fn json_rule(&self, t: Type, i: usize) -> Option<&JsonField> {
        self.json.get(&(t, i))
    }
    pub fn wire_name<'a>(&'a self, t: Type, i: usize, name: &'a str) -> &'a str {
        self.json_rule(t, i)
            .and_then(|r| r.rename.as_deref())
            .unwrap_or(name)
    }
    fn validate_json(&self) -> Result<(), &'static str> {
        let mut checked = std::collections::BTreeSet::new();
        for (&(t, i), rule) in &self.json {
            let Some(Kind::Struct(v)) = self.descriptor(t).map(|d| &d.kind) else {
                return Err("invalid JSON owner");
            };
            let (_, ty) = v.fields.get(i).ok_or("invalid JSON field")?;
            if let Some(d) = &rule.default {
                let valid = match d {
                    JsonDefault::Text(s) => *ty == Type::Str && s.len() <= 1 << 20,
                    JsonDefault::Scalar(x) => {
                        !matches!(x, Value::Type(_) | Value::Ref(_)) && x.ty() == *ty
                    }
                };
                if !valid {
                    return Err("invalid JSON default");
                }
            }
            if checked.insert(t) {
                let mut names = std::collections::BTreeSet::new();
                for (index, (name, _)) in v.fields.iter().enumerate() {
                    let key = self.wire_name(t, index, name);
                    if key.is_empty() || key.len() > 1024 || !names.insert(key) {
                        return Err("invalid or duplicate JSON field name");
                    }
                }
            }
        }
        Ok(())
    }
    pub fn validate(&mut self) -> Result<(), &'static str> {
        use std::collections::BTreeSet;
        self.validate_json()?;
        let mut metadata = 4usize << 20;
        for (&ty, methods) in &self.methods {
            if !matches!(
                self.descriptor(ty).map(|d| &d.kind),
                Some(Kind::Opaque | Kind::Struct(_) | Kind::Enum(_) | Kind::Interface(_))
            ) {
                return Err("invalid method owner");
            }
            for m in methods.values() {
                metadata = metadata
                    .checked_sub(m.signature.len() + m.name.len() + 64)
                    .ok_or("method metadata limit")?;
            }
        }
        let mut count = 0;
        for d in &self.types {
            if d.width == 0 {
                return Err("missing type definition");
            }
            let mut names = BTreeSet::new();
            if d.inline()
                && (d.variants().is_empty() && !matches!(d.kind, Kind::Interface(_))
                    || d.variants().len() > 256)
            {
                return Err("invalid variant count");
            }
            match d.kind {
                Kind::Interface(ref implementations) => {
                    let mut receivers = BTreeSet::new();
                    for v in implementations {
                        let [(_, ty)] = v.fields.as_slice() else {
                            return Err("invalid interface payload");
                        };
                        let owner = match self.descriptor(*ty).map(|d| &d.kind) {
                            Some(Kind::Ref(inner) | Kind::MutRef(inner)) => *inner,
                            _ => *ty,
                        };
                        if v.shape != Shape::Tuple
                            || !receivers.insert(*ty)
                            || self.name(*ty) != v.name
                            || !matches!(
                                self.descriptor(owner).map(|d| &d.kind),
                                Some(Kind::Struct(_) | Kind::Enum(_) | Kind::Opaque)
                            )
                        {
                            return Err("invalid interface receiver");
                        }
                    }
                }
                Kind::Closure {
                    ref inputs,
                    result,
                    ref captures,
                    ..
                } => {
                    if inputs.len() > 15
                        || !self.valid(result)
                        || inputs.iter().any(|&t| !self.valid(t))
                    {
                        return Err("invalid closure signature");
                    }
                    for env in captures {
                        count += env.len() + 1;
                        if env.len() > MAX_REGS
                            || count > 16384
                            || env.iter().any(|&t| !self.valid(t))
                        {
                            return Err("invalid closure environment");
                        }
                    }
                }
                Kind::Ref(t) | Kind::MutRef(t) | Kind::Array(t) | Kind::Channel(t)
                    if !self.valid(t) =>
                {
                    return Err("invalid element type");
                }
                Kind::Map(k, v) if !self.valid(k) || !self.valid(v) => {
                    return Err("invalid map types");
                }
                _ => {}
            }
            for v in d.variants() {
                if !names.insert(&v.name)
                    || v.name.len() > 256
                    || v.name.is_empty()
                    || v.fields.len() > INLINE_LIMIT
                    || v.shape == Shape::Unit && !v.fields.is_empty()
                {
                    return Err("invalid variant");
                }
                count += 1 + v.fields.len();
                if count > 16384 {
                    return Err("type metadata limit");
                }
                let mut fields = BTreeSet::new();
                for (n, t) in &v.fields {
                    if !self.valid(*t) || n.len() > 256 || n.is_empty() || !fields.insert(n) {
                        return Err("invalid or duplicate field");
                    }
                }
            }
        }
        for d in &mut self.types {
            d.references = !d.inline();
            d.width = if d.inline() { usize::MAX } else { 1 };
        }
        loop {
            let mut changed = false;
            let mut pending = false;
            'item: for i in 0..self.types.len() {
                let d = &self.types[i];
                if d.width != usize::MAX {
                    continue;
                }
                let limit = if d.fixed_array().is_some() {
                    MAX_WIDTH
                } else {
                    INLINE_LIMIT
                };
                let mut width = 1;
                let mut references = false;
                for v in d.variants() {
                    let mut sum = 1usize;
                    for (_, t) in &v.fields {
                        references |= self.references(*t);
                        let w = self.width(*t);
                        if w == usize::MAX {
                            pending = true;
                            continue 'item;
                        }
                        sum = sum
                            .checked_add(w)
                            .filter(|&n| n <= limit)
                            .ok_or("inline width exceeded")?;
                    }
                    width = width.max(sum);
                }
                self.types[i].width = width;
                self.types[i].references = references;
                changed = true;
            }
            if !pending {
                self.infer_sendable();
                return Ok(());
            }
            if !changed {
                return Err("recursive inline layout");
            }
        }
    }
}
impl Registry {
    /// Reflect declarations in registry order. The IDs retain their module identity.
    pub fn declarations(&self) -> impl Iterator<Item = Type> + '_ {
        (0..self.types.len()).map(|i| self.id(i))
    }
}

// Slot type numbers are local to this registry. External type handles keep
// their owner and are validated before crossing into the register file.
impl Registry {
    pub const BUILTINS: [Type; 15] = [
        Type::I64,
        Type::F64,
        Type::Bool,
        Type::Type,
        Type::Str,
        Type::Bytes,
        Type::Atom,
        Type::I8,
        Type::I16,
        Type::I32,
        Type::U8,
        Type::U16,
        Type::U32,
        Type::U64,
        Type::F32,
    ];
    pub fn encode_type(t: Type) -> u16 {
        match t {
            Type::Named(id) => Self::BUILTINS.len() as u16 + id.index as u16,
            _ => Self::BUILTINS.iter().position(|x| *x == t).unwrap() as u16,
        }
    }
    pub fn decode_type(&self, raw: u64) -> Option<Type> {
        let n = usize::try_from(raw).ok()?;
        if let Some(&t) = Self::BUILTINS.get(n) {
            return Some(t);
        }
        let i = n - Self::BUILTINS.len();
        (i < self.types.len()).then(|| self.id(i))
    }
}

impl VerifiedModule {
    /// Remove whole functions, fixing function indices and public exports.
    /// The selection must be closed under calls, spawns and closure dispatch.
    pub fn retain_functions(self, mut keep: impl FnMut(&str) -> bool) -> Result<Self, VerifyError> {
        let (mut types, functions) = self.into_ir();
        let mut indices = vec![None; functions.len()];
        let mut kept = Vec::new();
        for (old, f) in functions.into_vec().into_iter().enumerate() {
            if keep(&f.name) {
                indices[old] = Some(kept.len());
                kept.push(f);
            } else {
                types.exports.remove(f.name.as_ref());
            }
        }
        let remap = |index: &mut usize, span| {
            *index = indices[*index].ok_or(VerifyError {
                message: "removed referenced function",
                span,
            })?;
            Ok::<_, VerifyError>(())
        };
        for d in &mut types.types {
            if let Kind::Closure {
                dispatch: Some(id), ..
            } = &mut d.kind
            {
                remap(id, Span::default())?;
            }
        }
        for f in &mut kept {
            for i in &mut f.code {
                if let Op::Call(_, id, _) | Op::Spawn(id, _) | Op::Fork(_, id, _) = &mut i.op {
                    remap(id, i.span)?;
                }
            }
        }
        verify_with(types, kept.into())
    }
}
