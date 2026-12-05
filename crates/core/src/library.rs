//! The library: a folder of plain files that any sync client can mirror.
//!
//! ```text
//! notes/<id>.md              one note per file
//! folders/<id>.json          one folder per file
//! attachments/<id>/<name>    files added to a note
//! shares/<token>.json        web share links
//! appshares/<token>.json     encrypted links for another PadCraft
//! identity.key               this folder's key as a guest
//! received/<id>.json         notes other people shared with you, and their last known text
//! history/<id>/<time>.md     earlier versions, kept before a merge or an outsider's edit
//! ```
//!
//! One file per thing means two computers changing different notes never collide. When they change
//! the same note, [`Library::save`] merges against the version the editor started from.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::note::{Folder, Meta, Note, safe_name};
use crate::{Error, Result, now_ms, random_hex};

pub const TRASH_DAYS: i64 = 30;
pub const MAX_ATTACHMENT: u64 = 25 * 1024 * 1024;
const HISTORY_KEPT: usize = 20;
const MAX_NOTE_ATTACHMENTS: u64 = 200 * 1024 * 1024;

/// Notes already read, with the size and time of the file each came from.
pub type NoteCache = std::collections::HashMap<String, ((u64, Option<SystemTime>), Note)>;

#[derive(Debug)]
pub enum SaveOutcome {
    /// Written as given.
    Saved(Note),
    /// Someone else had changed it; both sets of changes are in the result.
    Merged(Note),
    /// The changes overlap. `current` is what is on disk; yours are in the note `copy`.
    Conflict { current: Note, copy: Note },
}

impl SaveOutcome {
    pub fn note(&self) -> &Note {
        match self {
            SaveOutcome::Saved(n) | SaveOutcome::Merged(n) => n,
            SaveOutcome::Conflict { current, .. } => current,
        }
    }
}

/// Passwords of the notes unlocked right now, kept in memory only and shared by every clone of a
/// library, so that the share server can use them. Never printed.
#[derive(Clone, Default)]
pub(crate) struct Unlocked(std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>);

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unlocked")
    }
}

#[derive(Clone, Debug)]
pub struct Library {
    root: PathBuf,
    unlocked: Unlocked,
}

impl Library {
    pub fn open(root: impl Into<PathBuf>) -> Result<Library> {
        let root = root.into();
        for sub in ["notes", "folders", "attachments", "shares", "appshares", "history", "received"] {
            fs::create_dir_all(root.join(sub))?;
        }
        Ok(Library {
            root,
            unlocked: Unlocked::default(),
        })
    }

    /// Notes this app has unlocked: `Some` password while it is, `None` once locked again.
    pub fn set_unlocked(&self, id: &str, password: Option<&str>) {
        let mut map = self.unlocked.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match password {
            Some(p) => map.insert(id.into(), p.into()),
            None => map.remove(id),
        };
    }

    pub fn password(&self, id: &str) -> Option<String> {
        self.unlocked.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(id).cloned()
    }

