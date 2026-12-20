use super::*;
use Trap::SignatureMismatch as Bad;

/// Owned or borrowed argument encoding. References passed into a VM are copied.
pub trait Tyle: Sized {
    fn name() -> String;
    /// Compare with the name returned by `name`, without requiring an allocation.
    fn matches_name(name: &str) -> bool {
        Self::name() == name
    }
    #[doc(hidden)]
    fn dependencies(_types: &mut Declarations) {}
    fn declaration() -> String {
        String::new()
    }
    /// Declare this type for use across module boundaries.
    fn public_declaration() -> String {
        let declaration = Self::declaration();
        if declaration.is_empty() {
            declaration
        } else {
            format!("pub {declaration}")
        }
    }
    fn ty(types: &Registry) -> Result<Type, Trap> {
        types.lookup(&Self::name()).ok_or(Bad)
    }
    fn write(self, module: &Module, heap: &mut Heap) -> Result<Value, Trap>;
}
pub trait Read<'a>: Tyle {
    fn read(input: Input<'a>) -> Result<Self, Trap>;

    /// Decode input whose Rust schema was already matched to the VM type.
    /// The default keeps custom readers on their existing validation path.
    fn read_checked(input: CheckedInput<'a, Self>) -> Result<Self, Trap> {
        Self::read(input.into_input())
    }
}

/// A value whose VM type has been matched to the schema of `T`.
pub struct CheckedInput<'a, T> {
    input: Input<'a>,
    schema: std::marker::PhantomData<fn(T) -> T>,
}
impl<'a, T> CheckedInput<'a, T> {
    pub fn into_input(self) -> Input<'a> {
        self.input
    }
}

/// Inline fields live in their parent's flattened payload. References and
/// array elements are individual Values, including boxed aggregate elements.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    module: &'a Module,
    heap: &'a Heap<'a>,
    ty: Type,
    value: Option<Value>,
    inline: &'a [Value],
}
impl<'a> Input<'a> {
    pub fn new(module: &'a Module, heap: &'a Heap<'a>, value: Value) -> Self {
        Self {
            module,
            heap,
            ty: value.ty(),
            value: Some(value),
            inline: &[],
        }
    }
    pub fn expect<T: Tyle>(self) -> Result<(), Trap> {
        if T::ty(self.module.registry())? != self.ty {
            return Err(Bad);
        }
        Ok(())
    }
    pub fn check<T: Tyle>(self) -> Result<CheckedInput<'a, T>, Trap> {
        self.expect::<T>()?;
        Ok(CheckedInput {
            input: self,
            schema: std::marker::PhantomData,
        })
    }

    fn scalar(self) -> Result<Value, Trap> {
        self.value.ok_or(Bad)
    }
    fn slots(self) -> Result<&'a [Value], Trap> {
        if let Some(v) = self.value {
            self.heap.values(v)
        } else {
            Ok(self.inline)
        }
    }
    pub(crate) fn array_inputs<T: Tyle>(
        self,
    ) -> Result<impl ExactSizeIterator<Item = Result<CheckedInput<'a, T>, Trap>>, Trap> {
        let registry = self.module.registry();
        let descriptor = registry.descriptor(self.ty).ok_or(Bad)?;
        let Kind::Array(element) = descriptor.kind else {
            return Err(Bad);
        };
        if !Vec::<T>::matches_name(&descriptor.name) || element != T::ty(registry)? {
            return Err(Bad);
        }
        Ok(self.slots()?.iter().map(move |&value| {
            if value.ty() != element {
                return Err(Bad);
            }
            Ok(CheckedInput {
                input: Self::new(self.module, self.heap, value),
                schema: std::marker::PhantomData,
            })
        }))
    }
    fn tagged_slots(self) -> Result<(usize, &'a [Value]), Trap> {
        let Some((&Value::I64(tag), fields)) = self.slots()?.split_first() else {
            return Err(Bad);
        };
        Ok((usize::try_from(tag).map_err(|_| Bad)?, fields))
    }
    pub fn tag(self) -> Result<usize, Trap> {
        Ok(self.tagged_slots()?.0)
    }
    #[doc(hidden)]
    pub fn fields(self) -> Result<Fields<'a>, Trap> {
        let (tag, slots) = self.tagged_slots()?;
        let variant = self
            .module
            .registry()
            .variant(self.ty, tag)
            .ok_or(Trap::InvalidVariant)?;
        Ok(Fields {
            parent: self,
            tag,
            fields: variant.fields.iter(),
            slots,
        })
    }
    fn split_field(self, ty: Type, slots: &'a [Value]) -> Result<(Self, &'a [Value]), Trap> {
        let types = self.module.registry();
        if types.inline(ty) {
            let (inline, tail) = slots.split_at_checked(types.width(ty)).ok_or(Bad)?;
            Ok((
                Self {
                    ty,
                    inline,
                    value: None,
                    ..self
                },
                tail,
            ))
        } else {
            let (&value, tail) = slots.split_first().ok_or(Bad)?;
            Ok((Self::new(self.module, self.heap, value), tail))
        }
    }
    pub fn field<T: Read<'a>>(self, index: usize) -> Result<T, Trap> {
        let types = self.module.registry();
        let (offset, ty) = types.field(self.ty, self.tag()?, index).ok_or(Bad)?;
        let slots = self.slots()?.get(offset..).ok_or(Bad)?;
        let (child, _) = self.split_field(ty, slots)?;
        T::read(child)
    }
}
// Derived readers consume fields in declaration order, so each field's
// width is resolved once and the parent payload is looked up only once.
#[doc(hidden)]
pub struct Fields<'a> {
    parent: Input<'a>,
    tag: usize,
    fields: std::slice::Iter<'a, (String, Type)>,
    slots: &'a [Value],
}
impl<'a> Fields<'a> {
    pub fn tag(&self) -> usize {
        self.tag
    }

