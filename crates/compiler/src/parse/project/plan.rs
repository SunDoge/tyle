//! Independent compilation for packages whose exports can be represented by
//! signatures, constants and layouts. Qualification and access checks stay
//! shared with the whole-project path.
use super::*;

type Group<'a> = Vec<Token<'a>>;

#[derive(Default)]
pub struct PackageUnit<'a> {
    dependencies: BTreeSet<String>,
    body: Vec<Group<'a>>,
    imports: Vec<Group<'a>>,
    files: Vec<(usize, usize)>,
}

pub struct PackagePlan<'a> {
    pub packages: BTreeMap<String, PackageUnit<'a>>,
    project: &'a Project,
    access: Access<'a>,
    reserved: BTreeSet<String>,
    entry: &'a str,
}

impl PackageUnit<'_> {
    pub fn dependencies(&self) -> &BTreeSet<String> {
        &self.dependencies
    }

    /// Per-package locations remain stable when a dependency changes length.
    pub fn offset(&self, global: usize) -> usize {
        self.files
            .partition_point(|(start, _)| *start <= global)
            .checked_sub(1)
            .map_or(0, |i| {
                let (start, local) = self.files[i];
                local + global - start
            })
    }

    /// Canonical input for a compiler-versioned cache. Dependency declaration
    /// spans are intentionally excluded. They cannot affect the caller's code.
    pub fn cache_input(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (local, groups) in [(true, &self.body), (false, &self.imports)] {
            out.extend(groups.len().to_le_bytes());
            for group in groups {
                out.extend(group.len().to_le_bytes());
                for t in group {
                    out.extend(t.text.len().to_le_bytes());
                    out.extend(t.text.as_bytes());
                    out.extend([t.public as u8, t.protected as u8, t.local_only as u8]);
                    if local {
                        out.extend(self.offset(t.span.start).to_le_bytes());
                        out.extend(self.offset(t.span.end).to_le_bytes());
                    }
                }
            }
        }
        out
    }

    pub fn exported_functions(&self) -> impl Iterator<Item = &str> {
        self.body
            .iter()
            .filter(|g| g[0].public && g[0].text == "fn")
            .map(|g| g[1].text)
    }

    pub fn external_functions(&self) -> impl Iterator<Item = &str> {
        self.imports
            .iter()
            .filter(|g| g[0].text == "import")
            .map(|g| g[2].text)
    }
}

impl<'a> PackagePlan<'a> {
    /// None requests whole-project lowering, for example when a generic
    /// implementation must be specialized in a different package.
    pub fn load(
        project: &'a mut Project,
        arena: &'a Bump,
        entry: &'a str,
        loader: &mut dyn Loader,
    ) -> Result<Option<Self>> {
        project.reset();
        let mut graph = Graph {
            extensions: None,
            target: project.target,
            arena,
            units: vec![],
            loaded: BTreeSet::new(),
            visiting: BTreeSet::new(),
            tokens: 0,
            entry,
        };
        graph.load(project, loader, entry, Span::default())?;
        let mut packages = BTreeMap::<String, PackageUnit>::new();
        for u in &graph.units {
            let package = packages.entry(u.package.clone()).or_default();
            package
                .dependencies
                .extend(u.aliases.values().map(|import| import.target.to_owned()));
        }
        let mut sizes = BTreeMap::<&str, usize>::new();
        for file in &project.files {
            let size = sizes.entry(&file.package).or_default();
            packages
                .get_mut(&file.package)
                .unwrap()
                .files
                .push((file.start, *size));
            *size += file.bytes.len() + 1;
        }
        let Qualified {
            all,
            access,
            reserved,
            ..
        } = graph.qualify(project, entry, None)?;
        let mut surfaces = BTreeMap::new();
        for g in all {
            let owner = &project
                .file(g[0].span)
                .ok_or_else(|| syntax(g[0].span))?
                .package;
            if !matches!(g[0].text, "fn" | "struct" | "enum" | "const")
                || g[2].text == "<"
                || g.iter().any(|t| {
                    !matches!(t.attribute, None | Some(Attribute::TypePosition))
                        || t.assertion.is_some()
                        || matches!(t.text, "type" | "#" | "Type")
                })
            {
                return Ok(None);
            }
            // All named layouts (even private nested fields) are needed by
            // value. Functions are imported only if the package references them.
            let surface = if g[0].text == "fn" {
                if !g[0].public {
                    None
                } else {
                    let end = expand::body_start(&g).ok_or_else(|| syntax(g[0].span))?;
                    let mut sig = vec![Token::new("import", g[0].span)];
                    // Parameter mutability is local to the implementation.
                    sig.extend(g[..end].iter().enumerate().filter_map(|(i, t)| {
                        (t.text != "mut" || i > 0 && g[i - 1].text == "&").then_some(*t)
                    }));
                    sig.push(Token::new(";", g[end].span));
                    Some(sig)
                }
            } else {
                Some(g.clone())
            };
            if let Some(surface) = surface {
                surfaces.insert(g[1].text, (owner, surface));
            }
            packages.get_mut(owner).unwrap().body.push(g);
        }
        // Follow qualified references through exported types and constants
        // rather than copying the whole transitive dependency graph.
        let mut remaining = MAX_TOKENS * 8;
        for (id, unit) in &mut packages {
            let mut pending = unit
                .body
                .iter()
                .flatten()
                .map(|t| t.text)
                .collect::<Vec<_>>();
            let mut used = BTreeSet::new();
            while let Some(name) = pending.pop() {
                if name.starts_with("pkg$")
                    && let Some((owner, sig)) = surfaces.get(name)
                    && *owner != id
                    && used.insert(name)
                {
                    remaining = remaining
                        .checked_sub(sig.len())
                        .ok_or_else(|| limit(sig[0].span))?;
                    pending.extend(sig.iter().map(|t| t.text));
                }
            }
            unit.imports = used
                .into_iter()
                .map(|name| surfaces[name].1.clone())
                .collect();
        }
        Ok(Some(Self {
            packages,
            project,
            access,
            reserved,
            entry,
        }))
    }

    pub fn locate(&self, span: Span) -> Option<(&str, &[u8], Span)> {
        self.project.locate(span)
    }

    pub fn compile(&self, id: &str) -> Result<VerifiedModule> {
        let unit = self
            .packages
            .get(id)
            .ok_or_else(|| error(Span::default(), "unknown package"))?;
        let arena = Bump::new();
        let groups = unit.imports.iter().chain(&unit.body).cloned().collect();
        let reserved = if id == self.entry {
            self.reserved.clone()
        } else {
            BTreeSet::new()
        };
        let mut types = Registry::new(id, 1);
        for name in unit.exported_functions() {
            types.expose(name).map_err(|_| limit(Span::default()))?;
        }
        let checked = expand::expand_groups(
            groups,
            types,
            &arena,
            Token::new("", Span::default()),
            false,
            reserved,
            Default::default(),
        )?;
        self.access.check(self.project, &checked)?;
        crate::finish(checked, false).map(|(m, _)| m)
    }
}