    /// A guest's change to a locked note you have unlocked. `Ok(None)` if the password no longer
    /// opens it. The returned text is what the note now says.
    pub fn save_locked(&self, id: &str, password: &str, base: &str, text: &str) -> Result<Option<(&'static str, String)>> {
        let _guard = self.guard()?;
        let disk = self.read(id)?;
        let Some(info) = &disk.meta.lock else { return Ok(None) };
        let Ok(current) = crate::lock::decrypt(password, info, &disk.body) else {
            return Ok(None);
        };
        let (merged, outcome) = if current == base || current == text {
            (Some(text.to_string()), "saved")
        } else {
            (merge(base, text, &current), "merged")
        };
        let sealed = |body: &str| -> Result<Note> {
            let (info, cipher) = crate::lock::encrypt(password, &crate::markdown::title(body), body)?;
            let mut note = disk.clone();
            note.meta.lock = Some(info);
            note.meta.modified = now_ms();
            note.body = cipher;
            Ok(note)
        };
        match merged {
            Some(body) => {
                if body != current {
                    self.keep_history(&disk)?;
                    self.write(&sealed(&body)?)?;
                }
                Ok(Some((outcome, body)))
            }
            None => {
                let mut copy = sealed(text)?;
                copy.id = random_hex(8)?;
                if let Some(lock) = &mut copy.meta.lock {
                    lock.title.push_str(" (conflicted copy)");
                }
                self.write(&copy)?;
                Ok(Some(("conflict", current)))
            }
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Writes through a hidden temporary file so a sync client never sees half a file.
    pub(crate) fn write_atomic(&self, path: &Path, data: &[u8]) -> Result<()> {
        let parent = path.parent().ok_or_else(|| Error::Invalid("bad path".into()))?;
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(".tmp-{}", random_hex(6)?));
        let mut unsynced = false;
        let done = fs::File::create(&tmp)
            .and_then(|mut f| {
                f.write_all(data)?;
                match f.sync_all() {
                    Err(e) if cannot_sync(&e) => unsynced = true,
                    other => other?,
                }
                Ok(())
            })
            .and_then(|()| fs::rename(&tmp, path))
            // Without the flush, at least see that all of it is there.
            .and_then(|()| {
                if unsynced && fs::metadata(path)?.len() != data.len() as u64 {
                    return Err(std::io::Error::other("the file did not arrive complete"));
                }
                Ok(())
            });
        if done.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        Ok(done?)
    }

    /// Serialises read-modify-write between the app, the CLI and the share server on this computer.
    pub(crate) fn guard(&self) -> Result<fs::File> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.root.canonicalize().unwrap_or_else(|_| self.root.clone()).hash(&mut h);
        let dir = crate::config::config_dir().join("locks");
        fs::create_dir_all(&dir)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{:016x}", h.finish())))?;
        file.lock()?;
        Ok(file)
    }

    fn note_path(&self, id: &str) -> Result<PathBuf> {
        if !safe_name(id) {
            return Err(Error::NotFound);
        }
        Ok(self.root.join("notes").join(format!("{id}.md")))
    }

    pub fn read(&self, id: &str) -> Result<Note> {
        let path = self.note_path(id)?;
        let mut note = Note::decode(id, &fs::read_to_string(&path)?)?;
        if note.meta.modified == 0 {
            // A plain Markdown file dropped into the folder: take its time from the file.
            let ms = fs::metadata(&path)?
                .modified()?
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
            note.meta.modified = ms;
            note.meta.created = ms;
        }
        Ok(note)
    }

    /// Writes a note as it is, without merging: for a note that is new.
    pub fn put(&self, note: &Note) -> Result<()> {
        self.write(note)
    }

    fn write(&self, note: &Note) -> Result<()> {
        self.write_atomic(&self.note_path(&note.id)?, note.encode()?.as_bytes())
    }

    /// Every note, deleted ones included, and a message for each file that could not be read.
    pub fn notes(&self) -> Result<(Vec<Note>, Vec<String>)> {
        let mut notes = Vec::new();
        let mut problems = Vec::new();
        for entry in fs::read_dir(self.root.join("notes"))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".md").filter(|id| safe_name(id)) else {
                continue;
            };
            match self.read(id) {
                Ok(n) => notes.push(n),
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        notes.sort_by(|a, b| b.meta.modified.cmp(&a.meta.modified).then_with(|| a.id.cmp(&b.id)));
        Ok((notes, problems))
    }

