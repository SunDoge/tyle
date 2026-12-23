//! Reuse checked bodies as a unit per canonical package, across all its files.
//! Global effects, optimizations and verification always run on the new IR.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IncrementalStats {
    /// Function bodies checked or reused, grouped by package.
    pub checked: usize,
    pub reused: usize,
}

fn tokens(ts: &[Token], base: Option<usize>) -> Vec<u8> {
    // Normalized tokens include qualified names and compiler attributes.
    // Preserve relative locations for traps and editor symbol positions.
    let mut key = Vec::with_capacity(
        ts.len()
            .saturating_mul(if base.is_some() { 28 } else { 12 }),
    );
    for t in ts {
        // Length prefixes preserve token boundaries even in string literals.
        key.extend_from_slice(&t.text.len().to_le_bytes());
        key.extend_from_slice(t.text.as_bytes());
        key.push(
            (t.public as u8)
                | ((t.validates as u8) << 1)
                | ((t.type_parameter as u8) << 2)
                | ((t.protected as u8) << 3)
                | ((t.attribute.is_some() as u8) << 4)
                | ((t.local_only as u8) << 5),
        );
        if let Some(attr) = t.attribute {
            key = postcard::to_extend(&attr, key).expect("infallible attribute encoding");
        }
        if let Some(b) = base {
            key.extend_from_slice(&t.span.start.wrapping_sub(b).to_le_bytes());
            key.extend_from_slice(&t.span.end.wrapping_sub(b).to_le_bytes());
        }
    }
    key
}
pub(crate) struct Key {
    header: Vec<u8>,
    source: Vec<u8>,
    pub(super) extent: Span,
}
impl Key {
    pub(crate) fn new(ts: &[Token], split: usize) -> Self {
        let extent = Span {
            start: ts[0].span.start,
            end: ts.last().unwrap().span.end,
        };
        Self {
            header: if ts[0].public {
                tokens(&ts[..split], None)
            } else {
                Vec::new()
            },
            source: tokens(ts, Some(extent.start)),
            extent,
        }
    }
}

#[derive(Default)]
pub(crate) struct Session {
    inputs: Vec<Input>,
    files: Vec<(usize, usize)>,
    pub(crate) stats: IncrementalStats,
    schema: Vec<u8>,
    saved: Vec<Package>,
}

#[derive(Default)]
struct Input {
    name: String,
    imports: BTreeSet<usize>,
    source: Vec<u8>,
    header: Vec<u8>,
    count: usize,
}
#[derive(Default)]
struct Package {
    input: Input,
    records: Vec<(usize, Record)>,
}

struct Record {
    work: usize,
    extent: Span,
    ir: FunctionSnapshot,
    effects: Effects,
    locals: Option<Locals>,
}

pub(super) struct Pass<'a> {
    session: &'a mut Session,
    owners: Vec<usize>,
    hits: Vec<Option<Hit>>,
    work: usize,
}
type Hit = (usize, Function, Effects, Option<Locals>);

impl Session {
    pub(crate) fn begin(&mut self) {
        self.inputs.clear();
        self.files.clear();
        self.stats = Default::default();
    }

    pub(crate) fn add_package(&mut self, name: &str) -> usize {
        let id = self.inputs.len();
        self.inputs.push(Input {
            name: name.to_owned(),
            ..Default::default()
        });
        id
    }

    pub(crate) fn add_import(&mut self, owner: usize, dependency: usize) {
        self.inputs[owner].imports.insert(dependency);
    }

    pub(crate) fn add_file(&mut self, owner: usize, start: usize, path: &str, bytes: &[u8]) {
        // Loading imports can interleave files from different packages.
        self.files.push((start, owner));
        let source = &mut self.inputs[owner].source;
        for part in [path.as_bytes(), bytes] {
            source.extend_from_slice(&part.len().to_le_bytes());
            source.extend_from_slice(part);
        }
    }

    pub(super) fn prepare(
        &mut self,
        decls: &[Decl],
        types: &Registry,
        g: &generic::Generics,
    ) -> Option<Pass<'_>> {
        self.stats.checked += decls.len();
        // Further specialization rounds can introduce generated functions
        // with no unique owning file. Check those rounds in full.
        if self.inputs.is_empty() {
            return None;
        }
        let mut inputs = std::mem::take(&mut self.inputs);
        let context = tokens(g.context.as_ref()?, None);
        let schema = postcard::to_allocvec(&(
            inputs.iter().map(|input| &input.name).collect::<Vec<_>>(),
            types.layout_key()?,
            // #[validate(...)] is detached from the struct token stream
            // during expansion. A different validator changes emitted calls.
            types
                .validators()
                .map(|(ty, (name, _))| (ty, name))
                .collect::<Vec<_>>(),
            context,
            &g.lengths,
            &g.reserved,
            &g.signatures,
            g.locals.is_some(),
            decls.iter().map(|f| f.name.text).collect::<Vec<_>>(),
        ))
        .ok()?;

