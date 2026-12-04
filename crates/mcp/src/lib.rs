//! MCP server on stdio (newline-delimited JSON-RPC), headless, over one library.
//! File access outside the library is confined to the two automation roots.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use padcraft_core::{Library, Note, config::Config};
use serde_json::{Value, json};

pub struct Options {
    pub read_root: PathBuf,
    pub write_root: PathBuf,
}

/// `path` (relative to `root`, or absolute) if it stays inside `root` after following links.
fn confined(root: &Path, path: &str) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| format!("bad automation root: {e}"))?;
    let full = root.join(path);
    let real = match full.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            if full.symlink_metadata().is_ok() {
                return Err("that path is a broken link".into());
            }
            let name = full.file_name().ok_or("bad path")?;
            let parent = full.parent().ok_or("bad path")?.canonicalize().map_err(|e| e.to_string())?;
            parent.join(name)
        }
    };
    if real.starts_with(&root) {
        Ok(real)
    } else {
        Err("that path is outside the automation root".into())
    }
}

fn describe(n: &Note) -> Value {
    json!({"id": n.id, "title": n.title(), "folder": n.meta.folder, "pinned": n.meta.pinned, "locked": n.is_locked(), "deleted": n.meta.trashed.is_some(), "modified": n.meta.modified})
}

const TOOLS: &[(&str, &str, &str)] = &[
    (
        "notes_list",
        "List notes. Optional: query (words to find), folder (id), deleted (show Recently Deleted).",
        "query:string folder:string deleted:boolean",
    ),
    ("note_read", "The Markdown text of a note.", "id!:string"),
    ("note_create", "Create a note. The first line is its title.", "text!:string folder:string"),
    ("note_write", "Replace a note's text.", "id!:string text!:string"),
    ("note_append", "Add text at the end of a note.", "id!:string text!:string"),
    ("note_delete", "Move a note to Recently Deleted.", "id!:string"),
    ("note_restore", "Bring a note back from Recently Deleted.", "id!:string"),
    ("folders_list", "List folders.", ""),
    ("folder_create", "Create a folder.", "name!:string"),
    ("note_move", "Move a note into a folder (omit folder for none).", "id!:string folder:string"),
    (
        "share_create",
        "Make an outside link to a note. Anyone holding it has access.",
        "id!:string write:boolean label:string days:integer",
    ),
    ("shares_list", "List outside links.", ""),
    ("share_revoke", "Turn off an outside link.", "token!:string"),
    (
        "note_export",
        "Write a note's Markdown to a file inside the write root.",
        "id!:string path!:string",
    ),
    (
        "note_import",
        "Create a note from a text file inside the read root.",
        "path!:string folder:string",
    ),
];

fn schema(spec: &str) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for part in spec.split_whitespace() {
        let Some((name, kind)) = part.split_once(':') else { continue };
        let bare = name.trim_end_matches('!');
        if name.ends_with('!') {
            required.push(bare);
        }
        properties.insert(bare.into(), json!({"type": kind}));
    }
    json!({"type": "object", "properties": properties, "required": required})
}

