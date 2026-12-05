//! Share links for people outside the sync account. A record lives in the library, so any of your
//! computers that runs the share server honours the same links, and revoking one syncs too.

use serde::{Deserialize, Serialize};

use crate::{Error, Library, Result};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    /// 256 random bits. Whoever has the link has the access.
    #[serde(skip)]
    pub token: String,
    pub note: String,
    pub write: bool,
    /// Who it was made for; shown only to you.
    #[serde(default)]
    pub label: String,
    /// Your name, shown to the person who adds the link.
    #[serde(default)]
    pub from: String,
    pub created: i64,
    #[serde(default)]
    pub expires: Option<i64>,
}

impl Share {
    pub fn expired(&self) -> bool {
        self.expires.is_some_and(|t| t <= crate::now_ms())
    }
}

fn valid_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a token leads to. `Gone` is only said when it is certain, because the person who added
/// the link then deletes their copy; anything doubtful is `Unavailable`.
#[derive(Debug)]
pub enum Lookup {
    Found(Box<(Share, crate::Note)>),
    Gone,
    Unavailable,
}

impl Library {
    pub fn lookup_share(&self, token: &str) -> Lookup {
        if !valid_token(token) {
            return Lookup::Gone;
        }
        // A folder that is not there says nothing about any one link.
        if !self.root().join("shares").is_dir() || !self.root().join("notes").is_dir() {
            return Lookup::Unavailable;
        }
        let text = match std::fs::read_to_string(self.root().join("shares").join(format!("{token}.json"))) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Lookup::Gone,
            Err(_) => return Lookup::Unavailable,
        };
        let Ok(mut share) = serde_json::from_str::<Share>(&text) else {
            return Lookup::Unavailable;
        };
        share.token = token.into();
        if share.expired() {
            return Lookup::Gone;
        }
        match self.read(&share.note) {
            Ok(note) if note.is_locked() || note.meta.trashed.is_some() => Lookup::Gone,
            Ok(note) => Lookup::Found(Box::new((share, note))),
            Err(Error::NotFound) => Lookup::Gone,
            Err(_) => Lookup::Unavailable,
        }
    }

    pub fn create_share(&self, note: &str, write: bool, label: &str, days: Option<u32>) -> Result<Share> {
        let target = self.read(note)?;
        if target.is_locked() {
            return Err(Error::Invalid("a locked note cannot be shared".into()));
        }
        if target.meta.trashed.is_some() {
            return Err(Error::Invalid("a deleted note cannot be shared".into()));
        }
        let created = crate::now_ms();
        let share = Share {
            token: crate::random_hex(32)?,
            note: note.into(),
            write,
            label: label.into(),
            from: crate::config::Config::load().display_name(),
            created,
            expires: days.map(|d| created + i64::from(d) * 86_400_000),
        };
        let json = serde_json::to_string_pretty(&share).map_err(|e| Error::Invalid(e.to_string()))?;
        self.write_atomic(&self.root().join("shares").join(format!("{}.json", share.token)), json.as_bytes())?;
        Ok(share)
    }

    /// The share for a token, if it exists and has not expired.
    pub fn share(&self, token: &str) -> Option<Share> {
        if !valid_token(token) {
            return None;
        }
        let text = std::fs::read_to_string(self.root().join("shares").join(format!("{token}.json"))).ok()?;
        let mut share: Share = serde_json::from_str(&text).ok()?;
        share.token = token.into();
        (!share.expired()).then_some(share)
    }

    pub fn shares(&self) -> Vec<Share> {
        let Ok(dir) = std::fs::read_dir(self.root().join("shares")) else {
            return Vec::new();
        };
        let mut out: Vec<Share> = dir
            .flatten()
            .filter_map(|e| self.share(e.file_name().to_str()?.strip_suffix(".json")?))
            .collect();
        out.sort_by_key(|s| s.created);
        out
    }

    pub fn revoke_share(&self, token: &str) -> Result<()> {
        if !valid_token(token) {
            return Err(Error::NotFound);
        }
        Ok(std::fs::remove_file(self.root().join("shares").join(format!("{token}.json")))?)
    }
}
