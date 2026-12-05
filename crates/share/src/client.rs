//! The other end: reading and saving a note someone else shared, through its link.

use std::io::Read;
use std::time::Duration;

const MAX_REPLY: u64 = 8 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub struct Remote {
    pub from: String,
    pub write: bool,
    pub body: String,
    /// "read", "saved", "merged" or "conflict".
    pub outcome: String,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The owner's PadCraft says the share has ended.
    Gone,
    /// The share no longer allows writing.
    ReadOnly,
    /// No clear answer; try again later.
    Offline(String),
}

/// A pasted link in its plain form, `http(s)://host/s/<token>`.
pub fn parse_link(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let text = text.strip_suffix("/edit").unwrap_or(text);
    let (base, token) = text.rsplit_once("/s/")?;
    let host = base.strip_prefix("https://").or_else(|| base.strip_prefix("http://"))?;
    let good = !host.is_empty() && !base.contains(char::is_whitespace) && token.len() == 64 && token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    good.then(|| text.to_string())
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

pub fn fetch(url: &str) -> Result<Remote, Failure> {
    answer(agent().get(format!("{url}/api")).call())
}

pub fn push(url: &str, base: &str, body: &str) -> Result<Remote, Failure> {
    let sent = serde_json::json!({"base": base, "body": body}).to_string();
    answer(agent().post(format!("{url}/api")).header("Content-Type", "application/json").send(sent))
}

fn answer(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Remote, Failure> {
    let offline = |why: &str| Failure::Offline(why.to_string());
    let mut response = response.map_err(|e| Failure::Offline(e.to_string()))?;
    let status = response.status().as_u16();
    let mut data = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_REPLY)
        .read_to_end(&mut data)
        .map_err(|e| Failure::Offline(e.to_string()))?;
    // Only PadCraft's own words count: a proxy or another program on that address proves nothing.
    let value: serde_json::Value = serde_json::from_slice(&data).map_err(|_| offline("no PadCraft answer at this link"))?;
    if value.get("padcraft").and_then(serde_json::Value::as_i64) != Some(1) {
        return Err(offline("no PadCraft answer at this link"));
    }
    match status {
        200 => Ok(Remote {
            from: value["from"].as_str().unwrap_or_default().chars().take(60).collect(),
            write: value["write"].as_bool().unwrap_or(false),
            body: value["body"].as_str().ok_or_else(|| offline("incomplete answer"))?.to_string(),
            outcome: value["outcome"].as_str().unwrap_or_default().to_string(),
        }),
        410 if value["gone"].as_bool() == Some(true) => Err(Failure::Gone),
        403 => Err(Failure::ReadOnly),
        _ => Err(offline("the other computer could not answer")),
    }
}
