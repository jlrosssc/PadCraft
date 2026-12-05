//! The other end: reading and saving a note someone else shared, through its PadCraft link.
//! Everything sent and received is sealed; see [`padcraft_core::seal`].

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use padcraft_core::library::MAX_ATTACHMENT;
use padcraft_core::seal;
use serde_json::{Value, json};

use crate::server::CHUNK;

const MAX_REPLY: u64 = 8 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub struct Remote {
    pub from: String,
    pub write: bool,
    /// `None` only while the owner has it locked and has left nothing for you yet.
    pub body: Option<String>,
    /// The owner has it locked: `body` is their last saved text, and changes must wait.
    pub locked: bool,
    /// "read", "saved", "merged" or "conflict".
    pub outcome: String,
    /// The owner's id for the note; empty from a locked note or an older PadCraft.
    pub note: String,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The owner's PadCraft says the share has ended.
    Gone,
    /// Someone else used the link first.
    Claimed,
    /// The share no longer allows writing.
    ReadOnly,
    /// A file was not given or taken, and why.
    Refused(String),
    /// No clear answer; try again later.
    Offline(String),
}

struct Link {
    base: String,
    secret: String,
    owner: [u8; 32],
}

fn split(text: &str) -> Option<Link> {
    let (base, tail) = text.rsplit_once("/p/")?;
    let host = base.strip_prefix("https://").or_else(|| base.strip_prefix("http://"))?;
    let (secret, owner) = (tail.get(..64)?, tail.get(64..)?);
    if host.is_empty() || base.contains(char::is_whitespace) || seal::unhex32(secret).is_none() {
        return None;
    }
    Some(Link {
        base: base.into(),
        secret: secret.into(),
        owner: seal::unhex32(owner)?,
    })
}

/// The PadCraft link in what was pasted, `http(s)://host/p/<secret><owner key>`: the link alone
/// or a whole message holding it.
pub fn parse_link(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|word| word.trim_matches(['<', '>', '"', '\'']).trim_end_matches(['/', '.', ',']))
        .find(|word| split(word).is_some())
        .map(Into::into)
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|i| text.get(i..i + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok()))
        .collect()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("PadCraft")
        .build()
        .into()
}

/// `me` is the guest's private key, [`padcraft_core::Library::identity`].
pub fn fetch(url: &str, me: &[u8; 32]) -> Result<Remote, Failure> {
    remote(url, me, json!({}))
}

pub fn push(url: &str, me: &[u8; 32], base: &str, body: &str) -> Result<Remote, Failure> {
    remote(url, me, json!({"base": base, "body": body}))
}

/// Saves one of the note's attachments as `to`, which appears only once it is complete.
pub fn fetch_file(url: &str, me: &[u8; 32], name: &str, to: &Path) -> Result<(), Failure> {
    let local = |e: std::io::Error| Failure::Refused(format!("{name} could not be saved: {e}"));
    let folder = to.parent().ok_or_else(|| Failure::Refused("bad path".into()))?;
    std::fs::create_dir_all(folder).map_err(local)?;
    let part = folder.join(format!(".tmp-part-{name}"));
    let mut file = std::fs::File::create(&part).map_err(local)?;
    let mut have = 0u64;
    loop {
        let (value, _) = ask(url, me, json!({"file": name, "offset": have}))?;
        let (Some("file"), Some(size)) = (value["state"].as_str(), value["size"].as_u64()) else {
            return Err(Failure::Offline("the other computer could not send the file".into()));
        };
        let data = value["data"].as_str().and_then(|d| STANDARD.decode(d).ok());
        let data = data.ok_or_else(|| Failure::Offline("incomplete answer".into()))?;
        have += data.len() as u64;
        if size > MAX_ATTACHMENT || have > size || (data.is_empty() && have < size) {
            return Err(Failure::Offline(format!("{name} did not arrive complete")));
        }
        file.write_all(&data).map_err(local)?;
        if have == size {
            break;
        }
    }
    drop(file);
    std::fs::rename(&part, to).map_err(local)
}

