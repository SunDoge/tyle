//! Opt-in, trusted compiler extensions for concrete functions and structs.
//! Extensions borrow checked syntax and verified code, never mutable IR.
use super::*;
pub use crate::parse::{Annotation, Expr, Expression, Infix, Statement, Stmt, Token};
use std::{any::Any, collections::BTreeMap};

pub struct FunctionView<'a> {
    pub name: &'a str,
    pub span: Span,
    pub params: &'a [(Token<'a>, Annotation)],
    /// Indices of locally mutable parameters. The call ABI is by value.
    pub mutable_params: &'a [usize],
    /// Checked default expressions keyed by zero-based parameter index.
    pub defaults: &'a BTreeMap<usize, Expr<'a>>,
    pub result: Annotation,
    pub body: &'a [Stmt<'a>],
    pub module: &'a tyle_ir::VerifiedModule,
}

/// Checked methods use their source names and include the receiver at index zero.
pub struct StructView<'a> {
    pub name: &'a str,
    pub span: Span,
    pub ty: Type,
    pub methods: Vec<FunctionView<'a>>,
    pub module: &'a VerifiedIr,
}
enum Item<'a> {
    Function(FunctionView<'a>),
    Struct(StructView<'a>),
}

pub trait Extension: 'static {
    const ATTRIBUTE: &'static str;
    type Artifact: 'static;
    fn extract(&self, function: FunctionView<'_>) -> Result<Self::Artifact> {
        Err(diag(
            "E109",
            "extension does not support functions",
            function.span,
        ))
    }
    fn extract_struct(&self, item: StructView<'_>) -> Result<Self::Artifact> {
        Err(diag(
            "E109",
            "extension requires a concrete function",
            item.span,
        ))
    }
}

