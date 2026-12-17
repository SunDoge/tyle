use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
fn session(messages: &[Value]) -> Vec<Value> {
    session_in(&std::env::current_dir().unwrap(), messages)
}
fn session_in(dir: &Path, messages: &[Value]) -> Vec<Value> {
    let mut process = Command::new(env!("CARGO_BIN_EXE_tyle"))
        .current_dir(dir)
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    for msg in messages {
        let body = msg.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
    }
    drop(input);
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut body = std::str::from_utf8(&output.stdout).unwrap();
    let mut replies = vec![];
    while !body.is_empty() {
        let (header, tail) = body.split_once("\r\n\r\n").unwrap();
        let n = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        replies.push(serde_json::from_str(&tail[..n]).unwrap());
        body = &tail[n..]
    }
    replies
}
#[test]
fn diagnostics_use_utf16_and_changes_clear_errors() {
    let uri = "file:///test.tyl";
    let prefix = "fn main(){let _=\"🙂\";";
    let replies = session(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"text":format!("{prefix}@}}"),"version":1}}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":3},"contentChanges":[{"text":"fn main()->bool{true}"}]}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":"@"}]}}),
        json!({"jsonrpc":"2.0","method":"textDocument/documentSymbol","id":"symbols","params":{"textDocument":{"uri":uri}}}),
        json!({"jsonrpc":"2.0","method":"textDocument/formatting","id":4,"params":{"textDocument":{"uri":uri}}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}),
        json!({"jsonrpc":"2.0","method":"shutdown","id":5}),
        json!({"jsonrpc":"2.0","method":"exit"}),
    ]);
    assert_eq!(replies.len(), 7);
    assert_eq!(
        replies[0]["result"]["capabilities"]["positionEncoding"],
        "utf-16"
    );
    let d = &replies[1]["params"]["diagnostics"][0];
    assert_eq!(d["code"], "E101");
    assert_eq!(
        d["range"]["start"]["character"],
        prefix.encode_utf16().count()
    );
    assert_eq!(replies[2]["params"]["diagnostics"], json!([]));
    assert_eq!(replies[3]["result"][0]["name"], "main");
    assert_eq!(
        replies[4]["result"][0]["newText"],
        "fn main() -> bool {\n    true\n}\n"
    );
    assert_eq!(replies[5]["params"]["diagnostics"], json!([]));
    assert_eq!(replies[6]["id"], 5);
}