/// Sends a file you added to the note.
pub fn push_file(url: &str, me: &[u8; 32], name: &str, from: &Path) -> Result<(), Failure> {
    let data = std::fs::read(from).map_err(|e| Failure::Refused(format!("{name} could not be read: {e}")))?;
    let size = data.len() as u64;
    let mut have = 0usize;
    // An empty file still takes one piece.
    loop {
        let end = data.len().min(have + CHUNK);
        let sent = data.get(have..end).unwrap_or_default();
        let (value, _) = ask(url, me, json!({"file": name, "offset": have, "size": size, "data": STANDARD.encode(sent)}))?;
        let (Some("file"), Some(got)) = (value["state"].as_str(), value["have"].as_u64()) else {
            return Err(Failure::Offline("the other computer cannot take files yet; it may need updating".into()));
        };
        if got >= size {
            return Ok(());
        }
        let got = usize::try_from(got).unwrap_or(0);
        if got == have {
            return Err(Failure::Offline(format!("{name} is not getting through")));
        }
        have = got;
    }
}

/// One sealed question and its answer, with the share's id. Refusals become failures.
fn ask(url: &str, me: &[u8; 32], mut question: Value) -> Result<(Value, String), Failure> {
    let offline = |why: &str| Failure::Offline(why.to_string());
    let link = split(url).ok_or_else(|| offline("not a PadCraft link"))?;
    let id = seal::share_id(&link.secret);
    let key = seal::session(&link.secret, me, &link.owner).ok_or_else(|| offline("the link is damaged"))?;
    let nonce = padcraft_core::random_hex(16).map_err(|e| Failure::Offline(e.to_string()))?;
    question["ts"] = padcraft_core::now_ms().into();
    question["nonce"] = nonce.clone().into();
    let sealed = seal::seal(&key, id.as_bytes(), question.to_string().as_bytes()).map_err(|e| Failure::Offline(e.to_string()))?;
    let sent = [seal::public_key(me).as_slice(), &sealed].concat();
    let mut response = agent()
        .post(format!("{}/p/{id}", link.base))
        .header("Content-Type", "application/octet-stream")
        .send(&sent[..])
        .map_err(|e| Failure::Offline(e.to_string()))?;
    let mut data = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_REPLY)
        .read_to_end(&mut data)
        .map_err(|e| Failure::Offline(e.to_string()))?;
    // Only an answer sealed for this very question counts: anyone can send the rest.
    let context = format!("reply {id}");
    let value: Value = seal::open(&key, context.as_bytes(), &data)
        .and_then(|t| serde_json::from_slice(&t).ok())
        .filter(|v: &Value| v["echo"] == nonce.as_str())
        .ok_or_else(|| offline("no PadCraft answer at this link"))?;
    match value["state"].as_str() {
        Some("gone") => Err(Failure::Gone),
        Some("claimed") => Err(Failure::Claimed),
        Some("readonly") => Err(Failure::ReadOnly),
        Some("refused") => Err(Failure::Refused(value["why"].as_str().unwrap_or_default().chars().take(200).collect())),
        Some("clock") => Err(offline("the two computers' clocks are more than 15 minutes apart")),
        _ => Ok((value, id)),
    }
}

fn remote(url: &str, me: &[u8; 32], question: Value) -> Result<Remote, Failure> {
    let offline = |why: &str| Failure::Offline(why.to_string());
    let (value, id) = ask(url, me, question)?;
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
    let from: String = text("from").chars().take(60).collect();
    let write = value["write"].as_bool().unwrap_or(false);
    match value["state"].as_str() {
        Some("ok") => Ok(Remote {
            from,
            write,
            body: Some(value["body"].as_str().ok_or_else(|| offline("incomplete answer"))?.to_string()),
            locked: false,
            outcome: text("outcome"),
            note: text("note"),
        }),
        Some("locked") => Ok(Remote {
            from,
            write,
            body: value["sealed"]
                .as_str()
                .and_then(unhex)
                .and_then(|sealed| seal::open_for(me, id.as_bytes(), &sealed))
                .and_then(|text| String::from_utf8(text).ok()),
            locked: true,
            outcome: "locked".into(),
            note: String::new(),
        }),
        _ => Err(offline("the other computer could not answer")),
    }
}