    pub fn read<T: Read<'a>>(&mut self) -> Result<T, Trap> {
        let &(_, ty) = self.fields.next().ok_or(Bad)?;
        let (child, tail) = self.parent.split_field(ty, self.slots)?;
        self.slots = tail;
        T::read(child)
    }
}

macro_rules! builtin_type {
    ($v:ident) => {
        fn name() -> String {
            Type::$v.name().into()
        }
        fn matches_name(name: &str) -> bool {
            Type::$v.name() == name
        }
        fn ty(_: &Registry) -> Result<Type, Trap> {
            Ok(Type::$v)
        }
    };
}

macro_rules! scalar{
    ($($t:ty:$v:ident),*)=>{$(
        impl Tyle for $t {
            builtin_type!($v);
            fn write(self,_:&Module,_:&mut Heap)->Result<Value,Trap>{Ok(Value::$v(self))}
        }
        impl Read<'_> for $t{
            fn read(input:Input)->Result<Self,Trap>{
                match input.scalar()?{ Value::$v(v)=>Ok(v), _=>Err(Bad) }
            }
        }
    )*}
}
scalar!(i8:I8,i16:I16,i32:I32,i64:I64,u8:U8,u16:U16,u32:U32,u64:U64,f32:F32,f64:F64,bool:Bool);
// The VM stores pointer-sized aliases in the corresponding fixed-width registers.
macro_rules! pointer_integer {
    ($t:ty, $repr:ty) => {
        impl Tyle for $t {
            fn name() -> String {
                <$repr>::name()
            }
            fn ty(r: &Registry) -> Result<Type, Trap> {
                <$repr>::ty(r)
            }
            fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
                (self as $repr).write(m, h)
            }
        }
        impl Read<'_> for $t {
            fn read(input: Input) -> Result<Self, Trap> {
                Ok(<$repr>::read(input)? as Self)
            }
        }
    };
}
#[cfg(target_pointer_width = "64")]
pointer_integer!(usize, u64);
#[cfg(target_pointer_width = "64")]
pointer_integer!(isize, i64);
#[cfg(target_pointer_width = "32")]
pointer_integer!(usize, u32);
#[cfg(target_pointer_width = "32")]
pointer_integer!(isize, i32);
macro_rules! buffer {
    ($t:ty,$v:ident,$write:ident,$read:ident) => {
        impl Tyle for &$t {
            builtin_type!($v);
            fn write(self, _: &Module, h: &mut Heap) -> Result<Value, Trap> {
                h.$write(self)
            }
        }
        impl<'a> Read<'a> for &'a $t {
            fn read(i: Input<'a>) -> Result<Self, Trap> {
                i.expect::<Self>()?;
                let buffer = i.heap.$read(i.scalar()?)?;
                if BORROWED_OUTPUT.get() {
                    CopyBudget::charge(buffer.len())?;
                }
                Ok(buffer)
            }
        }
    };
}
buffer!(str, Str, text, as_str);
buffer!([u8], Bytes, bytes, as_bytes);
impl Tyle for String {
    builtin_type!(Str);
    fn write(self, _: &Module, h: &mut Heap) -> Result<Value, Trap> {
        h.text(&self)
    }
}
impl Read<'_> for String {
    fn read(i: Input) -> Result<Self, Trap> {
        i.expect::<&str>()?;
        let text = i.heap.as_str(i.scalar()?)?;
        let _copy = CopyBudget::charge(text.len())?;
        let mut out = String::new();
        out.try_reserve_exact(text.len())
            .map_err(|_| Trap::OutOfMemory)?;
        out.push_str(text);
        Ok(out)
    }
}
macro_rules! generic_type {
    ($name:literal, $t:ident) => {
        fn dependencies(types: &mut Declarations) {
            types.add::<$t>();
        }
        fn name() -> String {
            format!(concat!($name, "<{}>"), $t::name())
        }
    };
}

