use std::{path::Path, sync::Arc};

#[derive(tyle::Tyle)]
#[tyle(opaque)]
struct Style(i64);

#[tyle::export]
impl Style {
    pub fn padding(&self, amount: i64) -> Arc<Self> {
        Arc::new(Self(self.0 + amount))
    }

    pub fn total(&self) -> i64 {
        self.0
    }
}

#[tyle::export]
fn style() -> Arc<Style> {
    Arc::new(Style(0))
}

#[tyle::export]
trait Measure {
    fn size(&self, #[tyle(default = 2)] scale: i64) -> i64;
}

impl Measure for Style {
    fn size(&self, scale: i64) -> i64 {
        self.0 * scale
    }
}

#[cfg(any())]
#[tyle::export]
fn unavailable() {}

include!("fixtures/catalog.rs");

#[test]
fn generated_catalog_matches_source_and_links() {
    let generated =
        tyle_bindgen::generate(Path::new("tests/host.rs"), &Default::default()).unwrap();
    assert_eq!(generated, include_str!("fixtures/catalog.rs"));
    let host = tyle::Host::new().exports(tyle_bindings(5));
    let sdk = host.sdk().unwrap();
    assert!(!sdk.contains("unavailable"));
    assert!(sdk.contains("padding"));
    let (_, api) = sdk.split_once("interface Measure").unwrap();
    let (requirements, adapter) = api.split_once('}').unwrap();
    assert!(requirements.contains("fn size(scale:i64"));
    assert!(!requirements.contains("self"));
    assert!(adapter.contains("fn size(self,scale:i64"));
    let mut vm = host
        .load(
            "pub fn measure() -> i64 { style().padding(10).padding(2).total() }
            fn scaled(m: Measure) -> i64 { m.size() }
            pub fn measure_trait(m: MeasureAdapter) -> i64 { scaled(m) }",
        )
        .unwrap();
    assert_eq!(vm.call::<i64>("measure", ()).unwrap(), 12);
    let value = MeasureBinding::new(Style(21));
    assert_eq!(vm.call::<i64>("measure_trait", (value,)).unwrap(), 42);
}
