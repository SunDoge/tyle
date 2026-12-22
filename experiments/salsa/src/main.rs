//! Benchmark independent entry projects sharing one small Tyle library.
//! All checks run Tyle's compiler. The fine-grained engines only cache diagnostics.
use std::{hint::black_box, sync::Arc, time::Instant};
use tyle_compiler::{Loader, Project, Sources};
type Text = Arc<str>;
type Error = (&'static str, String, String, usize, usize);
type Outcome = Option<Error>;
const LIB: &str = "pub fn seed(x:i64)->i64{x+1}";
const BODY: &str = "pub fn seed(x:i64)->i64{x+2}";
const API: &str = "pub fn seed(x:i64, y:i64=0)->i64{x+y}";
const BAD_API: &str = "pub fn seed(x:bool)->i64{1}";
const BAD_BODY: &str = "pub fn seed(x:i64)->i64{true}";

struct Files<'a> {
    root: &'a str,
    lib: &'a str,
}
impl Loader for Files<'_> {
    fn resolve(&mut self, _: &str, s: &str) -> Result<String, String> {
        Ok(s.into())
    }
    fn load(&mut self, id: &str) -> Result<Sources, String> {
        let s = match id {
            "app" => self.root,
            "lib" => self.lib,
            _ => panic!(),
        };
        Ok(vec![(format!("{id}.tyl"), s.as_bytes().to_vec())])
    }
}
fn project() -> Project {
    let mut p = Project::with_syntax_cache();
    p.enable_index();
    p
}
fn check(p: &mut Project, root: &str, lib: &str, entry: &str) -> Outcome {
    p.compile(entry, &mut Files { root, lib }, false)
        .err()
        .map(|e| {
            let (file, _, s) = p.locate(e.span).unwrap();
            (
                e.code,
                e.message.into_owned(),
                file.to_owned(),
                s.start,
                s.end,
            )
        })
}
// Fixture contract: one exported function with a primitive signature and
// i64 return. Preserve parameters and defaults. Always check the real body too.
fn surface(lib: &str) -> Text {
    let brace = tyle_compiler::source_spans(lib)
        .unwrap()
        .into_iter()
        .find(|s| &lib[s.start..s.end] == "{")
        .unwrap()
        .start;
    format!("{}{{0}}", &lib[..brace]).into()
}
fn inputs(count: usize, width: usize) -> Vec<Text> {
    use std::fmt::Write;
    (0..count / width)
        .map(|i| {
            let mut s = String::from("import \"lib\";fn main()->i64{lib::seed(1)}\n");
            for j in 1..width {
                writeln!(s, "pub fn item{i}_{j}(x:i64)->i64{{x+{j}}}").unwrap();
            }
            s.into()
        })
        .collect()
}
trait Engine {
    fn change(&mut self, lib: bool, text: Text);
    fn diagnostics(&mut self) -> Vec<Outcome>;
}

struct Current {
    roots: Vec<Text>,
    lib: Text,
    project: Project,
}
impl Engine for Current {
    fn change(&mut self, lib: bool, text: Text) {
        if lib {
            self.lib = text
        } else {
            self.roots[0] = text
        }
    }
    fn diagnostics(&mut self) -> Vec<Outcome> {
        self.roots
            .iter()
            .map(|s| check(&mut self.project, s, &self.lib, "app"))
            .collect()
    }
}
struct Manual {
    roots: Vec<Text>,
    lib: Text,
    api: Text,
    error: Outcome,
    cache: Vec<Option<Outcome>>,
    dirty: bool,
}
impl Engine for Manual {
    fn change(&mut self, lib: bool, text: Text) {
        if lib {
            self.lib = text;
            self.dirty = true;
        } else {
            self.roots[0] = text;
            self.cache[0] = None;
        }
    }
    fn diagnostics(&mut self) -> Vec<Outcome> {
        if self.dirty {
            self.error = check(&mut project(), "", &self.lib, "lib");
            if self.error.is_none() {
                let new = surface(&self.lib);
                if new != self.api {
                    self.cache.fill(None);
                    self.api = new;
                }
            }
            self.dirty = false;
        }
        if self.error.is_some() {
            return vec![self.error.clone(); self.roots.len()];
        }
        self.roots
            .iter()
            .zip(&mut self.cache)
            .map(|(s, c)| {
                c.get_or_insert_with(|| check(&mut project(), s, &self.api, "app"))
                    .clone()
            })
            .collect()
    }
}