impl<T: Tyle, const N: usize> Tyle for [T; N] {
    fn dependencies(types: &mut Declarations) {
        types.add::<T>();
    }
    fn name() -> String {
        format!("Array<{},{N}>", T::name())
    }
    fn ty(r: &Registry) -> Result<Type, Trap> {
        let t = r.lookup(&Self::name()).ok_or(Bad)?;
        if r.fixed_array(t) != Some((T::ty(r)?, N)) {
            return Err(Bad);
        }
        Ok(t)
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        let ty = Self::ty(m.registry())?;
        let mut fields = Vec::new();
        fields.try_reserve_exact(N).map_err(|_| Trap::OutOfMemory)?;
        for item in self {
            fields.push(item.write(m, h)?);
        }
        h.pack(m.registry(), ty, 0, &fields)
    }
}
impl<'a, T: Read<'a>, const N: usize> Read<'a> for [T; N] {
    fn read(i: Input<'a>) -> Result<Self, Trap> {
        i.expect::<Self>()?;
        let mut fields = i.fields()?;
        let _copy = CopyBudget::charge(size_of::<Self>())?;
        let mut out = Vec::new();
        out.try_reserve_exact(N).map_err(|_| Trap::OutOfMemory)?;
        for _ in 0..N {
            out.push(fields.read::<T>()?);
        }
        out.try_into().map_err(|_| Bad)
    }
}
impl<T: Tyle> Tyle for Vec<T> {
    generic_type!("Vec", T);
    fn matches_name(name: &str) -> bool {
        name.strip_prefix("Vec<")
            .and_then(|name| name.strip_suffix('>'))
            .is_some_and(T::matches_name)
    }
    fn ty(r: &Registry) -> Result<Type, Trap> {
        let t = r.lookup(&Self::name()).ok_or(Bad)?;
        let element = T::ty(r)?;
        if !matches!(r.descriptor(t).map(|d|&d.kind),Some(Kind::Array(e)) if *e==element) {
            return Err(Bad);
        }
        Ok(t)
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        let ty = Self::ty(m.registry())?;
        let values = self
            .into_iter()
            .map(|item| item.write(m, h))
            .collect::<Result<Vec<_>, _>>()?;
        h.array(m.registry(), ty, &values)
    }
}
impl<'a, T: Read<'a>> Read<'a> for Vec<T> {
    fn read(i: Input<'a>) -> Result<Self, Trap> {
        let slots = i.array_inputs::<T>()?;
        let bytes = slots
            .len()
            .checked_mul(size_of::<T>().max(1))
            .ok_or(Trap::HeapLimit)?;
        let _copy = CopyBudget::charge(bytes)?;
        let mut out = Vec::new();
        out.try_reserve_exact(slots.len())
            .map_err(|_| Trap::OutOfMemory)?;
        for value in slots {
            out.push(T::read_checked(value?)?);
        }
        Ok(out)
    }
}
impl<T: Tyle> Tyle for Option<T> {
    generic_type!("Option", T);
    fn ty(r: &Registry) -> Result<Type, Trap> {
        let t = r.lookup(&Self::name()).ok_or(Bad)?;
        if r.option_element(t) != Some(T::ty(r)?) {
            return Err(Bad);
        }
        Ok(t)
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        let ty = Self::ty(m.registry())?;
        match self {
            Some(v) => {
                let x = v.write(m, h)?;
                h.pack(m.registry(), ty, 0, &[x])
            }
            None => h.pack(m.registry(), ty, 1, &[]),
        }
    }
}
impl<'a, T: Read<'a>> Read<'a> for Option<T> {
    fn read(i: Input<'a>) -> Result<Self, Trap> {
        i.expect::<Self>()?;
        match i.tag()? {
            0 => Ok(Some(i.field(0)?)),
            1 => Ok(None),
            _ => Err(Bad),
        }
    }
}
impl<T: Tyle, E: Tyle> Tyle for Result<T, E> {
    fn dependencies(types: &mut Declarations) {
        types.add::<T>();
        types.add::<E>();
    }
    fn name() -> String {
        format!("Result<{},{}>", T::name(), E::name())
    }
    fn ty(r: &Registry) -> Result<Type, Trap> {
        let t = r.lookup(&Self::name()).ok_or(Bad)?;
        let [a, b] = r.descriptor(t).ok_or(Bad)?.variants() else {
            return Err(Bad);
        };
        if a.name != "Ok"
            || b.name != "Err"
            || a.fields.len() != 1
            || b.fields.len() != 1
            || a.fields[0].1 != T::ty(r)?
            || b.fields[0].1 != E::ty(r)?
        {
            return Err(Bad);
        }
        Ok(t)
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        let ty = Self::ty(m.registry())?;
        let (tag, v) = match self {
            Ok(x) => (0, x.write(m, h)?),
            Err(e) => (1, e.write(m, h)?),
        };
        h.pack(m.registry(), ty, tag, &[v])
    }
}
impl<'a, T: Read<'a>, E: Read<'a>> Read<'a> for Result<T, E> {
    fn read(i: Input<'a>) -> Result<Self, Trap> {
        i.expect::<Self>()?;
        match i.tag()? {
            0 => Ok(Ok(i.field(0)?)),
            1 => Ok(Err(i.field(0)?)),
            _ => Err(Bad),
        }
    }
}
/// Host types declared with `#[derive(Tyle)] #[tyle(opaque)]`.
/// Ordinary records use value conversion and cannot be passed as Arc handles.
///
/// ```compile_fail
/// use std::sync::Arc;
/// use tyle::Tyle;
/// #[derive(Tyle)]
/// struct Record { n: i64 }
/// fn argument<T: Tyle>() {}
/// argument::<Arc<Record>>();
/// ```
///
/// The object itself and its borrowed form cannot cross the high-level boundary.
///
/// ```compile_fail
/// use tyle::Tyle;
/// #[derive(Tyle)]
/// #[tyle(opaque)]
/// struct Window;
/// fn argument<T: Tyle>() {}
/// argument::<Window>();
/// ```
///
/// ```compile_fail
/// use tyle::Tyle;
/// #[derive(Tyle)]
/// #[tyle(opaque)]
/// struct Window;
/// fn argument<T: Tyle>() {}
/// argument::<&Window>();
/// ```
pub trait Opaque: Send + Sync + 'static {
    const NAME: &'static str;
}