type Extractor = dyn Fn(Item<'_>) -> Result<Box<dyn Any>>;

/// Registrations belong to one compiler. Ordinary compile calls never see them.
#[derive(Default)]
pub struct Compiler {
    functions: BTreeMap<String, u16>,
    ids: BTreeMap<&'static str, u16>,
    extensions: Vec<Box<Extractor>>,
}

#[derive(Default)]
pub struct Artifacts(BTreeMap<String, Box<dyn Any>>);
struct Output<E: Extension>(E::Artifact);
impl Artifacts {
    pub fn get<E: Extension>(&self, name: &str) -> Option<&E::Artifact> {
        self.0
            .get(name)?
            .downcast_ref::<Output<E>>()
            .map(|output| &output.0)
    }
    pub fn take<E: Extension>(&mut self, name: &str) -> Option<E::Artifact> {
        self.get::<E>(name)?;
        self.0
            .remove(name)?
            .downcast::<Output<E>>()
            .ok()
            .map(|output| output.0)
    }
}

impl Compiler {
    /// Inspect a concrete entry point without requiring an attribute in user code.
    pub fn register_function<E: Extension>(&mut self, name: &str, extension: E) -> Result<()> {
        if !is_identifier(name) || self.functions.contains_key(name) {
            return Err(diag(
                "E270",
                "invalid or duplicate extension target",
                Span::default(),
            ));
        }
        let id = u16::try_from(self.extensions.len()).map_err(|_| limit(Span::default()))?;
        self.functions.insert(name.to_owned(), id);
        self.extensions.push(Box::new(move |view| {
            let Item::Function(f) = view else {
                unreachable!()
            };
            Ok(Box::new(Output::<E>(extension.extract(f)?)))
        }));
        Ok(())
    }
    pub fn register<E: Extension>(&mut self, extension: E) -> Result<()> {
        let name = E::ATTRIBUTE;
        if name.is_empty()
            || name.as_bytes()[0].is_ascii_digit()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || matches!(
                name,
                "derive"
                    | "state"
                    | "pure"
                    | "test"
                    | "noescape"
                    | "trailing"
                    | "no_suspend"
                    | "sendable"
                    | "suspend"
                    | "validate"
                    | "implements"
                    | "json"
            )
            || self.ids.contains_key(name)
        {
            return Err(diag(
                "E270",
                "invalid, reserved or duplicate extension attribute",
                Span::default(),
            ));
        }
        let id = u16::try_from(self.extensions.len()).map_err(|_| limit(Span::default()))?;
        self.ids.insert(name, id);
        self.extensions.push(Box::new(move |view| {
            Ok(Box::new(Output::<E>(match view {
                Item::Function(f) => extension.extract(f)?,
                Item::Struct(t) => extension.extract_struct(t)?,
            })))
        }));
        Ok(())
    }

    pub(crate) fn id(&self, name: &str) -> Option<u16> {
        self.ids.get(name).copied()
    }

    pub fn compile(&self, source: impl AsRef<[u8]>) -> Result<(VerifiedModule, Artifacts)> {
        self.compile_ir(source)
            .map(|(ir, artifacts)| (VerifiedModule::from_ir(ir), artifacts))
    }

    /// Run extensions on a package graph, retaining file offsets in the project.
    pub fn compile_project(
        &self,
        project: &mut Project,
        entry: &str,
        loader: &mut dyn Loader,
    ) -> Result<(VerifiedModule, Artifacts)> {
        let arena = bumpalo::Bump::new();
        let extensions = (!self.ids.is_empty()).then_some(self);
        let checked = project.check_project(entry, loader, None, &arena, extensions)?;
        let (ir, artifacts) = self.extract(checked)?;
        Ok((project.lower_verified(ir), artifacts))
    }
    pub fn compile_vfs(
        &self,
        fs: &dyn vfs::Vfs,
        entry: &str,
    ) -> Result<(VerifiedModule, Artifacts)> {
        self.compile_project(
            &mut Project::default(),
            "local",
            &mut vfs::VfsLoader::new(fs, entry),
        )
    }

    /// Run registered extensions against verified IR without building VM dispatch.
    pub fn compile_ir(&self, source: impl AsRef<[u8]>) -> Result<(VerifiedIr, Artifacts)> {
        let arena = bumpalo::Bump::new();
        let checked = parse::module(
            source_text(source.as_ref())?,
            &arena,
            Registry::default(),
            Target::HOST,
            Some(self),
        )?;
        self.extract(checked)
    }

    /// Reuse ordinary helpers, always run extensions against fresh checked syntax.
    #[cfg(feature = "incremental")]
    pub fn compile_in(
        &self,
        project: &mut Project,
        source: impl AsRef<[u8]>,
    ) -> Result<(VerifiedModule, Artifacts)> {
        let arena = bumpalo::Bump::new();
        let checked =
            project.check_file(source.as_ref(), &arena, Registry::default(), Some(self))?;
        let (ir, artifacts) = self.extract(checked)?;
        Ok((project.lower_verified(ir), artifacts))
    }

    fn extract(&self, mut checked: parse::Checked) -> Result<(VerifiedIr, Artifacts)> {
        let mut artifacts = Artifacts::default();
        let structs = std::mem::take(&mut checked.struct_extensions);
        let (module, _) = finish_with(checked, false, |functions, module| {
            let mut methods = BTreeMap::<_, Vec<_>>::new();
            for f in functions {
                let key = f
                    .extension
                    .or_else(|| self.functions.get(f.name.text).copied());
                if key.is_none() && structs.is_empty() {
                    continue;
                }
                let mut view = FunctionView {
                    name: f.name.text,
                    span: f.name.span,
                    params: &f.params,
                    mutable_params: &f.mutable_params,
                    defaults: &f.defaults,
                    result: f.result,
                    body: &f.body,
                    module,
                };
                if let Some(key) = key {
                    if f.callback.is_some() || f.imported {
                        return Err(diag(
                            "E109",
                            "extension requires a concrete function",
                            f.name.span,
                        ));
                    }
                    let artifact = self.extensions[usize::from(key)](Item::Function(view))?;
                    artifacts.0.insert(f.name.text.to_owned(), artifact);
                } else if let Some((owner, name)) = f.name.text.split_once('$')
                    && !f.imported
                    && f.callback.is_none()
                {
                    view.name = name;
                    methods.entry(owner).or_default().push(view);
                }
            }
            for (key, name) in structs {
                let ty = module
                    .registry()
                    .lookup(name.text)
                    .ok_or_else(|| diag("E109", "missing extension type", name.span))?;
                let view = StructView {
                    name: name.text,
                    span: name.span,
                    ty,
                    methods: methods.remove(name.text).unwrap_or_default(),
                    module,
                };
                let artifact = self.extensions[usize::from(key)](Item::Struct(view))?;
                artifacts.0.insert(name.text.to_owned(), artifact);
            }
            Ok(())
        })?;
        Ok((module, artifacts))
    }
}