#[cfg(feature = "incremental")]
mod incremental {
    use super::*;
    use salsa::{Database, DatabaseImpl, Setter};
    #[salsa::input]
    struct Source {
        #[returns(ref)]
        text: Text,
    }

    #[salsa::tracked]
    fn api(db: &dyn Database, lib: Source) -> Result<Text, Error> {
        let text = lib.text(db);
        if let Some(e) = check(&mut project(), "", text, "lib") {
            return Err(e);
        }
        Ok(surface(text))
    }
    #[salsa::tracked]
    fn entry(db: &dyn Database, root: Source, lib: Source, fine: bool) -> Outcome {
        let dep = if fine {
            match api(db, lib).clone() {
                Ok(s) => s,
                Err(e) => return Some(e),
            }
        } else {
            lib.text(db).clone()
        };
        check(&mut project(), root.text(db), &dep, "app")
    }
    // The generated files have one independent definition per line.
    // Only the first line imports lib. Do not use this splitter on general Tyle.
    #[salsa::input]
    struct Parts {
        #[returns(ref)]
        lines: Vec<Source>,
    }
    #[salsa::tracked]
    fn independent(db: &dyn Database, line: Source) -> Outcome {
        check(&mut project(), line.text(db), "", "app")
    }
    #[salsa::tracked]
    fn combined(db: &dyn Database, parts: Parts, lib: Source) -> Outcome {
        let (first, rest) = parts.lines(db).split_first().unwrap();
        if let Some(error) = entry(db, *first, lib, true) {
            return Some(error.clone());
        }
        let mut offset = first.text(db).len();
        for &line in rest {
            if let Some((code, message, path, start, end)) = independent(db, line) {
                return Some((
                    code,
                    message.clone(),
                    path.clone(),
                    start + offset,
                    end + offset,
                ));
            }
            offset += line.text(db).len();
        }
        None
    }
    pub struct Cached {
        db: DatabaseImpl,
        roots: Vec<Source>,
        split: Vec<Parts>,
        lib: Source,
        fine: bool,
    }
    impl Cached {
        pub fn new(roots: Vec<Text>, mode: &str) -> Self {
            let db = DatabaseImpl::default();
            let lib = Source::new(&db, Text::from(LIB));
            let mut split = vec![];
            let mut whole = vec![];
            for root in roots {
                if mode == "split" {
                    let lines = root
                        .split_inclusive('\n')
                        .map(|s| Source::new(&db, Text::from(s)))
                        .collect::<Vec<_>>();
                    split.push(Parts::new(&db, lines));
                } else {
                    whole.push(Source::new(&db, root));
                }
            }
            Self {
                db,
                lib,
                roots: whole,
                split,
                fine: mode == "fine",
            }
        }
    }
    impl Engine for Cached {
        fn change(&mut self, lib: bool, text: Text) {
            if !lib && !self.split.is_empty() {
                let lines = self.split[0].lines(&self.db);
                let changed: Vec<_> = lines
                    .iter()
                    .copied()
                    .zip(text.split_inclusive('\n'))
                    .filter(|(line, s)| line.text(&self.db).as_ref() != *s)
                    .collect();
                for (line, s) in changed {
                    line.set_text(&mut self.db).to(s.into());
                }
                return;
            }
            let file = if lib { self.lib } else { self.roots[0] };
            file.set_text(&mut self.db).to(text);
        }
        fn diagnostics(&mut self) -> Vec<Outcome> {
            if !self.split.is_empty() {
                return self
                    .split
                    .iter()
                    .map(|&p| combined(&self.db, p, self.lib).clone())
                    .collect();
            }
            self.roots
                .iter()
                .map(|&r| entry(&self.db, r, self.lib, self.fine).clone())
                .collect()
        }
    }
}
fn engine(mode: &str, roots: Vec<Text>) -> Box<dyn Engine> {
    match mode {
        "current" => Box::new(Current {
            roots,
            lib: LIB.into(),
            project: project(),
        }),
        "manual" => Box::new(Manual {
            cache: vec![None; roots.len()],
            roots,
            lib: LIB.into(),
            api: "".into(),
            error: None,
            dirty: true,
        }),
        #[cfg(feature = "incremental")]
        "coarse" | "fine" | "split" => Box::new(incremental::Cached::new(roots, mode)),
        _ => panic!("unknown mode {mode}"),
    }
}
fn validate(mode: &str, roots: &[Text]) {
    let mut baseline = engine("current", roots.to_vec());
    let mut candidate = engine(mode, roots.to_vec());
    let bad: Text = roots[0].replace("seed(1)", "seed(true)").into();
    for (lib, text, errors) in [
        (true, BODY.into(), 0),
        (true, API.into(), 0),
        (true, BAD_API.into(), roots.len()),
        (true, BAD_BODY.into(), roots.len()),
        (true, LIB.into(), 0),
        (false, bad, 1),
        (false, roots[0].replacen("x+1}", "true}", 1).into(), 1),
        (false, roots[0].clone(), 0),
    ] {
        baseline.change(lib, text.clone());
        candidate.change(lib, text);
        let expected = baseline.diagnostics();
        assert_eq!(expected.iter().flatten().count(), errors, "{expected:?}");
        assert_eq!(candidate.diagnostics(), expected, "{mode}");
        assert_eq!(candidate.diagnostics(), expected, "repeat {mode}");
    }
}
fn median(mut f: impl FnMut(usize) -> Vec<Outcome>) -> f64 {
    let mut samples = [0.; 21];
    for (i, t) in samples.iter_mut().enumerate() {
        let start = Instant::now();
        let out = black_box(f(i));
        *t = start.elapsed().as_secs_f64() * 1e6;
        assert!(out.iter().all(Option::is_none), "{out:?}");
    }
    samples.sort_by(f64::total_cmp);
    samples[10]
}
fn measure(mode: &str, roots: &[Text]) {
    let mut times = [0.; 21];
    for t in &mut times {
        let start = Instant::now();
        let mut fresh = engine(mode, roots.to_vec());
        let out = fresh.diagnostics();
        *t = start.elapsed().as_secs_f64() * 1e6;
        assert!(out.iter().all(Option::is_none), "{out:?}");
        drop(fresh);
    }
    times.sort_by(f64::total_cmp);
    let cold = times[10];
    let mut state = engine(mode, roots.to_vec());
    black_box(state.diagnostics());
    let repeat = median(|_| state.diagnostics());
    let edited: Text = roots[0].replace("seed(1)", "seed(2)").into();
    let mut toggle = |dep: bool, a: Text, b: Text| {
        median(|i| {
            state.change(dep, if i % 2 == 0 { a.clone() } else { b.clone() });
            state.diagnostics()
        })
    };
    let local = toggle(false, edited, roots[0].clone());
    let body = toggle(true, BODY.into(), LIB.into());
    let signature = toggle(true, API.into(), BODY.into());
    println!(
        "{mode},{},{cold:.3},{local:.3},{signature:.3},{body:.3},{repeat:.3}",
        roots.len()
    );
}
fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
    let n = args.next().unwrap().parse().unwrap();
    let width = args.next().unwrap().parse().unwrap();
    assert!(width >= 2 && n >= width && n % width == 0);
    let roots = inputs(n, width);
    if args.next().is_some() {
        validate(&mode, &roots)
    } else {
        measure(&mode, &roots)
    }
}
#[test]
fn equivalence() {
    let roots = inputs(100, 10);
    validate("manual", &roots);
    #[cfg(feature = "incremental")]
    for mode in ["coarse", "fine", "split"] {
        validate(mode, &roots);
    }
}
