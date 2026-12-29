use std::process::Command;
fn inspect(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tyle"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([
            "inspect",
            "examples/inspect.tyl",
            "--rules",
            "examples/inspect.json",
        ])
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn manifest_and_generated_bindings() {
    use serde_json::json;
    let output = inspect(&["--json"]);
    assert!(output.status.success());
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        v["host_functions"],
        json!({"dynamic":[],"declared":["image","translate","unused","upload"],"referenced":["image","translate","upload"],"reachable":["image","translate"]})
    );
    assert_eq!(v["features"], json!(["svg"]));
    assert_eq!(v["resources"], json!(["icons/search.svg"]));
    assert_eq!(v["translations"], json!(["search.title"]));
    assert_eq!(v["capabilities"], json!([]));
    assert_eq!(v["calls"][0]["file"], "examples/inspect.tyl");
    let output = inspect(&["--bindings"]);
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        include_bytes!("../../tyle/tests/fixtures/inspect.rs")
    );
    let output = inspect(&["--bindings", "--entry", "debug_upload"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let output = inspect(&["--json", "--entry", "missing"]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()["code"],
        "E410"
    );
    assert_eq!(inspect(&["--json", "--bindings"]).status.code(), Some(3));
}

#[test]
fn doc_and_inspect_share_metadata() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tyle"))
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .args(args)
            .output()
            .unwrap()
    };
    let file = "examples/sdk_config.tyl";
    let result = run(&["doc", file, "--name", "configure", "--json"]);
    assert!(result.status.success(), "{:?}", result.stderr);
    let doc: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(doc[0]["items"].as_array().unwrap().len(), 1);
    let item = &doc[0]["items"][0];
    assert_eq!(item["name"], "configure");
    assert!(item["docs"].as_str().unwrap().contains("checksum"));
    let result = run(&["inspect", file, "--docs", "--json"]);
    let inspected: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(
        inspected["docs"][0]["items"]
            .as_array()
            .unwrap()
            .contains(item)
    );
    let missing = run(&["doc", file, "--name", "unknown", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("E414"));
}
