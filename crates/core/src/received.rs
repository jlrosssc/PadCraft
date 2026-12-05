//! Notes other people shared with you: the link, and the last text their computer sent.
//! They are kept apart from your own notes, so none of the note commands touch them.

use serde::{Deserialize, Serialize};

use crate::library::{MAX_ATTACHMENT, attachment_names, clean_name, is_image};
use crate::lock::{self, LockInfo};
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
    /// The owner's id for the note, which its attachment links carry.
    pub note: String,
    /// Files you added that the owner does not have yet.
    pub uploads: Vec<String>,
    /// Nothing received yet: the owner had it locked when you added it.
    pub waiting: bool,
    /// Your own password on your copy. `body` and `pending` are then kept only in `secret`.
    pub lock: Option<LockInfo>,
    pub secret: String,
    /// Locked, and not unlocked here: `body` and `pending` are empty.
    #[serde(skip)]
    pub concealed: bool,
}

#[derive(Serialize, Deserialize)]
struct Secret {
    body: String,
    pending: Option<Pending>,
}

impl Received {
    /// What to show: your waiting edit if there is one.
    pub fn text(&self) -> &str {
        self.pending.as_ref().map_or(&self.body, |p| &p.body)
    }

    pub fn title(&self) -> String {
        match &self.lock {
            Some(lock) => lock.title.clone(),
            None if self.waiting => "Shared note".into(),
            None => crate::markdown::title(self.text()),
        }
    }

    /// Fills in a locked copy's text.
    pub fn reveal(&mut self, password: &str) -> Result<()> {
        let Some(info) = &self.lock else { return Ok(()) };
        let plain = lock::decrypt(password, info, &self.secret)?;
        let secret: Secret = serde_json::from_str(&plain).map_err(|e| Error::Invalid(e.to_string()))?;
        self.body = secret.body;
        self.pending = secret.pending;
        self.concealed = false;
        Ok(())
    }

    /// Moves a locked copy's text back into `secret`.
    fn conceal(&mut self, password: &str) -> Result<()> {
        let secret = Secret {
            body: std::mem::take(&mut self.body),
            pending: self.pending.take(),
        };
        let title = crate::markdown::title(secret.pending.as_ref().map_or(&secret.body, |p| &p.body));
        let plain = serde_json::to_string(&secret).map_err(|e| Error::Invalid(e.to_string()))?;
        let (info, sealed) = lock::encrypt(password, &title, &plain)?;
        self.lock = Some(info);
        self.secret = sealed;
        Ok(())
    }
}

fn key(id: &str) -> String {
    format!("received:{id}")
}

impl Library {
    pub fn set_received_unlocked(&self, id: &str, password: Option<&str>) {
        self.set_unlocked(&key(id), password);
    }

    fn reveal_if_unlocked(&self, note: &mut Received) {
        if note.lock.is_some() {
            note.concealed = self.password(&key(&note.id)).is_none_or(|p| note.reveal(&p).is_err());
        }
    }

    /// Puts your own password on your copy of a shared note.
    pub fn lock_received(&self, id: &str, password: &str) -> Result<()> {
        let _guard = self.guard()?;
        let mut note = self.read_received(id)?;
        if note.lock.is_some() || note.waiting {
            return Err(Error::Invalid("that note cannot be locked now".into()));
        }
        if !attachment_names(note.text(), &note.note).is_empty() {
            return Err(Error::Invalid(
                "notes with attachments cannot be locked: the files would not be encrypted".into(),
            ));
        }
        note.conceal(password)?;
        self.write_received(&note)
    }

    /// Where a shared note's files are kept here.
    pub fn received_files(&self, id: &str) -> Option<std::path::PathBuf> {
        safe_name(id).then(|| self.root().join("received").join("files").join(id))
    }

    /// A file of a shared note, if it has arrived.
    pub fn received_attachment(&self, id: &str, name: &str) -> Option<std::path::PathBuf> {
        let path = self.received_files(id)?.join(safe_name(name).then_some(name)?);
        let real = path.canonicalize().ok()?;
        real.starts_with(self.root().canonicalize().ok()?.join("received").join("files"))
            .then_some(real)
    }

    /// Adds a file to a note shared with you, to be sent to its owner. Returns the Markdown that
    /// refers to it.
    pub fn attach_received(&self, id: &str, source: &std::path::Path) -> Result<String> {
        let note = self.read_received(id)?;
        if !note.write || note.waiting || note.note.is_empty() {
            return Err(Error::Invalid("files cannot be added to this note yet".into()));
        }
        if note.lock.is_some() {
            return Err(Error::Invalid("remove your lock before adding files: they would not be encrypted".into()));
        }
        let meta = std::fs::metadata(source)?;
        if !meta.is_file() || meta.len() > MAX_ATTACHMENT {
            return Err(Error::Invalid("attachments must be files of at most 25 MB".into()));
        }
        let original = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::Invalid("unnamed file".into()))?;
        // A few random characters, so it cannot meet one of the owner's names.
        let mut clean = clean_name(original);
        while clean.len() > 150 {
            clean.remove(0);
        }
        let name = format!("{}-{}", random_hex(3)?, clean.trim_start_matches('.'));
        let dir = self.received_files(id).ok_or(Error::NotFound)?;
        self.write_atomic(&dir.join(&name), &std::fs::read(source)?)?;
        self.update_received(id, |n| n.uploads.push(name.clone()))?;
        let image = is_image(&name);
        Ok(format!("{}[{name}](attachments/{}/{name})", if image { "!" } else { "" }, note.note))
    }

    /// Takes the lock off again. It must be unlocked.
    pub fn unlock_received_for_good(&self, id: &str) -> Result<()> {
        let _guard = self.guard()?;
        let mut note = self.read_received(id)?;
        self.reveal_if_unlocked(&mut note);
        if note.concealed {
            return Err(Error::WrongPassword);
        }
        note.lock = None;
        note.secret.clear();
        self.write_received(&note)
    }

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
            .map(|mut n| {
                self.reveal_if_unlocked(&mut n);
                n
            })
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
            ..Received::default()
        };
        self.write_received(&note)?;
        Ok(note)
    }

    /// Reads, changes and writes in one step. A removed note stays removed. A locked copy that
    /// is not unlocked keeps its text whatever `change` does to the empty fields.
    pub fn update_received(&self, id: &str, change: impl FnOnce(&mut Received)) -> Result<()> {
        let _guard = self.guard()?;
        let mut note = self.read_received(id)?;
        self.reveal_if_unlocked(&mut note);
        let before = note.clone();
        change(&mut note);
        if note == before {
            return Ok(());
        }
        if note.lock.is_some() {
            if note.concealed {
                note.body.clear();
                note.pending = None;
            } else {
                let password = self.password(&key(id)).ok_or(Error::WrongPassword)?;
                note.conceal(&password)?;
            }
        }
        self.write_received(&note)
    }

    pub fn remove_received(&self, id: &str) -> Result<()> {
        let _guard = self.guard()?;
        std::fs::remove_file(self.received_path(id)?)?;
        if let Some(files) = self.received_files(id) {
            let _ = std::fs::remove_dir_all(files);
        }
        Ok(())
    }
}