    /// Like [`Library::notes`], but reads only the files whose size or time changed since the
    /// last call with the same cache. On a slow folder, reading is what costs.
    pub fn notes_cached(&self, cache: &mut NoteCache) -> Result<(Vec<Note>, Vec<String>)> {
        let mut notes = Vec::new();
        let mut problems = Vec::new();
        let mut seen = NoteCache::new();
        for entry in fs::read_dir(self.root.join("notes"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".md").filter(|id| safe_name(id)) else {
                continue;
            };
            let stamp = entry.metadata().ok().map(|m| (m.len(), m.modified().ok()));
            let known = cache.remove(id).filter(|(old, _)| Some(*old) == stamp);
            match known.map_or_else(|| self.read(id), |(_, note)| Ok(note)) {
                Ok(note) => {
                    if let Some(stamp) = stamp {
                        seen.insert(id.to_string(), (stamp, note.clone()));
                    }
                    notes.push(note);
                }
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        *cache = seen;
        notes.sort_by(|a, b| b.meta.modified.cmp(&a.meta.modified).then_with(|| a.id.cmp(&b.id)));
        Ok((notes, problems))
    }

    /// Changes whenever a file in the library changes, so a running app can notice synced edits.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut items = Vec::new();
        for sub in ["notes", "folders", "shares", "appshares", "received"] {
            for e in fs::read_dir(self.root.join(sub)).into_iter().flatten().flatten() {
                if let Ok(m) = e.metadata() {
                    items.push((e.path(), m.len(), m.modified().ok()));
                }
            }
        }
        items.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        items.hash(&mut h);
        h.finish()
    }

    pub fn create(&self, body: &str, folder: Option<&str>) -> Result<Note> {
        let now = now_ms();
        let note = Note {
            id: random_hex(8)?,
            meta: Meta {
                folder: folder.map(Into::into),
                created: now,
                modified: now,
                ..Meta::default()
            },
            body: body.into(),
        };
        self.write(&note)?;
        Ok(note)
    }

    /// Saves `new`, which was edited from `base`. Changes made on disk since `base` are kept.
    pub fn save(&self, base: &Note, new: &Note) -> Result<SaveOutcome> {
        let _guard = self.guard()?;
        let mut out = new.clone();
        out.meta.modified = if new.body == base.body { base.meta.modified } else { now_ms() };
        let disk = match self.read(&new.id) {
            Ok(d) => d,
            // Removed elsewhere while being edited: keep the person's work.
            Err(Error::NotFound) => {
                self.write(&out)?;
                return Ok(SaveOutcome::Saved(out));
            }
            Err(e) => return Err(e),
        };
        if disk == *base {
            self.write(&out)?;
            return Ok(SaveOutcome::Saved(out));
        }

        // Header fields: ours where we changed them, theirs otherwise.
        macro_rules! pick {
            ($f:ident) => {
                if new.meta.$f == base.meta.$f {
                    out.meta.$f = disk.meta.$f.clone();
                }
            };
        }
        pick!(folder);
        pick!(pinned);
        pick!(trashed);
        out.meta.modified = out.meta.modified.max(disk.meta.modified);

        let merged = if new.body == base.body && new.meta.lock == base.meta.lock {
            out.meta.lock = disk.meta.lock.clone();
            Some(disk.body.clone())
        } else if (disk.body == base.body && disk.meta.lock == base.meta.lock) || (disk.body == new.body && disk.meta.lock == new.meta.lock) {
            Some(new.body.clone())
        } else if base.is_locked() || new.is_locked() || disk.is_locked() {
            // Ciphertext cannot be merged line by line.
            None
        } else {
            merge(&base.body, &new.body, &disk.body)
        };

        match merged {
            Some(body) => {
                out.body = body;
                self.keep_history(&disk)?;
                self.write(&out)?;
                Ok(SaveOutcome::Merged(out))
            }
            None => {
                let mut copy = new.clone();
                copy.id = random_hex(8)?;
                copy.meta.modified = now_ms();
                match &mut copy.meta.lock {
                    Some(lock) => lock.title.push_str(" (conflicted copy)"),
                    None => copy.body = format!("{} (conflicted copy)\n\n{}", copy.title(), copy.body),
                }
                self.write(&copy)?;
                Ok(SaveOutcome::Conflict { current: disk, copy })
            }
        }
    }

    /// Reads, changes and writes a note in one step.
    pub fn update(&self, id: &str, change: impl FnOnce(&mut Note)) -> Result<Note> {
        let _guard = self.guard()?;
        let mut note = self.read(id)?;
        let before = note.clone();
        change(&mut note);
        if note.body != before.body {
            note.meta.modified = now_ms();
        }
        self.write(&note)?;
        Ok(note)
    }

    pub fn trash(&self, id: &str) -> Result<Note> {
        self.update(id, |n| {
            n.meta.trashed = Some(now_ms());
            n.meta.pinned = false;
        })
    }

    pub fn restore(&self, id: &str) -> Result<Note> {
        self.update(id, |n| n.meta.trashed = None)
    }

    /// Deletes a note for good, with its share links.
    pub fn purge(&self, id: &str) -> Result<()> {
        fs::remove_file(self.note_path(id)?)?;
        for share in self.shares().into_iter().filter(|s| s.note == id) {
            self.revoke_share(&share.token)?;
        }
        let used = format!("attachments/{id}/");
        if !self.notes()?.0.iter().any(|n| n.body.contains(&used)) {
            let _ = fs::remove_dir_all(self.root.join("attachments").join(id));
        }
        let _ = fs::remove_dir_all(self.root.join("history").join(id));
        Ok(())
    }

    /// Removes notes that have been in Recently Deleted for more than [`TRASH_DAYS`].
    pub fn purge_expired(&self) -> Result<usize> {
        let cutoff = now_ms() - TRASH_DAYS * 86_400_000;
        let old: Vec<String> = self
            .notes()?
            .0
            .into_iter()
            .filter(|n| n.meta.trashed.is_some_and(|t| t < cutoff))
            .map(|n| n.id)
            .collect();
        for id in &old {
            self.purge(id)?;
        }
        Ok(old.len())
    }

    pub fn folders(&self) -> Vec<Folder> {
        let mut out: Vec<Folder> = fs::read_dir(self.root.join("folders"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_str()?.strip_suffix(".json")?.to_string();
                let mut f: Folder = serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok()?;
                f.id = id;
                Some(f)
            })
            .collect();
        out.sort_by_key(|f| (f.name.to_lowercase(), f.id.clone()));
        out
    }

    pub fn put_folder(&self, folder: &Folder) -> Result<()> {
        if !safe_name(&folder.id) {
            return Err(Error::NotFound);
        }
        let json = serde_json::to_string(folder).map_err(|e| Error::Invalid(e.to_string()))?;
        self.write_atomic(&self.root.join("folders").join(format!("{}.json", folder.id)), json.as_bytes())
    }

    pub fn create_folder(&self, name: &str) -> Result<Folder> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("the folder needs a name".into()));
        }
        let folder = Folder {
            id: random_hex(8)?,
            name: name.into(),
        };
        self.put_folder(&folder)?;
        Ok(folder)
    }

    pub fn rename_folder(&self, id: &str, name: &str) -> Result<()> {
        if name.trim().is_empty() {
            return Err(Error::Invalid("the folder needs a name".into()));
        }
        if !self.folders().iter().any(|f| f.id == id) {
            return Err(Error::NotFound);
        }
        self.put_folder(&Folder {
            id: id.into(),
            name: name.trim().into(),
        })
    }

    /// Removes a folder; its notes go to Recently Deleted.
    pub fn delete_folder(&self, id: &str) -> Result<()> {
        if !self.folders().iter().any(|f| f.id == id) {
            return Err(Error::NotFound);
        }
        for note in self.notes()?.0 {
            if note.meta.folder.as_deref() == Some(id) {
                self.update(&note.id, |n| {
                    n.meta.folder = None;
                    n.meta.trashed.get_or_insert_with(now_ms);
                })?;
            }
        }
        fs::remove_file(self.root.join("folders").join(format!("{id}.json")))?;
        Ok(())
    }

    /// Copies a file into the note's attachments. Returns the Markdown that refers to it.
    pub fn attach(&self, id: &str, source: &Path) -> Result<String> {
        if self.read(id)?.is_locked() {
            return Err(Error::Invalid("unlock the note before adding files".into()));
        }
        let meta = fs::metadata(source)?;
        if !meta.is_file() || meta.len() > MAX_ATTACHMENT {
            return Err(Error::Invalid("attachments must be files of at most 25 MB".into()));
        }
        let original = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::Invalid("unnamed file".into()))?;
        let clean = clean_name(original);
        let dir = self.root.join("attachments").join(id);
        fs::create_dir_all(&dir)?;
        let mut name = clean.clone();
        let mut n = 2;
        while dir.join(&name).exists() {
            name = format!("{n}-{clean}");
            n += 1;
        }
        self.write_atomic(&dir.join(&name), &fs::read(source)?)?;
        let image = is_image(&name);
        Ok(format!("{}[{name}](attachments/{id}/{name})", if image { "!" } else { "" }))
    }

    /// The file behind `attachments/<id>/<name>`, if both parts are plain names.
    pub fn attachment(&self, id: &str, name: &str) -> Option<PathBuf> {
        if !safe_name(id) || !safe_name(name) {
            return None;
        }
        let path = self.root.join("attachments").join(id).join(name);
        // A link planted in a shared sync folder must not reach outside the library.
        let real = path.canonicalize().ok()?;
        real.starts_with(self.root.canonicalize().ok()?.join("attachments")).then_some(real)
    }

    /// One piece of a file a guest is adding to a note. It is gathered in a hidden file and takes
    /// its name only when all `size` bytes are there. Returns how many have arrived; a piece that
    /// does not start there is ignored. Nothing already there is ever replaced.
    pub fn receive_attachment(&self, note: &str, name: &str, offset: u64, size: u64, data: &[u8]) -> Result<u64> {
        let invalid = |m: &str| Error::Invalid(m.into());
        if !safe_name(note) || !safe_name(name) || clean_name(name) != name || name.len() > 180 {
            return Err(invalid("bad file name"));
        }
        if size > MAX_ATTACHMENT || offset.saturating_add(data.len() as u64) > size {
            return Err(invalid("attachments must be files of at most 25 MB"));
        }
        let _guard = self.guard()?;
        let dir = self.root.join("attachments").join(note);
        fs::create_dir_all(&dir)?;
        let done = dir.join(name);
        if let Ok(m) = fs::metadata(&done) {
            return if m.len() == size {
                Ok(size)
            } else {
                Err(invalid("a file of that name is already there"))
            };
        }
        // A cap on what outsiders can fill the folder with.
        let used: u64 = fs::read_dir(&dir)?.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
        if used.saturating_add(data.len() as u64) > MAX_NOTE_ATTACHMENTS {
            return Err(invalid("this note has no room for more files"));
        }
        let part = dir.join(format!(".tmp-part-{name}"));
        let mut have = fs::metadata(&part).map_or(0, |m| m.len());
        if offset == 0 {
            have = 0;
        }
        if offset != have {
            return Ok(have);
        }
        let mut file = fs::OpenOptions::new().create(true).write(true).truncate(offset == 0).open(&part)?;
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset))?;
        file.write_all(data)?;
        drop(file);
        let have = offset + data.len() as u64;
        if have == size {
            fs::rename(&part, &done)?;
        }
        Ok(have)
    }

    /// Keeps a copy of a version that is about to be replaced.
    pub fn keep_history(&self, note: &Note) -> Result<()> {
        let dir = self.root.join("history").join(&note.id);
        self.write_atomic(&dir.join(format!("{}-{}.md", now_ms(), random_hex(2)?)), note.encode()?.as_bytes())?;
        let mut old: Vec<PathBuf> = fs::read_dir(&dir)?.flatten().map(|e| e.path()).collect();
        old.sort();
        let extra = old.len().saturating_sub(HISTORY_KEPT);
        for path in old.into_iter().take(extra) {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }

    /// Notes containing every word of `query`. A locked note is matched on its title only.
    pub fn search<'a>(notes: &'a [Note], query: &str) -> Vec<&'a Note> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        notes
            .iter()
            .filter(|n| {
                let hay = if n.is_locked() { n.title() } else { n.body.clone() }.to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .collect()
    }

    /// Copies notes, folders and attachments into another library, never overwriting a file that
    /// has something in it.
    pub fn copy_into(&self, other: &Library) -> Result<()> {
        fn copy(from: &Path, to: &Path, dest: &Library) -> Result<()> {
            fs::create_dir_all(to)?;
            for e in fs::read_dir(from)? {
                let e = e?;
                let target = to.join(e.file_name());
                if e.file_type()?.is_dir() {
                    copy(&e.path(), &target, dest)?;
                } else if e.file_type()?.is_file() {
                    copy_file(&e.path(), &target, dest)?;
                }
            }
            Ok(())
        }
        for sub in ["notes", "folders", "attachments", "history", "received"] {
            copy(&self.root.join(sub), &other.root.join(sub), other)?;
        }
        // Without it, notes shared with you would see a stranger.
        if self.root.join("identity.key").is_file() {
            copy_file(&self.root.join("identity.key"), &other.root.join("identity.key"), other)?;
        }
        Ok(())
    }
}

