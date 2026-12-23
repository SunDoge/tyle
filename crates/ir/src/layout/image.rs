//! Versioned build artifacts for a matching VM. Only logical instructions
//! cross the boundary; runtime handles, layouts and dispatch caches never do.
use super::*;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

const MAGIC: &[u8] = b"TYLE\x02";
const LIMIT: usize = 16 << 20;

#[derive(Debug, snafu::Snafu)]
pub enum ImageError {
    #[snafu(display("Invalid or incompatible Tyle bytecode"))]
    InvalidImage,
    #[snafu(transparent)]
    Verification { source: VerifyError },
}

// Named types are relative to a module, never to the compiler's process.
// Postcard does not pass a context to nested Deserialize implementations.
thread_local! { static OWNER: Cell<u32> = const { Cell::new(0) }; }
impl Serialize for Id {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.index.serialize(s)
    }
}
impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let owner = OWNER.get();
        if owner == 0 {
            return Err(serde::de::Error::custom("missing registry"));
        }
        Ok(Self {
            owner,
            index: u32::deserialize(d)?,
        })
    }
}

#[derive(Deserialize)]
struct Image {
    module: String,
    version: u32,
    types: Vec<(String, Kind)>,
    exports: BTreeSet<String>,
    validators: BTreeMap<Type, (String, Span)>,
    json: BTreeMap<(Type, usize), JsonField>,
    methods: Vec<(Type, MethodInfo)>,
    functions: Box<[Function]>,
}

impl VerifiedModule {
    /// Emit portable register bytecode before target-specific dispatch lowering.
    pub fn to_bytecode(&self) -> Result<Vec<u8>, ImageError> {
        let r = self.registry();
        let types: Vec<_> = r.types.iter().map(|d| (&d.name, &d.kind)).collect();

        let methods: Vec<_> = r
            .methods
            .iter()
            .flat_map(|(&ty, items)| items.values().map(move |info| (ty, info.as_ref())))
            .collect();
        let bytes = postcard::to_extend(
            &(
                &r.module,
                r.version,
                types,
                &r.exports,
                &r.validators,
                &r.json,
                methods,
                self.functions(),
            ),
            MAGIC.to_vec(),
        )
        .map_err(|_| ImageError::InvalidImage)?;
        if bytes.len() > LIMIT {
            return Err(ImageError::InvalidImage);
        }
        Ok(bytes)
    }

    /// Load a trusted build artifact. Rebuild the registry with a fresh owner
    /// and run the normal verifier before exposing any executable code.
    pub fn from_bytecode(bytes: &[u8]) -> Result<Self, ImageError> {
        let invalid = || ImageError::InvalidImage;
        if bytes.len() > LIMIT {
            return Err(invalid());
        }
        let data = bytes.strip_prefix(MAGIC).ok_or_else(invalid)?;
        let mut r = Registry::default();
        let (image, rest): (Image, _) = r
            .with_owner(|| postcard::take_from_bytes(data))
            .map_err(|_| invalid())?;
        if !rest.is_empty() {
            return Err(invalid());
        }
        r.module = image.module;
        r.version = image.version;
        for (name, kind) in image.types {
            let ty = r.declare(&name).map_err(|_| invalid())?;
            r.define(ty, kind).map_err(|_| invalid())?;
        }
        for name in image.exports {
            r.expose(&name).map_err(|_| invalid())?;
        }
        for (ty, info) in image.methods {
            r.add_method(ty, info).map_err(|_| invalid())?;
        }
        r.validators = image.validators;
        r.json = image.json;
        Ok(verify_with(r, image.functions)?)
    }
}

impl Registry {
    fn with_owner<T>(&self, f: impl FnOnce() -> T) -> T {
        OWNER.with(|owner| {
            struct Restore<'a>(&'a Cell<u32>, u32);
            impl Drop for Restore<'_> {
                fn drop(&mut self) {
                    self.0.set(self.1);
                }
            }
            let _restore = Restore(owner, owner.replace(self.owner));
            f()
        })
    }

    /// Ordered type definitions without process-local registry IDs. Only
    /// identical layouts can share lowered instructions across revisions.
    pub fn layout_key(&self) -> Option<Vec<u8>> {
        let definitions: Vec<_> = self.types.iter().map(|d| (&d.name, &d.kind)).collect();
        postcard::to_allocvec(&definitions).ok()
    }
}

/// An unverified IR snapshot. Named types require rebinding to a registry
/// with the same ordered layout before the next full verification.
pub struct FunctionSnapshot(Vec<u8>);
impl FunctionSnapshot {
    pub fn capture(function: &Function) -> Option<Self> {
        postcard::to_allocvec(function).ok().map(Self)
    }
    pub fn restore(&self, registry: &Registry) -> Option<Function> {
        registry.with_owner(|| postcard::from_bytes(&self.0).ok())
    }
}
