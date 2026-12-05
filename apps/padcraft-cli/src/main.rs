//! `padcraft-cli`: PadCraft from the command line.

use std::path::PathBuf;
use std::process::ExitCode;

use padcraft_core::{Library, config::Config};

const USAGE: &str = "\
padcraft-cli — PadCraft from the command line

USAGE:
  padcraft-cli [--library DIR] <command>

  list [WORDS…]                 notes, newest first (WORDS filters them)
  new [TEXT]                    create a note (no TEXT: read standard input)
  show <id>                     print a note
  append <id> <TEXT>            add a line to a note
  delete <id> | restore <id>    to and from Recently Deleted
  share <id> [--write] [--web] [--label NAME] [--days N]
                                make an encrypted link for another PadCraft, or with
                                --web one that any browser opens
  shares                        list links
  unshare <token>               turn a link off
  serve [--port N] [--bind IP]  answer share links until stopped
  export <dir>                  every unlocked note as a .md file, with attachments
  import <file>…                text or Markdown files as new notes
  mcp --automation-read-root DIR --automation-write-root DIR
                                MCP server on stdio
  update [--check]              install the newest release (--check: only say if there is one)
  --version | --help

The library defaults to the folder chosen in the app, or --library / PADCRAFT_LIBRARY.
";

fn take(args: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    let Some(i) = args.iter().position(|a| a == name) else { return Ok(None) };
    if i + 1 >= args.len() {
        return Err(format!("{name} needs a value"));
    }
    args.remove(i);
    Ok(Some(args.remove(i)))
}

fn run(mut args: Vec<String>) -> Result<(), String> {
    let config = Config::load();
    let root = take(&mut args, "--library")?
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("PADCRAFT_LIBRARY").map(PathBuf::from))
        .unwrap_or_else(|| config.library.clone());
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return Ok(());
    }
    let command = args.remove(0);
    if command == "--version" {
        println!("padcraft-cli {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if command == "update" {
        let current = env!("CARGO_PKG_VERSION");
        let Some(release) = padcraft_update::check(current)? else {
            println!("PadCraft {current} is up to date");
            return Ok(());
        };
        if args.iter().any(|a| a == "--check") {
            println!("PadCraft {} is available (you have {current})", release.version);
        } else {
            padcraft_update::install(&release, &padcraft_core::config::config_dir().join("update"))?;
            println!("Updated to PadCraft {}. Restart the app to use it.", release.version);
        }
        return Ok(());
    }
    let e = |e: padcraft_core::Error| e.to_string();
    let lib = Library::open(&root).map_err(e)?;
    let first = |args: &[String]| args.first().cloned().ok_or_else(|| format!("{command} needs an argument"));
    match command.as_str() {
        "list" => {
            let (notes, problems) = lib.notes().map_err(e)?;
            for n in Library::search(&notes, &args.join(" ")).into_iter().filter(|n| n.meta.trashed.is_none()) {
                println!("{}  {}{}", n.id, if n.is_locked() { "[locked] " } else { "" }, n.title());
            }
            for p in problems {
                eprintln!("unreadable: {p}");
            }
        }
        "new" => {
            let text = if args.is_empty() {
                std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?
            } else {
                args.join(" ")
            };
            println!("{}", lib.create(&text, None).map_err(e)?.id);
        }
        "show" => {
            let n = lib.read(&first(&args)?).map_err(e)?;
            if n.is_locked() {
                return Err("the note is locked; open it in the app".into());
            }
            println!("{}", n.body);
        }
        "append" => {
            let id = first(&args)?;
            let text = args.get(1..).unwrap_or_default().join(" ");
            if lib.read(&id).map_err(e)?.is_locked() {
                return Err("the note is locked".into());
            }
            lib.update(&id, |n| n.body = format!("{}\n{text}", n.body)).map_err(e)?;
        }
        "delete" => {
            lib.trash(&first(&args)?).map_err(e)?;
        }
        "restore" => {
            lib.restore(&first(&args)?).map_err(e)?;
        }
        "share" => {
            let label = take(&mut args, "--label")?.unwrap_or_default();
            let days = take(&mut args, "--days")?
                .map(|d| d.parse::<u32>().map_err(|_| "--days needs a number"))
                .transpose()?;
            let write = args.iter().any(|a| a == "--write");
            let web = args.iter().any(|a| a == "--web");
            args.retain(|a| a != "--write" && a != "--web");
            if let Some(odd) = args.iter().find(|a| a.starts_with('-')) {
                return Err(format!("unknown option {odd}"));
            }
            let id = first(&args)?;
            let s = if web {
                lib.create_share(&id, write, &label, days)
            } else {
                lib.create_app_share(&id, write, &label, days)
            }
            .map_err(e)?;
            println!("{}", s.link(&config.share_base()));
            eprintln!(
                "{} link. It works while the app (sharing on) or `padcraft-cli serve` is running.",
                if write { "Read/write" } else { "Read-only" }
            );
        }
        "shares" => {
            for s in lib.shares() {
                println!(
                    "{}  {}  note {}  {}",
                    s.token,
                    if s.write { "read/write" } else { "read-only " },
                    s.note,
                    s.label
                );
            }
        }
        "unshare" => lib.revoke_share(&first(&args)?).map_err(e)?,
        "serve" => {
            let port = take(&mut args, "--port")?
                .map(|p| p.parse::<u16>().map_err(|_| "--port needs a number"))
                .transpose()?
                .unwrap_or(config.share_port);
            let ip = take(&mut args, "--bind")?.unwrap_or_else(|| "0.0.0.0".into());
            let server = padcraft_share::start(lib, &format!("{ip}:{port}")).map_err(|e| e.to_string())?;
            eprintln!("Serving share links on {} (plain HTTP). Ctrl+C stops.", server.addr);
            loop {
                std::thread::park();
            }
        }
        "export" => {
            let dir = PathBuf::from(first(&args)?);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let out = Library::open(&root).map_err(e)?;
            let mut count = 0;
            for n in lib.notes().map_err(e)?.0.into_iter().filter(|n| !n.is_locked() && n.meta.trashed.is_none()) {
                let safe: String = n
                    .title()
                    .chars()
                    .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' })
                    .collect();
                std::fs::write(dir.join(format!("{safe} [{}].md", n.id)), &n.body).map_err(|e| e.to_string())?;
                let from = out.root().join("attachments").join(&n.id);
                if let Ok(files) = std::fs::read_dir(from) {
                    let to = dir.join("attachments").join(&n.id);
                    std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
                    for f in files.flatten() {
                        std::fs::read(f.path())
                            .and_then(|data| std::fs::write(to.join(f.file_name()), data))
                            .map_err(|e| e.to_string())?;
                    }
                }
                count += 1;
            }
            println!("exported {count} notes");
        }
        "import" => {
            first(&args)?;
            for file in &args {
                let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
                println!("{}", lib.create(&text, None).map_err(e)?.id);
            }
        }
        "mcp" => {
            let read_root = take(&mut args, "--automation-read-root")?;
            let write_root = take(&mut args, "--automation-write-root")?;
            let (Some(read_root), Some(write_root)) = (read_root, write_root) else {
                return Err("mcp needs --automation-read-root and --automation-write-root".into());
            };
            let options = padcraft_mcp::Options {
                read_root: read_root.into(),
                write_root: write_root.into(),
            };
            padcraft_mcp::serve(&lib, &options).map_err(|e| e.to_string())?;
        }
        other => return Err(format!("unknown command {other}\n\n{USAGE}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("padcraft-cli: {e}");
            ExitCode::FAILURE
        }
    }
}
