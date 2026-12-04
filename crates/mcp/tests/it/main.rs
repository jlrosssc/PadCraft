#![allow(clippy::unwrap_used)]
use padcraft_core::Library;
use padcraft_mcp::{Options, respond};

#[test]
fn export_and_import_stay_inside_their_roots() {
    let dir = std::env::temp_dir().join(format!("nc-mcp-{}", padcraft_core::random_hex(8).unwrap()));
    let lib = Library::open(dir.join("lib")).unwrap();
    let root = dir.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(dir.join("outside.txt"), "secret").unwrap();
    let opt = Options {
        read_root: root.clone(),
        write_root: root.clone(),
    };
    let id = lib.create("x", None).unwrap().id;
    let call = |name: &str, args: serde_json::Value| {
        let msg = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
        respond(&lib, &opt, &msg.to_string()).unwrap()["result"]["isError"] == true
    };
    assert!(call("note_import", serde_json::json!({"path": "../outside.txt"})));
    assert!(call("note_export", serde_json::json!({"id": id, "path": "../out.md"})));
    assert!(!call("note_export", serde_json::json!({"id": id, "path": "ok.md"})));
}