impl<T: Opaque> Tyle for Arc<T> {
    fn name() -> String {
        T::NAME.into()
    }
    fn declaration() -> String {
        format!("opaque {};", T::NAME)
    }
    fn ty(r: &Registry) -> Result<Type, Trap> {
        Ok(vm::HostPtr::<T>::bind(r, T::NAME)?.ty())
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        vm::HostPtr::bind(m.registry(), T::NAME)?.share(h, self)
    }
}
impl<T: Opaque> Read<'_> for Arc<T> {
    fn read(i: Input) -> Result<Self, Trap> {
        vm::HostPtr::bind(i.module.registry(), T::NAME)?.shared(i.heap, i.scalar()?)
    }
}
impl<A: Arguments, R: Tyle> Tyle for Callback<A, R> {
    builtin_type!(Str);
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        if !Arc::ptr_eq(&self.module.0, &m.0) {
            return Err(Trap::InvalidHandle);
        }
        h.text(m.signature(self.id).ok_or(Trap::UnknownFunction)?.0)
    }
}
impl<A: Arguments, R: Tyle> Read<'_> for Callback<A, R> {
    fn read(i: Input) -> Result<Self, Trap> {
        i.module.function(<&str>::read(i)?)
    }
}

impl Tyle for () {
    fn name() -> String {
        "void".into()
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        h.pack(m.registry(), Self::ty(m.registry())?, 0, &[])
    }
}
impl Read<'_> for () {
    fn read(i: Input) -> Result<Self, Trap> {
        i.expect::<Self>()
    }
}