/// Some network volumes (WebDAV on a Mac) refuse the request to flush a file to disk.
fn cannot_sync(e: &std::io::Error) -> bool {
    // "Inappropriate ioctl for device", and "operation not supported" as macOS numbers it.
    e.kind() == std::io::ErrorKind::Unsupported
        || (cfg!(unix) && e.raw_os_error() == Some(25))
        || (cfg!(target_os = "macos") && matches!(e.raw_os_error(), Some(45 | 102)))
}

/// Copies by reading and writing: the system's own file copy has left empty files on network
/// drives. An empty file already there counts as missing, so a failed copy can be repeated.
fn copy_file(from: &Path, to: &Path, dest: &Library) -> Result<()> {
    if fs::metadata(to).is_ok_and(|m| m.len() > 0) {
        return Ok(());
    }
    let data = fs::read(from)?;
    dest.write_atomic(to, &data)?;
    if fs::metadata(to)?.len() != data.len() as u64 {
        return Err(Error::Invalid(format!("{} did not arrive complete", to.display())));
    }
    Ok(())
}

/// Only characters that need no escaping in Markdown or in a web address.
pub fn clean_name(original: &str) -> String {
    let clean: String = original
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' })
        .collect();
    let clean = clean.trim_start_matches('.');
    if clean.is_empty() { "file".into() } else { clean.into() }
}

/// The names of the files of note `id` that `text` refers to.
pub fn attachment_names(text: &str, id: &str) -> Vec<String> {
    let mut names: Vec<String> = text
        .split(&format!("](attachments/{id}/"))
        .skip(1)
        .filter_map(|s| s.split_once(')'))
        .map(|(name, _)| name.to_string())
        .filter(|name| safe_name(name))
        .collect();
    names.sort();
    names.dedup();
    names
}

pub fn is_image(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| lower.ends_with(e))
}

/// Three-way line merge; `None` when both sides changed the same lines.
fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    // A final newline on every side keeps an appended line from reading as an edit of the last one.
    let nl = |s: &str| format!("{s}\n");
    let mut out = diffy::merge(&nl(base), &nl(ours), &nl(theirs)).ok()?;
    out.pop();
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(unix)]
    fn only_a_refused_flush_is_forgiven() {
        let error = std::io::Error::from_raw_os_error;
        assert!(super::cannot_sync(&error(25)));
        // A full disk or a failed device still counts.
        assert!(!super::cannot_sync(&error(28)) && !super::cannot_sync(&error(5)));
    }
}