fn call(lib: &Library, opt: &Options, name: &str, args: &Value) -> Result<Value, String> {
    let get = |k: &str| args.get(k).and_then(Value::as_str);
    let need = |k: &str| get(k).ok_or_else(|| format!("missing {k}"));
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let err = |e: padcraft_core::Error| e.to_string();
    let folder = |id: Option<&str>| match id {
        Some(id) if !lib.folders().iter().any(|f| f.id == id) => Err("no such folder".to_string()),
        other => Ok(other.map(str::to_string)),
    };
    let unlocked = |id: &str| {
        let n = lib.read(id).map_err(err)?;
        if n.is_locked() { Err("the note is locked".to_string()) } else { Ok(n) }
    };
    Ok(match name {
        "notes_list" => {
            let (notes, problems) = lib.notes().map_err(err)?;
            let list: Vec<Value> = Library::search(&notes, get("query").unwrap_or_default())
                .into_iter()
                .filter(|n| n.meta.trashed.is_some() == flag("deleted"))
                .filter(|n| get("folder").is_none_or(|f| n.meta.folder.as_deref() == Some(f)))
                .map(describe)
                .collect();
            json!({"notes": list, "problems": problems})
        }
        "note_read" => {
            let n = unlocked(need("id")?)?;
            json!({"note": describe(&n), "text": n.body})
        }
        "note_create" => describe(&lib.create(need("text")?, folder(get("folder"))?.as_deref()).map_err(err)?),
        "note_write" | "note_append" => {
            let id = need("id")?;
            let text = need("text")?;
            let before = unlocked(id)?;
            lib.keep_history(&before).map_err(err)?;
            let n = lib
                .update(id, |n| {
                    if n.is_locked() {
                        return;
                    }
                    if name == "note_write" {
                        n.body = text.into();
                    } else {
                        n.body = format!("{}\n{text}", n.body);
                    }
                })
                .map_err(err)?;
            describe(&n)
        }
        "note_delete" => describe(&lib.trash(need("id")?).map_err(err)?),
        "note_restore" => describe(&lib.restore(need("id")?).map_err(err)?),
        "folders_list" => json!(lib.folders().iter().map(|f| json!({"id": f.id, "name": f.name})).collect::<Vec<_>>()),
        "folder_create" => {
            let f = lib.create_folder(need("name")?).map_err(err)?;
            json!({"id": f.id, "name": f.name})
        }
        "note_move" => {
            let to = folder(get("folder"))?;
            describe(&lib.update(need("id")?, |n| n.meta.folder = to).map_err(err)?)
        }
        "share_create" => {
            let days = args.get("days").and_then(Value::as_u64).and_then(|d| u32::try_from(d).ok());
            let s = lib
                .create_share(need("id")?, flag("write"), get("label").unwrap_or_default(), days)
                .map_err(err)?;
            json!({"token": s.token, "url": format!("{}/s/{}", Config::load().share_base(), s.token), "write": s.write,
                   "note": "The link works while PadCraft (with sharing on) or `padcraft-cli serve` is running."})
        }
        "shares_list" => json!(
            lib.shares()
                .iter()
                .map(|s| json!({"token": s.token, "note": s.note, "write": s.write, "label": s.label, "expires": s.expires}))
                .collect::<Vec<_>>()
        ),
        "share_revoke" => {
            lib.revoke_share(need("token")?).map_err(err)?;
            json!({"revoked": true})
        }
        "note_export" => {
            let n = unlocked(need("id")?)?;
            let path = confined(&opt.write_root, need("path")?)?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| e.to_string())?;
            file.write_all(n.body.as_bytes()).map_err(|e| e.to_string())?;
            json!({"written": path})
        }
        "note_import" => {
            let path = confined(&opt.read_root, need("path")?)?;
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            describe(&lib.create(&text, folder(get("folder"))?.as_deref()).map_err(err)?)
        }
        _ => return Err(format!("unknown tool {name}")),
    })
}

/// The reply to one JSON-RPC message, or `None` for a notification.
pub fn respond(lib: &Library, opt: &Options, line: &str) -> Option<Value> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "not JSON"}}));
    };
    let id = msg.get("id")?.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match msg.get("method").and_then(Value::as_str) {
        Some("initialize") => json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "padcraft", "version": env!("CARGO_PKG_VERSION")}
        }),
        Some("ping") => json!({}),
        Some("tools/list") => {
            json!({"tools": TOOLS.iter().map(|(n, d, s)| json!({"name": n, "description": d, "inputSchema": schema(s)})).collect::<Vec<_>>()})
        }
        Some("tools/call") => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            match call(lib, opt, name, &args) {
                Ok(v) => json!({"content": [{"type": "text", "text": v.to_string()}]}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            }
        }
        _ => return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown method"}})),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

pub fn serve(lib: &Library, opt: &Options) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = respond(lib, opt, &line) {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}
