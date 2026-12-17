#![no_main]
use libfuzzer_sys::fuzz_target;
use tyle_compiler::{Loader, Project, Sources};

struct Pair<'a>(&'a [u8]);
impl Loader for Pair<'_> {
    fn resolve(&mut self, _: &str, _: &[&str]) -> Result<String, String> {
        Ok("lib".into())
    }
    fn load(&mut self, id: &str) -> Result<Sources, String> {
        Ok(vec![(format!("{id}.tyl"), self.0.to_owned())])
    }
}

fuzz_target!(|source: &[u8]| {
    let _ = tyle_compiler::compile(source);
    let _ = Project::default().compile("root", &mut Pair(source), false);
});