// A Rust schema can recurse through Vec, and a shared sub-schema can be
// repeated exponentially. Bound both before traversing any script data.
thread_local! {
    static SCHEMA: std::cell::RefCell<(Vec<std::any::TypeId>,usize)> = const {
        std::cell::RefCell::new((Vec::new(),0))
    };
}
struct CheckedSchemas {
    registry: usize,
    types: std::collections::HashMap<std::any::TypeId, Type>,
}

thread_local! {
    static CHECKED_SCHEMAS: std::cell::RefCell<Option<CheckedSchemas>> = const {
        std::cell::RefCell::new(None)
    };
}

// A conversion borrows the verified registry for the cache's entire lifetime.
// Nested conversions restore the previous cache before returning.
pub(crate) struct SchemaCacheScope<'a> {
    previous: Option<CheckedSchemas>,
    registry: PhantomData<&'a Registry>,
}

impl<'a> SchemaCacheScope<'a> {
    pub(crate) fn new(types: &'a Registry) -> Self {
        let previous = CHECKED_SCHEMAS.replace(Some(CheckedSchemas {
            registry: std::ptr::from_ref(types) as usize,
            types: Default::default(),
        }));
        Self {
            previous,
            registry: PhantomData,
        }
    }
}

impl Drop for SchemaCacheScope<'_> {
    fn drop(&mut self) {
        CHECKED_SCHEMAS.replace(self.previous.take());
    }
}

#[doc(hidden)]
pub struct SchemaGuard(std::marker::PhantomData<*const ()>);
impl SchemaGuard {
    /// Validate a derived schema, reusing a successful match in the active
    /// conversion of this verified registry.
    pub fn check<T: 'static, Site: 'static>(
        types: &Registry,
        validate: impl FnOnce() -> Result<Type, Trap>,
    ) -> Result<Type, Trap> {
        let registry = std::ptr::from_ref(types) as usize;
        let schema = std::any::TypeId::of::<Site>();
        if let Some(ty) = CHECKED_SCHEMAS.with_borrow(|cache| {
            cache
                .as_ref()
                .filter(|cached| cached.registry == registry)?
                .types
                .get(&schema)
                .copied()
        }) {
            return Ok(ty);
        }
        let _guard = Self::enter::<T>()?;
        let ty = validate()?;
        CHECKED_SCHEMAS.with_borrow_mut(|cache| {
            if let Some(cached) = cache.as_mut()
                && cached.registry == registry
                && cached.types.len() < 128
            {
                cached.types.insert(schema, ty);
            }
        });
        Ok(ty)
    }

    pub fn enter<T: 'static>() -> Result<Self, Trap> {
        SCHEMA.with_borrow_mut(|(stack, work)| {
            let id = std::any::TypeId::of::<T>();
            if stack.len() >= 32 || stack.contains(&id) || *work >= 4096 {
                return Err(Bad);
            }
            stack.push(id);
            *work += 1;
            Ok(Self(PhantomData))
        })
    }
}
impl Drop for SchemaGuard {
    fn drop(&mut self) {
        SCHEMA.with_borrow_mut(|(stack, work)| {
            stack.pop();
            if stack.is_empty() {
                *work = 0;
            }
        })
    }
}