        if schema != self.schema {
            self.schema = schema;
            self.saved.clear();
        }
        self.saved.resize_with(inputs.len(), Package::default);
        let mut owners = Vec::with_capacity(decls.len());
        for (id, d) in decls.iter().enumerate() {
            let key = d.cache_key.as_ref()?;
            let pos = self
                .files
                .partition_point(|&(start, _)| start <= key.extent.start)
                .checked_sub(1)?;
            let owner = self.files[pos].1;
            owners.push(owner);
            let input = &mut inputs[owner];
            input.count += 1;
            // A graph edit can change qualified names even with identical bytes.
            for (dst, data) in [
                (&mut input.source, &key.source),
                (&mut input.header, &key.header),
            ] {
                if data.is_empty() {
                    continue;
                }
                dst.extend_from_slice(&id.to_le_bytes());
                dst.extend_from_slice(&data.len().to_le_bytes());
                dst.extend_from_slice(data);
            }
        }
        let changed: BTreeSet<_> = self
            .saved
            .iter()
            .zip(&inputs)
            .enumerate()
            .filter_map(|(i, (package, input))| (package.input.header != input.header).then_some(i))
            .collect();
        let mut hits: Vec<_> = (0..decls.len()).map(|_| None).collect();
        for (package, input) in self.saved.iter_mut().zip(inputs) {
            if package.input.source == input.source
                && package.input.imports == input.imports
                && package.records.len() == input.count
                && input.imports.is_disjoint(&changed)
            {
                let restored = package
                    .records
                    .iter()
                    .map(|(id, r)| {
                        let new = decls[*id].cache_key.as_ref()?.extent;
                        let (f, e, l) = r.restore(types, new)?;
                        Some((*id, (r.work, f, e, l)))
                    })
                    .collect::<Option<Vec<_>>>();
                if let Some(records) = restored {
                    for (id, hit) in records {
                        hits[id] = Some(hit);
                    }
                    continue;
                }
            }
            *package = Package {
                input,
                ..Default::default()
            };
        }
        Some(Pass {
            session: self,
            owners,
            hits,
            work: 0,
        })
    }
}

impl Pass<'_> {
    pub(super) fn lookup(
        &mut self,
        i: usize,
        g: &generic::Generics,
        work: &mut usize,
    ) -> Option<(Function, Effects)> {
        self.work = *work;
        let (cost, f, e, locals) = self.hits[i].take()?;
        *work = work.checked_sub(cost)?;
        if let Some(index) = locals {
            index.merge(g)
        }
        self.session.stats.checked -= 1;
        self.session.stats.reused += 1;
        Some((f, e))
    }
    pub(super) fn record(
        &mut self,
        (i, extent): (usize, Span),
        f: &Function,
        e: &Effects,
        locals: Option<&Locals>,
        remaining: usize,
    ) {
        let Some(ir) = FunctionSnapshot::capture(f) else {
            return;
        };
        let package = &mut self.session.saved[self.owners[i]];
        package.records.push((
            i,
            Record {
                work: self.work - remaining,
                extent,
                ir,
                effects: e.clone(),
                locals: locals.cloned(),
            },
        ));
    }
}

// Inlined defaults, templates and generated sites can point outside the
// declaration. Recheck such bodies rather than guessing where an old span
// moved after an edit.
impl Record {
    fn restore(&self, types: &Registry, new: Span) -> Option<(Function, Effects, Option<Locals>)> {
        let shift = |n: usize| {
            new.start
                .checked_add(n.checked_sub(self.extent.start)?)
                .filter(|&p| p <= new.end)
        };
        let span = |s: Span| {
            Some(Span {
                start: shift(s.start)?,
                end: shift(s.end)?,
            })
        };
        let mut f = self.ir.restore(types)?;
        for inst in &mut f.code {
            inst.span = span(inst.span)?;
            if let Op::Select(cases, _) = &mut inst.op {
                for c in cases {
                    c.span = span(c.span)?;
                }
            }
        }
        let mut effects = self.effects.clone();
        for s in effects.direct.iter_mut().chain(&mut effects.forbidden) {
            *s = span(*s)?;
        }
        for (_, s, _) in &mut effects.calls {
            *s = span(*s)?;
        }
        let mut locals = None;
        if let Some(index) = &self.locals {
            let mut next = Locals::default();
            for (&k, &v) in &index.positions {
                let v = match v {
                    Some((s, t)) => Some((
                        span(s)?,
                        types.decode_type(Registry::encode_type(t).into())?,
                    )),
                    None => None,
                };
                next.positions.insert(shift(k)?, v);
            }
            for (&k, (s, name)) in &index.bindings {
                next.bindings.insert(shift(k)?, (span(*s)?, name.clone()));
            }
            for &k in &index.used {
                next.used.insert(shift(k)?);
            }
            for (&k, &s) in &index.unreachable {
                next.unreachable.insert(shift(k)?, span(s)?);
            }
            locals = Some(next);
        }
        Some((f, effects, locals))
    }
}
impl Locals {
    pub(super) fn merge(self, g: &generic::Generics) {
        let mut out = g.locals.as_ref().unwrap().borrow_mut();
        for (k, v) in self.positions {
            out.positions
                .entry(k)
                .and_modify(|old| {
                    if *old != v {
                        *old = None
                    }
                })
                .or_insert(v);
        }
        out.bindings.extend(self.bindings);
        out.used.extend(self.used);
        out.unreachable.extend(self.unreachable);
    }
}
