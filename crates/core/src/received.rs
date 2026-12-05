//! Notes other people shared with you: the link, and the last text their computer sent.
//! They are kept apart from your own notes, so none of the note commands touch them.

use serde::{Deserialize, Serialize};

use crate::note::safe_name;
use crate::{Error, Library, Result, now_ms, random_hex};

/// An edit of yours that the owner's computer has not taken yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    /// The text the edit started from.
    pub base: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Received {
    #[serde(skip)]
    pub id: String,
    /// The share link.
    pub url: String,
    /// Who shared it, as they named themselves.
    pub from: String,
    pub write: bool,
    /// The owner's text as last seen.
    pub body: String,
    pub added: i64,
    pub modified: i64,
    pub pending: Option<Pending>,
}

impl Received {
    /// What to show: your waiting edit if there is one.
    pub fn text(&self) -> &str {
        self.pending.as_ref().map_or(&self.body, |p| &p.body)
    }
}

impl Library {
    /// Who you are to the owners of links you add: one key for this notes folder, so all the
    /// computers that sync it count as the same guest.
    pub fn identity(&self) -> Result<[u8; 32]> {
        let _guard = self.guard()?;
        let path = self.root().join("identity.key");
        match std::fs::read_to_string(&path) {
            // A damaged file is not replaced: a new key would lose every shared note.
            Ok(text) => crate::seal::unhex32(text.trim()).ok_or_else(|| Error::Invalid("identity.key is damaged".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let hex = random_hex(32)?;
                self.write_atomic(&path, hex.as_bytes())?;
                crate::seal::unhex32(&hex).ok_or_else(|| Error::Invalid("no key".into()))
            }
            Err(e) => Err(e.into()),
        }
    }

    fn received_path(&self, id: &str) -> Result<std::path::PathBuf> {
        if !safe_name(id) {
            return Err(Error::NotFound);
        }
        Ok(self.root().join("received").join(format!("{id}.json")))
    }

    fn write_received(&self, note: &Received) -> Result<()> {
        let json = serde_json::to_string_pretty(note).map_err(|e| Error::Invalid(e.to_string()))?;
        self.write_atomic(&self.received_path(&note.id)?, json.as_bytes())
    }

    fn read_received(&self, id: &str) -> Result<Received> {
        let text = std::fs::read_to_string(self.received_path(id)?)?;
        let mut note: Received = serde_json::from_str(&text).map_err(|e| Error::Invalid(e.to_string()))?;
        note.id = id.into();
        Ok(note)
    }

    pub fn received(&self) -> Vec<Received> {
        let Ok(dir) = std::fs::read_dir(self.root().join("received")) else {
            return Vec::new();
        };
        let mut out: Vec<Received> = dir
            .flatten()
            .filter_map(|e| self.read_received(e.file_name().to_str()?.strip_suffix(".json")?).ok())
            .collect();
        out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn add_received(&self, url: &str, from: &str, write: bool, body: &str) -> Result<Received> {
        let now = now_ms();
        let note = Received {
            id: random_hex(8)?,
            url: url.into(),
            from: from.into(),
            write,
            body: body.into(),
            added: now,
            modified: now,
            pending: None,
        };
        self.write_received(&note)?;
        Ok(note)
    }

    /// Reads, changes and writes in one step. A removed note stays removed.
    pub fn update_received(&self, id: &str, change: impl FnOnce(&mut Received)) -> Result<()> {
        let _guard = self.guard()?;
        let mut note = self.read_received(id)?;
        let before = note.clone();
        change(&mut note);
        if note != before {
            self.write_received(&note)?;
        }
        Ok(())
    }

    pub fn remove_received(&self, id: &str) -> Result<()> {
        let _guard = self.guard()?;
        Ok(std::fs::remove_file(self.received_path(id)?)?)
    }
}
