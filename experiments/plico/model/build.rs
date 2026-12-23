include!("health.rs");

fn main() {
    use std::{fs, path::PathBuf};
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let root = out.join("source");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("tyle.toml"),
        "[package]\nname=\"example.com/health\"\n",
    )
    .unwrap();
    fs::write(root.join("main.tyl"), include_str!("health.tyl")).unwrap();
    let built = plico_tyle::build_model_package::<HealthPage>(&root, "", &["view"], &[]).unwrap();
    built.write(&out, "health").unwrap();
    let bindings = fs::read_to_string(out.join("health.bindings.rs")).unwrap();
    assert!(bindings.contains("HealthPage::__tyle_install_matches"));
    assert!(bindings.contains("HealthPage::__tyle_events"));
    assert!(!bindings.contains("unused"));
}
