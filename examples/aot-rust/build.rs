fn main() -> std::io::Result<()> {
    tyle_build::Builder::new("panel")
        .rust_type("Settings", "crate::model::Preferences")
        .compile("panel.tyl")
}
