//! Portable source bundles. Replay uses only recorded resolutions and UTF-8
//! sources. No filesystem lookup, native code or serialized VM state.
mod shake;
use super::{Diagnostic, Loader, MAX_BYTES, Project, Result, Sources, Span, VerifiedModule};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Checked source envelope. Compilation still parses and verifies all imported code.
pub struct Bundle(Archive);

pub const MAX_BUNDLE_BYTES: usize = 8 * MAX_BYTES;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    version: u32,
    content: Content,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Content {
    File(String),
    Project {
        entry: String,
        packages: BTreeMap<String, Package>,
    },
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    files: BTreeMap<String, String>,
    imports: BTreeMap<String, String>,
}

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: "E420",
        message: message.into().into(),
        span: Span::default(),
    }
}
fn filename(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.contains(['/', '\\', ':'])
        && !path.chars().any(char::is_control)
        && !matches!(path, "." | "..")
}

struct Recording<'a> {
    loader: &'a mut dyn Loader,
    packages: BTreeMap<String, Package>,
}
impl Loader for Recording<'_> {
    fn load(&mut self, id: &str) -> std::result::Result<Sources, String> {
        let sources = self.loader.load(id)?;
        let mut package = Package::default();
        for (path, bytes) in &sources {
            let name = path.rsplit(['/', '\\']).next().unwrap_or("");
            if !filename(name) {
                return Err("invalid bundle filename".into());
            }
            let src = std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8")?;
            if package.files.insert(name.into(), src.into()).is_some() {
                return Err("duplicate bundle filename".into());
            }
        }
        self.packages.insert(id.into(), package);
        Ok(sources)
    }
    fn resolve(&mut self, from: &str, spec: &str) -> std::result::Result<String, String> {
        let target = self.loader.resolve(from, spec)?;
        let pkg = self
            .packages
            .get_mut(from)
            .ok_or("unknown importing package")?;
        if let Some(old) = pkg.imports.insert(spec.into(), target.clone())
            && old != target
        {
            return Err("inconsistent import resolution".into());
        }
        Ok(target)
    }
}

struct Replay<'a>(&'a BTreeMap<String, Package>);
impl Loader for Replay<'_> {
    fn load(&mut self, id: &str) -> std::result::Result<Sources, String> {
        let pkg = self.0.get(id).ok_or("missing bundled package")?;
        Ok(pkg
            .files
            .iter()
            .map(|(name, src)| {
                (
                    format!("{}/{name}", id.trim_end_matches('/')),
                    src.as_bytes().to_vec(),
                )
            })
            .collect())
    }
    fn resolve(&mut self, from: &str, spec: &str) -> std::result::Result<String, String> {
        self.0
            .get(from)
            .and_then(|p| p.imports.get(spec))
            .cloned()
            .ok_or_else(|| format!("missing bundled import {spec}"))
    }
}

impl Bundle {
    /// Type-check without requiring main. Only packages visited by the compiler are recorded.
    pub fn project(project: &mut Project, entry: &str, loader: &mut dyn Loader) -> Result<Self> {
        Self::project_with_entries(project, entry, loader, None)
    }
    /// Pass Some(roots) to shake the checked source before packaging.
    pub fn project_with_entries(
        project: &mut Project,
        entry: &str,
        loader: &mut dyn Loader,
        roots: Option<&[&str]>,
    ) -> Result<Self> {
        let mut recording = Recording {
            loader,
            packages: BTreeMap::new(),
        };
        let module = project.compile(entry, &mut recording, false)?;
        let bundle = Self(Archive {
            version: 1,
            content: Content::Project {
                entry: entry.into(),
                packages: recording.packages,
            },
        });
        bundle.finish(project, module, roots)
    }
    pub fn file(project: &mut Project, bytes: &[u8]) -> Result<Self> {
        Self::file_with_entries(project, bytes, None)
    }
    /// As for projects, Some(&[]) selects main and public functions.
    pub fn file_with_entries(
        project: &mut Project,
        bytes: &[u8],
        roots: Option<&[&str]>,
    ) -> Result<Self> {
        let module = project.compile_file(bytes, false)?;
        let bundle = Self(Archive {
            version: 1,
            content: Content::File(super::source_text(bytes)?.into()),
        });
        bundle.finish(project, module, roots)
    }
    fn finish(
        self,
        project: &mut Project,
        module: VerifiedModule,
        roots: Option<&[&str]>,
    ) -> Result<Self> {
        match roots {
            Some(entries) => self.shake_checked(project, &module, entries),
            None => Ok(self),
        }
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(&self.0).map_err(|e| error(e.to_string()))?;
        if bytes.len() > MAX_BUNDLE_BYTES {
            return Err(error("bundle too large"));
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BUNDLE_BYTES {
            return Err(error("bundle too large"));
        }
        let bundle: Archive = serde_json::from_slice(bytes)
            .map_err(|e| error(format!("invalid source bundle: {e}")))?;
        if bundle.version != 1 {
            return Err(error("unsupported bundle version"));
        }
        if let Content::Project { packages, .. } = &bundle.content {
            let mut remaining = 1024usize;
            if packages.len() > 128 {
                return Err(error("too many bundled packages"));
            }
            for pkg in packages.values() {
                remaining = remaining
                    .checked_sub(pkg.files.len())
                    .ok_or_else(|| error("too many bundled files"))?;
                if pkg.files.keys().any(|n| !filename(n)) {
                    return Err(error("invalid bundled filename"));
                }
            }
        }
        Ok(Self(bundle))
    }
    pub fn compile(&self, project: &mut Project, require_main: bool) -> Result<VerifiedModule> {
        match &self.0.content {
            Content::File(src) => project.compile_file(src.as_bytes(), require_main),
            Content::Project { entry, packages } => {
                project.compile(entry, &mut Replay(packages), require_main)
            }
        }
    }
    pub fn single_source(&self) -> Option<&str> {
        match &self.0.content {
            Content::File(src) => Some(src),
            _ => None,
        }
    }
}
