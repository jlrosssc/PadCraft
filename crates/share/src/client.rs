//! The other end: reading and saving a note someone else shared, through its PadCraft link.
//! Everything sent and received is sealed; see [`padcraft_core::seal`].

use std::io::Read;
use std::time::Duration;

use padcraft_core::seal;
use serde_json::{Value, json};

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
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The owner's PadCraft says the share has ended.
    Gone,
    /// Someone else used the link first.
    Claimed,
    /// The share no longer allows writing.
    ReadOnly,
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
    ask(url, me, json!({}))
}

pub fn push(url: &str, me: &[u8; 32], base: &str, body: &str) -> Result<Remote, Failure> {
    ask(url, me, json!({"base": base, "body": body}))
}

fn ask(url: &str, me: &[u8; 32], mut question: Value) -> Result<Remote, Failure> {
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
        Some("ok") => Ok(Remote {
            from: value["from"].as_str().unwrap_or_default().chars().take(60).collect(),
            write: value["write"].as_bool().unwrap_or(false),
            body: Some(value["body"].as_str().ok_or_else(|| offline("incomplete answer"))?.to_string()),
            locked: false,
            outcome: value["outcome"].as_str().unwrap_or_default().to_string(),
        }),
        Some("locked") => Ok(Remote {
            from: value["from"].as_str().unwrap_or_default().chars().take(60).collect(),
            write: value["write"].as_bool().unwrap_or(false),
            body: value["sealed"]
                .as_str()
                .and_then(unhex)
                .and_then(|sealed| seal::open_for(me, id.as_bytes(), &sealed))
                .and_then(|text| String::from_utf8(text).ok()),
            locked: true,
            outcome: "locked".into(),
        }),
        Some("gone") => Err(Failure::Gone),
        Some("claimed") => Err(Failure::Claimed),
        Some("readonly") => Err(Failure::ReadOnly),
        Some("clock") => Err(offline("the two computers' clocks are more than 15 minutes apart")),
        _ => Err(offline("the other computer could not answer")),
    }
}
