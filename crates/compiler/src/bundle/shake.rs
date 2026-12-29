//! Source-level reachability is deliberately wider than the optimized IR:
//! re-compiling the bundle still needs folded calls, defaults and validators.
use super::*;
use crate::{inspect, parse::project::SourceItem};
use bumpalo::Bump;

struct File<'a> {
    src: &'a str,
    items: Vec<SourceItem<'a>>,
    keep: Vec<bool>,
    aliases: BTreeMap<&'a str, (usize, &'a str)>,
    selected: BTreeMap<&'a str, (usize, &'a str)>,
}

impl File<'_> {
    fn render(&self) -> String {
        let mut result = String::new();
        let mut pos = 0;
        for (item, keep) in self.items.iter().zip(&self.keep) {
            if !keep {
                result.push_str(&self.src[pos..item.span.start]);
                pos = item.span.end;
            }
        }
        result.push_str(&self.src[pos..]);
        result
    }
}

type Location<'a> = (&'a str, &'a str, usize);

#[derive(Default)]
struct Plan<'a> {
    files: BTreeMap<(&'a str, &'a str), File<'a>>,
    functions: BTreeMap<(&'a str, &'a str), Location<'a>>,
    queue: Vec<Location<'a>>,
}

impl<'a> Plan<'a> {
    fn add(
        &mut self,
        items: Vec<SourceItem<'a>>,
        entry: &str,
        (package, filename): (&'a str, &'a str),
        src: &'a str,
        imports: Option<&'a BTreeMap<String, String>>,
        report: &inspect::Report,
    ) -> Result<()> {
        let mut aliases = BTreeMap::new();
        let mut selected = BTreeMap::new();
        for (id, item) in items.iter().enumerate() {
            let location = (package, filename, id);
            if let Some((spec, bindings)) = &item.import {
                let target = imports
                    .and_then(|map| map.get(spec))
                    .ok_or_else(|| error("missing bundled import"))?;
                for binding in bindings {
                    let names = if binding.member.is_some() {
                        &mut selected
                    } else {
                        &mut aliases
                    };
                    names.insert(binding.local, (id, target.as_str()));
                }
            } else if let Some(name) = item.function {
                self.functions.insert((package, name), location);
                let live = if item.host {
                    report.host_functions.reachable.contains(name)
                } else if package == entry {
                    report.reachable.contains(name)
                } else {
                    report
                        .reachable
                        .contains(format!("pkg${package}::{name}").as_str())
                };
                if live {
                    self.queue.push(location);
                }
            } else {
                // Preserve type layout, impl blocks and module-level initializers.
                self.queue.push(location);
            }
        }
        self.files.insert(
            (package, filename),
            File {
                src,
                keep: vec![false; items.len()],
                items,
                aliases,
                selected,
            },
        );
        Ok(())
    }

    fn mark(&mut self) {
        while let Some((pkg, path, id)) = self.queue.pop() {
            let file = self.files.get_mut(&(pkg, path)).unwrap();
            if std::mem::replace(&mut file.keep[id], true) {
                continue;
            }
            let words = &file.items[id].words;
            for (i, &word) in words.iter().enumerate() {
                if let Some(&(import, target)) = file.aliases.get(word)
                    && words.get(i + 1) == Some(&"::")
                    && let Some(&name) = words.get(i + 2)
                {
                    file.keep[import] = true;
                    if let Some(&loc) = self.functions.get(&(target, name)) {
                        self.queue.push(loc);
                    }
                } else if let Some(&(import, target)) = file.selected.get(word) {
                    // The entire selection must resolve when the bundle is recompiled.
                    if !std::mem::replace(&mut file.keep[import], true)
                        && let Some((_, bindings)) = &file.items[import].import
                    {
                        for binding in bindings {
                            if let Some(member) = binding.member
                                && let Some(&loc) = self.functions.get(&(target, member.text))
                            {
                                self.queue.push(loc);
                            }
                        }
                    }
                } else if let Some(&loc) = self.functions.get(&(pkg, word)) {
                    self.queue.push(loc);
                }
            }
        }
    }
}

impl Bundle {
    /// Remove unreachable top-level functions, host declarations and package
    /// imports. Empty entries select main and all public functions.
    pub fn tree_shake(&self, project: &mut Project, entries: &[&str]) -> Result<Self> {
        let module = self.compile(project, false)?;
        self.shake_checked(project, &module, entries)
    }

    pub(super) fn shake_checked(
        &self,
        project: &mut Project,
        module: &VerifiedModule,
        entries: &[&str],
    ) -> Result<Self> {
        let report = inspect::analyze(module, entries)?;
        if report.entries.is_empty() {
            return Err(crate::diag(
                "E410",
                "tree shaking requires an entry",
                Span::default(),
            ));
        }
        let arena = Bump::new();
        let mut plan = Plan::default();
        let content = match &self.0.content {
            Content::File(src) => {
                plan.add(
                    project.source_items(src, &arena, false)?,
                    "",
                    ("", ""),
                    src,
                    None,
                    &report,
                )?;
                plan.mark();
                Content::File(plan.files[&("", "")].render())
            }
            Content::Project { entry, packages } => {
                for (pkg, p) in packages {
                    for (name, src) in &p.files {
                        plan.add(
                            project.source_items(src, &arena, true)?,
                            entry,
                            (pkg, name),
                            src,
                            Some(&p.imports),
                            &report,
                        )?;
                    }
                }
                plan.mark();
                let mut kept = BTreeMap::new();
                let mut work = vec![entry];
                while let Some(pkg) = work.pop() {
                    if kept.contains_key(pkg) {
                        continue;
                    }
                    let mut output = Package::default();
                    let input = &packages[pkg];
                    for name in input.files.keys() {
                        let file = &plan.files[&(pkg.as_str(), name.as_str())];
                        for (item, keep) in file.items.iter().zip(&file.keep) {
                            if *keep && let Some((specifier, _)) = &item.import {
                                let target = &input.imports[specifier];
                                work.push(target);
                                output.imports.insert(specifier.clone(), target.clone());
                            }
                        }
                        output.files.insert(name.clone(), file.render());
                    }
                    kept.insert(pkg.clone(), output);
                }
                Content::Project {
                    entry: entry.clone(),
                    packages: kept,
                }
            }
        };
        let shaken = Self(Archive {
            version: 1,
            content,
        });
        let check = shaken.compile(project, false)?;
        for name in report.entries {
            if check.function(name).is_none() {
                return Err(error(format!("missing entry after tree shaking: {name}")));
            }
        }
        Ok(shaken)
    }
}