// A small VM array can reference the same large payload many times. Bound
// expansion into owned Rust buffers across all nested reads of one vector.
pub const MAX_COPY_BYTES: usize = 16 << 20;
thread_local! {
    static COPY_LEFT: std::cell::Cell<Option<usize>> = const {std::cell::Cell::new(None)};
}
thread_local! {
    static BORROWED_OUTPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(crate) struct BorrowedOutput(bool);
impl BorrowedOutput {
    pub(crate) fn charge_borrowed_buffers() -> Self {
        Self(BORROWED_OUTPUT.replace(true))
    }
}
impl Drop for BorrowedOutput {
    fn drop(&mut self) {
        BORROWED_OUTPUT.set(self.0);
    }
}
pub(crate) struct CopyBudget(bool);
impl CopyBudget {
    pub(crate) fn charge(bytes: usize) -> Result<Self, Trap> {
        Self::charge_with_limit(bytes, MAX_COPY_BYTES)
    }
    pub(crate) fn charge_with_limit(bytes: usize, limit: usize) -> Result<Self, Trap> {
        let left = COPY_LEFT.get();
        let remaining = left
            .unwrap_or(limit)
            .checked_sub(bytes)
            .ok_or(Trap::HeapLimit)?;
        COPY_LEFT.set(Some(remaining));
        Ok(Self(left.is_none()))
    }
}
impl Drop for CopyBudget {
    fn drop(&mut self) {
        if self.0 {
            COPY_LEFT.set(None);
        }
    }
}

/// An escaping script closure. Use vm.persist(closure) to keep captures alive across collections.
pub struct Closure<A, R> {
    entry: Callback<A, R>,
    value: Value,
}
impl<A, R> vm::RootValue for Closure<A, R> {
    fn root_value(&self) -> Value {
        self.value
    }
}
impl<A, R> Clone for Closure<A, R> {
    fn clone(&self) -> Self {
        Self {
            entry: self.entry.clone(),
            value: self.value,
        }
    }
}
impl<A: Arguments, R: Tyle> Tyle for Closure<A, R> {
    fn dependencies(types: &mut Declarations) {
        A::collect_types(types);
        types.add::<R>();
    }
    fn name() -> String {
        format!("fn({})->{}", A::names().join(","), R::name())
    }
    fn ty(types: &Registry) -> Result<Type, Trap> {
        let t = types.lookup(&Self::name()).ok_or(Bad)?;
        let Some(Kind::Closure { inputs, result, .. }) = types.descriptor(t).map(|d| &d.kind)
        else {
            return Err(Bad);
        };
        A::check(types, inputs)?;
        if *result != R::ty(types)? {
            return Err(Bad);
        }
        Ok(t)
    }
    fn write(self, m: &Module, h: &mut Heap) -> Result<Value, Trap> {
        if !Arc::ptr_eq(&self.entry.module.0, &m.0) {
            return Err(Trap::InvalidHandle);
        }
        h.validate(m.registry(), self.value)?;
        Ok(self.value)
    }
}
impl<A: Arguments, R: Tyle> Read<'_> for Closure<A, R> {
    fn read(i: Input) -> Result<Self, Trap> {
        i.expect::<Self>()?;
        let value = i.scalar()?;
        let types = i.module.registry();
        i.heap.validate(types, value)?;
        let Some(Kind::Closure {
            dispatch: Some(id), ..
        }) = types.descriptor(i.ty).map(|d| &d.kind)
        else {
            return Err(Bad);
        };
        Ok(Self {
            entry: Callback {
                module: i.module.clone(),
                id: *id,
                marker: PhantomData,
            },
            value,
        })
    }
}
impl<A: Arguments, R: Tyle> Closure<A, R> {
    pub fn root(&self) -> Value {
        self.value
    }
    fn prepare(&self, vm: &mut Vm, args: A) -> Result<([Value; 16], usize), Failure> {
        vm.runtime
            .heap
            .validate(self.entry.module.registry(), self.value)
            .map_err(failure)?;
        let args = self.entry.prepare(vm, args)?;
        let args = args.as_ref();
        if args.len() > 15 {
            return Err(failure(Bad));
        }
        let mut values = [self.value; 16];
        values[1..1 + args.len()].copy_from_slice(args);
        Ok((values, 1 + args.len()))
    }
    pub fn call<'h>(&'h self, vm: &'h mut Vm, args: A, fuel: u64) -> Result<R, Failure>
    where
        R: Read<'h>,
    {
        let (values, len) = self.prepare(vm, args)?;
        let v = vm.call_index(self.entry.id, &values[..len], fuel)?;
        R::read(Input::new(&self.entry.module, &vm.runtime.heap, v)).map_err(failure)
    }
    pub async fn call_async<'h>(
        &'h self,
        vm: &'h mut Vm<'_, '_>,
        args: A,
        fuel: u64,
    ) -> Result<R, Failure>
    where
        R: Read<'h>,
    {
        let (values, len) = self.prepare(vm, args)?;
        let v = vm
            .task_index(self.entry.id, &values[..len], fuel)
            .drive()
            .await?;
        R::read(Input::new(&self.entry.module, &vm.runtime.heap, v)).map_err(failure)
    }
}
