//! A note and its file format: a JSON header between two marker lines, then Markdown.

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

const OPEN: &str = "---padcraft\n";
const CLOSE: &str = "\n---\n";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub folder: Option<String>,
    pub pinned: bool,
    pub created: i64,
    pub modified: i64,
    /// When it was moved to Recently Deleted.
    pub trashed: Option<i64>,
    /// Present when the body is encrypted.
    pub lock: Option<crate::lock::LockInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// The file name without `.md`. A sync client's "conflicted copy" file is therefore a note of
    /// its own and nothing is hidden.
    pub id: String,
    pub meta: Meta,
    /// Markdown, or base64 ciphertext while locked.
    pub body: String,
}

impl Note {
    pub fn title(&self) -> String {
        if let Some(lock) = &self.meta.lock {
            return lock.title.clone();
        }
        crate::markdown::title(&self.body)
    }

    pub fn preview(&self) -> String {
        if self.meta.lock.is_some() {
            return "Locked".into();
        }
        crate::markdown::preview(&self.body)
    }

    pub fn is_locked(&self) -> bool {
        self.meta.lock.is_some()
    }

    /// A file a sync client made when two computers changed one note.
    pub fn is_sync_copy(&self) -> bool {
        !(self.id.len() == 16 && self.id.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    pub fn encode(&self) -> Result<String> {
        let header = serde_json::to_string(&self.meta).map_err(|e| Error::Invalid(e.to_string()))?;
        Ok(format!("{OPEN}{header}{CLOSE}{}", self.body))
    }

    /// Reads a note file. A plain Markdown file with no header is accepted as a note.
    pub fn decode(id: &str, text: &str) -> Result<Note> {
        let text = text.replace("\r\n", "\n");
        let Some(rest) = text.strip_prefix(OPEN) else {
            return Ok(Note {
                id: id.into(),
                meta: Meta::default(),
                body: text,
            });
        };
        let (header, body) = rest.split_once(CLOSE).ok_or_else(|| Error::Invalid("incomplete note header".into()))?;
        let meta = serde_json::from_str(header).map_err(|e| Error::Invalid(format!("bad note header: {e}")))?;
        Ok(Note {
            id: id.into(),
            meta,
            body: body.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    #[serde(skip)]
    pub id: String,
    pub name: String,
}

/// Ids become file names, so they may not name anything outside their directory.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.starts_with('.') && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}
