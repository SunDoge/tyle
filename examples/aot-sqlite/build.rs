fn main() -> std::io::Result<()> {
    tyle_build::Builder::new("report")
        .ffi("bindings.toml")
        .compile("report.tyl")
}
