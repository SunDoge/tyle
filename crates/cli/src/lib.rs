//! Shared editor tools for the Tyle CLI and embedders.
pub mod format;
pub mod lsp;

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn host_options_apply_to_independent_entry_buffers() {
        check_entries(
            json!({"projectPrelude":{
                "entry":"BUILD.tyl", "additionalEntries":["WORKSPACE.tyl"],
                "specifier":"sdk", "source":"pub struct Context { pub name: str }"
            }}),
            "pub fn build(ctx: Context) -> str { ctx.name }",
            "pub fn workspace(ctx: Context) -> bool { ctx.name }",
        );
    }

    #[test]
    fn host_modules_require_imports_and_can_import_each_other() {
        check_entries(
            json!({"projectPrelude":{
                "entry":"BUILD.tyl", "additionalEntries":["WORKSPACE.tyl"],
                "hostTypes":"sdk/core", "modules":{"sdk/core":"pub struct Context { pub name: str }",
                    "sdk/rules":r#"import "sdk/core"; pub fn name(ctx: core::Context) -> str { ctx.name }"#}
            }}),
            r#"import "sdk/core"; import "sdk/rules"; pub fn build(ctx: core::Context) -> str { rules::name(ctx) }"#,
            "pub fn workspace(ctx: Context) -> str { ctx.name }",
        );
    }

    fn check_entries(options: serde_json::Value, build: &str, workspace: &str) {
        let dir = std::env::current_dir().unwrap().canonicalize().unwrap();
        let uri = |name: &str| {
            url::Url::from_file_path(dir.join(name))
                .unwrap()
                .to_string()
        };
        let open = |name: &str, text: &str| {
            json!({
                "method":"textDocument/didOpen",
                "params":{"textDocument":{"uri":uri(name),"version":1,"text":text}}
            })
        };
        let mut input = vec![];
        for msg in [
            json!({"id":1,"method":"initialize","params":{}}),
            open("BUILD.tyl", build),
            open("WORKSPACE.tyl", workspace),
            json!({"id":2,"method":"shutdown"}),
            json!({"method":"exit"}),
        ] {
            let body = msg.to_string();
            write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
        let mut output = vec![];
        assert!(super::lsp::serve(input.as_slice(), &mut output, Some(&options)).unwrap());
        let mut bytes = std::str::from_utf8(&output).unwrap();
        let mut diagnostics = vec![];
        while !bytes.is_empty() {
            let (header, rest) = bytes.split_once("\r\n\r\n").unwrap();
            let len = header
                .strip_prefix("Content-Length: ")
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let msg: serde_json::Value = serde_json::from_str(&rest[..len]).unwrap();
            if let Some(errors) = msg["params"]["diagnostics"].as_array() {
                diagnostics.push((
                    msg["params"]["uri"].as_str().unwrap().to_owned(),
                    errors.len(),
                ));
            }
            bytes = &rest[len..];
        }
        assert_eq!(
            diagnostics,
            [(uri("BUILD.tyl"), 0), (uri("WORKSPACE.tyl"), 1)]
        );
    }
}