#[test]
fn inline_preludes_are_scoped_and_preserve_buffer_coordinates() {
    let uri = "file:///app/BUILD.tyl";
    let src = "pub fn build(c: Context) -> str { c.name }";
    let line = "fn bad(){let _=\"🙂\";";
    let replies = session(&[
        json!({"id":0,"method":"initialize","params":{"initializationOptions":{"preludes":{"../bad.tyl":"@"}}}}),
        json!({"id":1,"method":"initialize","params":{"initializationOptions":{"preludes":{"BUILD.tyl":"struct Context { name:str }"}}}}),
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":src}}}),
        json!({"id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":uri}}}),
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///app/other.tyl","version":1,"text":src}}}),
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":format!("{line}@}}")}]}}),
        json!({"id":3,"method":"shutdown"}),
        json!({"method":"exit"}),
    ]);
    assert_eq!(replies[0]["error"]["code"], -32602);
    assert_eq!(replies[2]["params"]["diagnostics"], json!([]));
    assert_eq!(replies[3]["result"].as_array().unwrap().len(), 1);
    assert_eq!(replies[3]["result"][0]["name"], "build");
    assert_eq!(
        replies[4]["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let pos = &replies[5]["params"]["diagnostics"][0]["range"]["start"];
    assert_eq!(
        pos,
        &json!({"line":0,"character":line.encode_utf16().count()})
    );
}

#[test]
fn project_diagnostics_completion_and_definition_follow_unsaved_modules() {
    let dir = std::env::temp_dir().join(format!("tyle lsp project {}", std::process::id()));
    let rules = dir.join("rules");
    std::fs::create_dir_all(&rules).unwrap();
    let entry = dir.join("BUILD.tyl");
    let module = rules.join("value.tyl");
    let src = "import \"local/rules\";\npub fn build(ctx: Context)->i64{rules::value()}";
    let lib = "import \"anvix\";\npub fn value()->i64{42}\nfn private()->i64{0}";
    std::fs::write(&entry, src).unwrap();
    std::fs::write(&module, lib).unwrap();
    let uri = url::Url::from_file_path(&entry).unwrap().to_string();
    let dependency = url::Url::from_file_path(&module).unwrap().to_string();
    let completion = src.lines().nth(1).unwrap().find("rules::").unwrap() + 7;
    let replies = session_in(
        &dir,
        &[
            json!({"id":1,"method":"initialize","params":{"initializationOptions":{"projectPrelude":{"entry":"BUILD.tyl","specifier":"anvix","source":"pub struct Context{}"}}}}),
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":src}}}),
            json!({"id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":completion}}}),
            json!({"id":3,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":completion+1}}}),
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":dependency,"version":1,"text":lib.replace("42", "false")}}}),
            json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":dependency,"version":2},"contentChanges":[{"text":lib}]}}),
            json!({"id":4,"method":"shutdown"}),
            json!({"method":"exit"}),
        ],
    );
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(replies[1]["params"]["diagnostics"], json!([]));
    assert_eq!(replies[2]["result"], json!([{"label":"value"}]));
    assert_eq!(replies[3]["result"]["uri"], dependency);
    assert_eq!(
        replies[3]["result"]["range"]["start"],
        json!({"line":1,"character":7})
    );
    assert_eq!(replies[4]["params"]["uri"], dependency);
    assert!(
        !replies[4]["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(replies[5]["params"]["diagnostics"], json!([]));
}

#[test]
fn sdk_completion_includes_prelude_names_enum_variants_and_constructor_methods() {
    let dir = std::env::temp_dir().join(format!("tyle lsp sdk {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("BUILD.tyl");
    let uri = url::Url::from_file_path(&entry).unwrap().to_string();
    let sdk = r#"
pub enum Arg { Literal(str), Input(str), Output }
pub struct Inputs { pub deps: Array<str> }
pub fn inputs() -> Inputs { Inputs { deps: Array<str>() } }
impl Inputs {
    pub fn with_deps(self, deps: Array<str>) -> Inputs { Inputs { deps: deps } }
    pub fn with_env(self) -> Inputs { self }
}
"#;
    let source = r#"import "anvix";"#;
    std::fs::write(&entry, source).unwrap();
    let mut messages = vec![
        json!({"id":1,"method":"initialize","params":{"initializationOptions":{"projectPrelude":{"entry":"BUILD.tyl","specifier":"anvix","source":sdk}}}}),
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":source}}}),
    ];
    let cases = [
        ("inpu", json!([{"label":"inputs"}])),
        ("Arg::In", json!([{"label":"Input","kind":20}])),
        ("anvix::Arg::O", json!([{"label":"Output","kind":20}])),
        ("inputs().with_d", json!([{"label":"with_deps","kind":2}])),
        (
            "anvix::inputs().with_env().with_e",
            json!([{"label":"with_env","kind":2}]),
        ),
    ];
    for (i, (fragment, _)) in cases.iter().enumerate() {
        let line = format!("pub fn build() {{ let _ = {fragment}");
        messages.push(json!({"method":"textDocument/didChange","params":{
            "textDocument":{"uri":uri,"version":i+2},
            "contentChanges":[{"text":format!("{source}\n{line};}}")}]
        }}));
        messages.push(
            json!({"id":i+2,"method":"textDocument/completion","params":{
                "textDocument":{"uri":uri},"position":{"line":1,"character":line.len()}
            }}),
        );
    }
    messages.push(json!({"id":100,"method":"shutdown"}));
    messages.push(json!({"method":"exit"}));
    let replies = session_in(&dir, &messages);
    std::fs::remove_dir_all(&dir).unwrap();
    for (i, (fragment, expected)) in cases.iter().enumerate() {
        let reply = replies.iter().find(|reply| reply["id"] == i + 2).unwrap();
        assert_eq!(&reply["result"], expected, "{fragment}");
    }
}
