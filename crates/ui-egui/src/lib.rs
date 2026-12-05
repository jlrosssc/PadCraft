//! PadCraft's window: folders, the note list and the editor.

mod dialogs;
mod editor;
mod guest;
mod store;
mod updates;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local};
use egui::{Context, Key, Modifiers, RichText, Ui};
use padcraft_core::config::Config;
use padcraft_core::markdown::{self, LineStyle};
use padcraft_core::received::{Pending, Received};
use padcraft_core::{Folder, Library, Note, SaveOutcome, lock};

use dialogs::Dialog;
use padcraft_core::share::Share;
use store::{Event, Picture, Store};

const AUTOSAVE: Duration = Duration::from_millis(700);
const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq)]
enum View {
    All,
    Folder(String),
    Tag(String),
    Trash,
}

struct Open {
    /// The version on disk that `text` was edited from.
    base: Note,
    text: String,
    /// Set while a locked note is unlocked.
    password: Option<String>,
    /// Edited since the last save was sent.
    changed: Option<Instant>,
    /// The version being written right now.
    sending: Option<Note>,
    /// Do not try again before this, after a failed save.
    retry: Option<Instant>,
    /// Made in this session; discarded if left empty.
    fresh: bool,
}

impl Open {
    fn new(base: Note, fresh: bool) -> Open {
        let text = if base.is_locked() { String::new() } else { base.body.clone() };
        Open {
            base,
            text,
            password: None,
            changed: None,
            sending: None,
            retry: None,
            fresh,
        }
    }

    fn needs_password(&self) -> bool {
        self.base.is_locked() && self.password.is_none()
    }

    fn unsaved(&self) -> bool {
        self.changed.is_some() || self.sending.is_some()
    }

    /// Shows `note` as it is now on disk. Only for a document with nothing unsaved.
    fn follow(&mut self, note: Note) {
        match (&self.password, &note.meta.lock) {
            (Some(password), Some(info)) => match lock::decrypt(password, info, &note.body) {
                Ok(text) => self.text = text,
                Err(_) => {
                    self.password = None;
                    self.text.clear();
                }
            },
            (_, None) => {
                self.password = None;
                self.text.clone_from(&note.body);
            }
            (None, Some(_)) => self.text.clear(),
        }
        self.base = note;
    }
}

/// A note shared with you, on screen.
struct Theirs {
    id: String,
    text: String,
    /// The text before the unsaved typing.
    base: String,
    changed: Option<Instant>,
    /// Set while your own lock on it is open.
    password: Option<String>,
}

enum Thumb {
    Loading,
    Ready(egui::TextureHandle),
    File,
    Missing,
}

pub struct PadCraft {
    config: Config,
    store: Store,
    /// For the share server, once the folder has opened.
    library: Option<Library>,
    loaded: bool,
    slow: bool,
    notes: Vec<Note>,
    folders: Vec<Folder>,
    shares: Vec<Share>,
    received: Vec<Received>,
    /// Whether each shared note's owner answered last time. Absent: not asked yet.
    online: HashMap<String, guest::Status>,
    guest: Option<guest::Guest>,
    theirs: Option<Theirs>,
    /// A shared note just added, to be opened once it is listed.
    wanted: Option<String>,
    /// The link just made, so the window can say what to do with it.
    just_shared: Option<String>,
    share_edit: Option<dialogs::ShareEdit>,
    view: View,
    search: String,
    open: Option<Open>,
    /// Notes left while still being saved.
    closing: Vec<Open>,
    quitting: bool,
    unlock: String,
    dialog: Option<Dialog>,
    server: Option<padcraft_share::Server>,
    status: String,
    problems: Vec<String>,
    thumbs: HashMap<(String, String), Thumb>,
    focus_editor: bool,
    updates: updates::Updates,
    /// The folder last described in Settings, and the answer once it has come.
    described: Option<(PathBuf, Arc<OnceLock<String>>)>,
    ctx: Context,
}

impl PadCraft {
    pub fn new(ctx: &Context, config: Config) -> PadCraft {
        apply_theme(ctx, &config.theme);
        PadCraft {
            store: Store::open(ctx, config.library.clone(), None),
            config,
            library: None,
            loaded: false,
            slow: false,
            notes: Vec::new(),
            folders: Vec::new(),
            shares: Vec::new(),
            received: Vec::new(),
            online: HashMap::new(),
            guest: None,
            theirs: None,
            wanted: None,
            just_shared: None,
            share_edit: None,
            view: View::All,
            search: String::new(),
            open: None,
            closing: Vec::new(),
            quitting: false,
            unlock: String::new(),
            dialog: None,
            server: None,
            status: String::new(),
            problems: Vec::new(),
            thumbs: HashMap::new(),
            focus_editor: false,
            updates: updates::Updates::default(),
            described: None,
            ctx: ctx.clone(),
        }
    }

    /// What is in a folder, found out in the background.
    fn describe(&mut self, path: &std::path::Path) -> String {
        if self.described.as_ref().is_none_or(|(known, _)| known != path) {
            let answer = Arc::new(OnceLock::new());
            self.described = Some((path.to_path_buf(), answer.clone()));
            let (path, ctx) = (path.to_path_buf(), self.ctx.clone());
            std::thread::spawn(move || {
                let _ = answer.set(store::describe_folder(&path));
                ctx.request_repaint();
            });
        }
        self.described
            .as_ref()
            .and_then(|(_, a)| a.get().cloned())
            .unwrap_or_else(|| "Looking in the folder…".into())
    }

    /// True while the folder is opening or something is still being written.
    pub fn busy(&self) -> bool {
        self.store.busy() || self.unsaved() || self.theirs.as_ref().is_some_and(|t| t.changed.is_some())
    }

    /// Makes every disk operation this much slower. For tests.
    #[doc(hidden)]
    pub fn set_disk_delay(&self, delay: Duration) {
        self.store.delay_ms.store(u64::try_from(delay.as_millis()).unwrap_or(0), Ordering::SeqCst);
    }

    fn unsaved(&self) -> bool {
        self.open.iter().chain(&self.closing).any(Open::unsaved)
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.status = e.to_string();
        }
    }

    fn restart_server(&mut self) {
        self.server = None;
        if !self.config.share_enabled {
            return;
        }
        let Some(library) = self.library.clone() else { return };
        match padcraft_share::start(library, &format!("0.0.0.0:{}", self.config.share_port)) {
            Ok(server) => self.server = Some(server),
            Err(e) => self.status = format!("Sharing could not start on port {}: {e}", self.config.share_port),
        }
    }

    /// Runs a library operation in the background, reporting only if it fails.
    fn job(&mut self, what: &'static str, job: impl FnOnce(&Library) -> padcraft_core::Result<()> + Send + 'static) {
        self.store.run(move |library, reply| {
            if let Err(e) = job(library) {
                reply.send(Event::Message(format!("{what}: {e}")));
            }
        });
    }

    /// Puts a note into the list without waiting for the disk.
    fn remember(&mut self, note: Note) {
        match self.notes.iter_mut().find(|n| n.id == note.id) {
            Some(old) => *old = note,
            None => self.notes.insert(0, note),
        }
        self.notes.sort_by(|a, b| b.meta.modified.cmp(&a.meta.modified).then_with(|| a.id.cmp(&b.id)));
    }

    /// Sends a document's unsaved text to be written, unless a write is already on its way.
    fn send_save(&mut self, open: &mut Open) {
        if open.changed.is_none() || open.sending.is_some() {
            return;
        }
        let mut new = open.base.clone();
        if let Some(password) = &open.password {
            match lock::encrypt(password, &markdown::title(&open.text), &open.text) {
                Ok((info, body)) => {
                    new.meta.lock = Some(info);
                    new.body = body;
                }
                Err(e) => {
                    self.status = e.to_string();
                    return;
                }
            }
        } else {
            new.body = open.text.clone();
        }
        if new.body != open.base.body {
            new.meta.modified = padcraft_core::now_ms();
        }
        open.changed = None;
        open.sending = Some(new.clone());
        self.remember(new.clone());
        let base = open.base.clone();
        let password = open.password.clone();
        self.store.run(move |library, reply| {
            let result = library.save(&base, &new).map_err(|e| e.to_string());
            if let Some(p) = &password
                && result.is_ok()
            {
                publish(library, reply, &new.id, p);
            }
            reply.send(Event::Saved {
                sent: Box::new(new),
                result: Box::new(result),
            });
        });
    }

    fn saved(&mut self, open: &mut Open, sent: &Note, result: Result<SaveOutcome, String>) {
        open.sending = None;
        match result {
            Ok(outcome) => {
                open.retry = None;
                let merged = !matches!(outcome, SaveOutcome::Saved(_));
                match &outcome {
                    SaveOutcome::Saved(_) => {}
                    SaveOutcome::Merged(_) => self.status = "Combined with changes from another computer".into(),
                    SaveOutcome::Conflict { copy, .. } => {
                        self.remember(copy.clone());
                        self.status = "This note was also changed elsewhere. Your version is saved as a conflicted copy.".into();
                    }
                }
                let disk = outcome.note().clone();
                self.remember(disk.clone());
                if open.changed.is_some() {
                    // Typing went on: the editor's text grew from what was sent.
                    open.base = Note {
                        id: disk.id,
                        meta: disk.meta,
                        body: sent.body.clone(),
                    };
                } else if merged {
                    open.follow(disk);
                } else {
                    open.base = disk;
                }
            }
            Err(e) => {
                open.changed.get_or_insert_with(Instant::now);
                open.retry = Some(Instant::now() + RETRY);
                self.status = format!("Not saved yet, trying again: {e}");
                self.quitting = false;
            }
        }
    }

    /// Starts the writes that are due; `now` skips the pause that gathers up typing.
    fn autosave(&mut self, now: bool) {
        let due = |o: &Open| o.retry.is_none_or(|t| Instant::now() >= t) && o.changed.is_some_and(|t| now || t.elapsed() >= AUTOSAVE);
        if let Some(mut open) = self.open.take() {
            if due(&open) {
                self.send_save(&mut open);
            }
            self.open = Some(open);
        }
        if self.theirs.as_ref().and_then(|t| t.changed).is_some_and(|t| now || t.elapsed() >= AUTOSAVE) {
            self.save_theirs();
        }
        let mut closing = std::mem::take(&mut self.closing);
        for open in &mut closing {
            // Nothing more will be typed here, so there is nothing to wait for.
            if open.retry.is_none_or(|t| Instant::now() >= t) {
                self.send_save(open);
            }
        }
        closing.retain(Open::unsaved);
        self.closing = closing;
    }

    fn receive_shared(&mut self) {
        let Some(guest) = &self.guest else { return };
        let news: Vec<guest::News> = guest.news.try_iter().collect();
        let mut reread = false;
        for item in news {
            match item {
                guest::News::Added(id) => {
                    self.wanted = Some(id);
                    reread = true;
                }
                guest::News::Online(id, status) => {
                    self.online.insert(id, status);
                }
                guest::News::Changed => {
                    // A file may have arrived.
                    self.thumbs.retain(|_, t| !matches!(t, Thumb::Missing));
                    reread = true;
                }
                guest::News::Message(m) => self.status = m,
            }
        }
        if reread {
            self.store.run(|library, reply| reply.send(Event::Received(library.received())));
        }
    }

    /// Takes in whatever the background work has finished.
    fn receive(&mut self) {
        self.receive_shared();
        while let Ok(event) = self.store.events.try_recv() {
            match event {
                Event::Opened(library) => {
                    self.guest = Some(guest::Guest::start(&self.ctx, library.clone()));
                    self.library = Some(library);
                    self.restart_server();
                }
                Event::Snapshot {
                    after,
                    notes,
                    folders,
                    shares,
                    received,
                    problems,
                    slow,
                } => {
                    self.slow = slow;
                    self.problems = problems;
                    // Read before the latest changes were written: it would undo them on screen.
                    if after >= self.store.sent {
                        self.snapshot(notes, folders, shares, received);
                    }
                }
                Event::Saved { sent, result } => {
                    let result = *result;
                    if let Some(mut open) = self.open.take() {
                        if open.base.id == sent.id && open.sending.is_some() {
                            self.saved(&mut open, &sent, result);
                            self.open = Some(open);
                            continue;
                        }
                        self.open = Some(open);
                    }
                    if let Some(i) = self.closing.iter().position(|o| o.base.id == sent.id && o.sending.is_some()) {
                        let mut open = self.closing.remove(i);
                        self.saved(&mut open, &sent, result);
                        if open.unsaved() {
                            self.closing.push(open);
                        }
                    }
                }
                Event::Updated(note) => {
                    self.remember(note.clone());
                    if let Some(open) = &mut self.open
                        && open.base.id == note.id
                        && !open.unsaved()
                    {
                        open.follow(note);
                    }
                }
                Event::Attached { note, link } => {
                    if let Some(theirs) = self.theirs.as_mut().filter(|t| t.id == note) {
                        if !theirs.text.is_empty() && !theirs.text.ends_with('\n') {
                            theirs.text.push('\n');
                        }
                        theirs.text.push_str(&link);
                        theirs.text.push('\n');
                        theirs.changed = Some(Instant::now());
                    }
                    if let Some(open) = self.open.iter_mut().chain(&mut self.closing).find(|o| o.base.id == note) {
                        if !open.text.is_empty() && !open.text.ends_with('\n') {
                            open.text.push('\n');
                        }
                        open.text.push_str(&link);
                        open.text.push('\n');
                        open.changed = Some(Instant::now());
                    }
                }
                Event::Received(received) => self.follow_received(received),
                Event::Shared(share) => {
                    self.ctx.copy_text(self.invitation(&share));
                    self.status = "Message copied".into();
                    self.just_shared = Some(share.token.clone());
                    self.shares.retain(|s| s.token != share.token);
                    self.shares.push(*share);
                }
                Event::Picture { note, name, picture } => {
                    let thumb = match picture {
                        Picture::Image(image) => Thumb::Ready(self.ctx.load_texture(format!("{note}/{name}"), image, egui::TextureOptions::LINEAR)),
                        Picture::File => Thumb::File,
                        Picture::Missing => Thumb::Missing,
                    };
                    self.thumbs.insert((note, name), thumb);
                }
                Event::Message(message) => self.status = message,
            }
        }
    }

    fn follow_received(&mut self, received: Vec<Received>) {
        self.received = received;
        if let Some(theirs) = &mut self.theirs {
            match self.received.iter().find(|n| n.id == theirs.id) {
                Some(note)
                    if theirs.changed.is_none() && theirs.text != note.text() && !note.concealed && (note.lock.is_none() || theirs.password.is_some()) =>
                {
                    theirs.text = note.text().to_string();
                    theirs.base.clone_from(&theirs.text);
                }
                Some(_) => {}
                None => self.theirs = None,
            }
        }
        if let Some(id) = self.wanted.clone()
            && self.received.iter().any(|n| n.id == id)
        {
            self.wanted = None;
            self.view = View::All;
            self.search.clear();
            self.status.clear();
            self.select_theirs(&id);
        }
        self.offer_unlocked();
    }

    fn snapshot(&mut self, notes: Vec<Note>, folders: Vec<Folder>, shares: Vec<Share>, received: Vec<Received>) {
        let first = !self.loaded;
        self.loaded = true;
        self.folders = folders;
        self.shares = shares;
        self.follow_received(received);
        // Keep showing what has been typed but not yet written.
        let mine: Vec<Note> = self
            .open
            .iter()
            .chain(&self.closing)
            .filter(|o| o.unsaved())
            .filter_map(|o| self.notes.iter().find(|n| n.id == o.base.id).cloned())
            .collect();
        self.notes = notes;
        for note in mine {
            self.remember(note);
        }
        // Pictures that had not synced may be here now.
        self.thumbs.retain(|_, t| !matches!(t, Thumb::Missing));
        // Follow a change made elsewhere to the note on screen. Unsaved text is merged when written.
        if let Some(open) = &mut self.open {
            match self.notes.iter().find(|n| n.id == open.base.id) {
                Some(disk) if !open.unsaved() && *disk != open.base => open.follow(disk.clone()),
                None if !open.unsaved() => self.open = None,
                _ => {}
            }
        } else if first
            && self.theirs.is_none()
            && let Some(id) = self.visible().first().cloned()
        {
            self.select(&id);
        }
    }

    /// The open note's password, if it is a locked note that is unlocked: lets the share server
    /// use it, and leaves guests an up to date copy for when it is locked again.
    fn offer_unlocked(&mut self) {
        let Some(open) = &self.open else { return };
        let Some(password) = open.password.clone() else { return };
        let id = open.base.id.clone();
        if let Some(library) = &self.library {
            library.set_unlocked(&id, Some(&password));
        }
        if self.shares.iter().any(|s| s.note == id && s.app.is_some()) {
            self.store.run(move |library, reply| publish(library, reply, &id, &password));
        }
    }

    /// Locks again whatever is unlocked on screen, as far as anything outside the editor goes.
    fn forget_unlocked(&mut self) {
        if let Some(library) = &self.library
            && let Some(open) = &self.open
            && open.password.is_some()
        {
            library.set_unlocked(&open.base.id, None);
        }
        if let Some(theirs) = &self.theirs
            && theirs.password.is_some()
        {
            let id = theirs.id.clone();
            // After anything still to be written with it.
            self.store.run(move |library, reply| {
                library.set_received_unlocked(&id, None);
                reply.send(Event::Received(library.received()));
            });
        }
    }

    fn unlock_theirs(&mut self) {
        let Some(theirs) = &mut self.theirs else { return };
        let password = std::mem::take(&mut self.unlock);
        let Some(note) = self.received.iter_mut().find(|n| n.id == theirs.id) else {
            return;
        };
        match note.reveal(&password) {
            Ok(()) => {
                theirs.text = note.text().to_string();
                theirs.base.clone_from(&theirs.text);
                if let Some(library) = &self.library {
                    library.set_received_unlocked(&theirs.id, Some(&password));
                }
                theirs.password = Some(password);
                self.status.clear();
                if let Some(guest) = &self.guest {
                    let _ = guest.ask.send(guest::Ask::Now);
                }
            }
            Err(e) => self.status = e.to_string(),
        }
    }

    fn lock_theirs(&mut self, id: &str, password: &str) {
        self.save_theirs();
        let (id, password) = (id.to_string(), password.to_string());
        self.theirs = None;
        self.wanted = Some(id.clone());
        self.store.run(move |library, reply| {
            if let Err(e) = library.lock_received(&id, &password) {
                reply.send(Event::Message(format!("Not locked: {e}")));
            }
            reply.send(Event::Received(library.received()));
        });
    }

    fn add_shared(&mut self, url: String) {
        if let Some(guest) = &self.guest {
            let _ = guest.ask.send(guest::Ask::Add(url));
            self.status = "Asking for the note…".into();
        }
    }

    /// Stores typing in a shared note, to be sent to its owner.
    fn save_theirs(&mut self) {
        let Some(theirs) = &mut self.theirs else { return };
        if theirs.changed.take().is_none() {
            return;
        }
        let (id, base, body) = (theirs.id.clone(), std::mem::replace(&mut theirs.base, theirs.text.clone()), theirs.text.clone());
        let change = move |n: &mut Received| match &mut n.pending {
            Some(p) => p.body.clone_from(&body),
            None if base != body => {
                n.pending = Some(Pending {
                    base: base.clone(),
                    body: body.clone(),
                });
            }
            None => {}
        };
        if let Some(note) = self.received.iter_mut().find(|n| n.id == id) {
            change(note);
        }
        let ask = self.guest.as_ref().map(|g| g.ask.clone());
        self.job("Not saved", move |l| {
            l.update_received(&id, change)?;
            if let Some(ask) = ask {
                let _ = ask.send(guest::Ask::Now);
            }
            Ok(())
        });
    }

    fn select_theirs(&mut self, id: &str) {
        if self.theirs.as_ref().is_some_and(|t| t.id == id) {
            return;
        }
        let Some(note) = self.received.iter().find(|n| n.id == id) else { return };
        // A locked copy shows nothing until its password is given again.
        let text = if note.lock.is_some() { String::new() } else { note.text().to_string() };
        self.close();
        self.unlock.clear();
        self.theirs = Some(Theirs {
            id: id.into(),
            base: text.clone(),
            text,
            changed: None,
            password: None,
        });
    }

    fn remove_theirs(&mut self, id: &str) {
        self.theirs = None;
        self.received.retain(|n| n.id != id);
        let id = id.to_string();
        self.job("Not removed", move |l| l.remove_received(&id));
    }

    /// Writes everything and waits for it. False if something could not be written in time.
    fn finish(&mut self, limit: Duration) -> bool {
        self.close();
        let until = Instant::now() + limit;
        loop {
            let working = self.store.busy();
            self.receive();
            self.autosave(true);
            if !working && !self.busy() {
                return true;
            }
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Leaves the open note, dropping one that was created and left empty.
    fn close(&mut self) {
        self.save_theirs();
        self.forget_unlocked();
        self.theirs = None;
        let Some(mut open) = self.open.take() else { return };
        if open.fresh && !open.base.is_locked() && open.text.trim().is_empty() {
            let id = open.base.id.clone();
            self.notes.retain(|n| n.id != id);
            self.job("Not removed", move |l| l.purge(&id));
            return;
        }
        self.send_save(&mut open);
        if open.unsaved() {
            self.closing.push(open);
        }
    }

    fn select(&mut self, id: &str) {
        if self.open.as_ref().is_some_and(|o| o.base.id == id) {
            return;
        }
        self.close();
        self.unlock.clear();
        self.open = match self.closing.iter().position(|o| o.base.id == id) {
            Some(i) => Some(self.closing.remove(i)),
            None => self.notes.iter().find(|n| n.id == id).map(|n| Open::new(n.clone(), false)),
        };
    }

    fn new_note(&mut self) {
        self.close();
        let folder = match &self.view {
            View::Folder(f) => Some(f.clone()),
            View::Trash | View::Tag(_) => {
                self.view = View::All;
                None
            }
            View::All => None,
        };
        let id = match padcraft_core::random_hex(8) {
            Ok(id) => id,
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        };
        let now = padcraft_core::now_ms();
        let meta = padcraft_core::Meta {
            folder,
            created: now,
            modified: now,
            ..Default::default()
        };
        let note = Note { id, meta, body: String::new() };
        self.search.clear();
        self.remember(note.clone());
        self.open = Some(Open::new(note.clone(), true));
        self.focus_editor = true;
        self.job("Not created", move |l| l.put(&note));
    }

    /// A pin, move or delete: shown at once, written behind.
    fn change_open(&mut self, change: impl Fn(&mut Note) + Send + 'static) {
        let Some(mut open) = self.open.take() else { return };
        self.send_save(&mut open);
        change(&mut open.base);
        let mut shown = open.base.clone();
        if !shown.is_locked() {
            shown.body.clone_from(&open.text);
        }
        self.remember(shown);
        let id = open.base.id.clone();
        self.open = Some(open);
        self.store.run(move |library, reply| match library.update(&id, change) {
            Ok(note) => reply.send(Event::Updated(note)),
            Err(e) => reply.send(Event::Message(format!("Not changed: {e}"))),
        });
    }

    fn lock_open_note(&mut self, password: &str) {
        let Some(open) = &self.open else { return };
        if open.unsaved() {
            self.autosave(true);
            self.status = "Still saving. Press Lock again in a moment.".into();
            return;
        }
        if open.text.contains(&format!("attachments/{}/", open.base.id)) {
            self.status = "Notes with attachments cannot be locked: the files would not be encrypted.".into();
            return;
        }
        let (info, body) = match lock::encrypt(password, &markdown::title(&open.text), &open.text) {
            Ok(sealed) => sealed,
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        };
        let id = open.base.id.clone();
        if let Some(library) = &self.library {
            library.set_unlocked(&id, None);
        }
        self.change_open(move |n| {
            n.meta.lock = Some(info.clone());
            n.body.clone_from(&body);
        });
        if let Some(open) = &mut self.open {
            open.text.clear();
            open.password = None;
        }
        self.shares.retain(|s| s.note != id || s.app.is_some());
        let password = password.to_string();
        // Earlier plain versions and web links must not outlive the lock. PadCraft links stay,
        // with a copy only their guest can read.
        self.job("Locking did not finish", move |l| {
            if !l.read(&id)?.is_locked() {
                return Ok(());
            }
            let _ = std::fs::remove_dir_all(l.root().join("history").join(&id));
            for share in l.shares().into_iter().filter(|s| s.note == id && s.app.is_none()) {
                l.revoke_share(&share.token)?;
            }
            l.publish_locked(&id, &password)
        });
        self.status = "Locked".into();
    }

    fn remove_lock(&mut self) {
        let Some(open) = &mut self.open else { return };
        if open.unsaved() {
            self.autosave(true);
            self.status = "Still saving. Press Remove lock again in a moment.".into();
            return;
        }
        if open.password.take().is_none() {
            return;
        }
        if let Some(library) = &self.library {
            library.set_unlocked(&open.base.id, None);
        }
        let text = open.text.clone();
        self.change_open(move |n| {
            n.meta.lock = None;
            n.body.clone_from(&text);
        });
    }

    fn save_folder(&mut self, id: Option<&str>, name: &str) {
        let name = name.trim().to_string();
        let new = id.is_none();
        let id = match id.map_or_else(|| padcraft_core::random_hex(8), |id| Ok(id.to_string())) {
            Ok(id) => id,
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        };
        let folder = Folder { id, name };
        if new {
            self.view = View::Folder(folder.id.clone());
            self.folders.push(folder.clone());
        } else if let Some(old) = self.folders.iter_mut().find(|f| f.id == folder.id) {
            old.name.clone_from(&folder.name);
        }
        self.job("Folder not saved", move |l| l.put_folder(&folder));
    }

    fn delete_folder(&mut self, id: &str) {
        self.close();
        self.view = View::All;
        self.folders.retain(|f| f.id != id);
        for note in self.notes.iter_mut().filter(|n| n.meta.folder.as_deref() == Some(id)) {
            note.meta.folder = None;
            note.meta.trashed.get_or_insert_with(padcraft_core::now_ms);
        }
        let id = id.to_string();
        self.job("Folder not deleted", move |l| l.delete_folder(&id));
    }

    fn purge(&mut self, ids: &[String]) {
        if self.open.as_ref().is_some_and(|o| ids.contains(&o.base.id)) {
            self.open = None;
        }
        self.closing.retain(|o| !ids.contains(&o.base.id));
        self.notes.retain(|n| !ids.contains(&n.id));
        let ids = ids.to_vec();
        self.job("Not deleted", move |l| ids.iter().try_for_each(|id| l.purge(id)));
    }

    fn create_share(&mut self, note: &str, write: bool, web: bool, label: &str, days: Option<u32>) {
        // A link nobody answers is no use.
        if !self.config.share_enabled {
            self.config.share_enabled = true;
            self.save_config();
            self.restart_server();
        }
        self.autosave(true);
        self.status = "Making the link…".into();
        let (note, label) = (note.to_string(), label.to_string());
        self.store.run(move |library, reply| {
            let made = if web {
                library.create_share(&note, write, &label, days)
            } else {
                library.create_app_share(&note, write, &label, days)
            };
            match made {
                Ok(share) => reply.send(Event::Shared(Box::new(share))),
                Err(e) => reply.send(Event::Message(e.to_string())),
            }
        });
    }

    /// Saves your name if it changed, and puts it on the links already made.
    fn rename_me(&mut self) {
        let name = self.config.display_name();
        if name.is_empty() || self.shares.iter().all(|s| s.from == name) && Config::load().name == self.config.name {
            return;
        }
        self.save_config();
        for share in &mut self.shares {
            share.from.clone_from(&name);
        }
        self.job("Your name was not updated", move |l| l.name_shares(&name));
    }

    /// What to send the person a link is for.
    fn invitation(&self, share: &Share) -> String {
        let link = share.link(&self.config.share_base());
        let mut from = self.config.display_name();
        if from.is_empty() {
            from = "Someone".into();
        }
        if share.app.is_none() {
            return format!("{from} shared a note with you. Open this link in a web browser:\n{link}");
        }
        format!(
            "{from} shared a note with you in PadCraft.\n1. Open PadCraft (get it at https://github.com/jlrosssc/PadCraft/releases).\n2. Press \"Add shared…\".\n3. Paste this whole message and press Add.\n\n{link}"
        )
    }

    fn edit_share(&mut self, edit: &dialogs::ShareEdit) {
        let days = edit.days_changed.then_some(edit.days);
        let (token, write, label) = (edit.token.clone(), edit.write, edit.label.trim().to_string());
        if let Some(share) = self.shares.iter_mut().find(|s| s.token == token) {
            share.write = write;
            share.label.clone_from(&label);
        }
        self.status = "Changed. The link is the same.".into();
        self.job("The link was not changed", move |l| l.edit_share(&token, write, &label, days));
    }

    fn revoke_share(&mut self, token: &str) {
        self.shares.retain(|s| s.token != token);
        let token = token.to_string();
        self.job("The link was not turned off", move |l| l.revoke_share(&token));
    }

    /// Returns false if the new settings could not be used.
    fn apply_settings(&mut self, new: Config, copy_notes: bool, ctx: &Context) -> bool {
        if new.library != self.config.library {
            if !new.library.is_absolute() {
                self.status = "The folder must be a full path".into();
                return false;
            }
            self.close();
            if self.busy() {
                self.autosave(true);
                self.status = "Still saving to the current folder. Press Apply again in a moment.".into();
                return false;
            }
            let from = copy_notes.then(|| self.config.library.clone());
            self.store = Store::open(ctx, new.library.clone(), from);
            self.library = None;
            self.server = None;
            self.loaded = false;
            self.slow = false;
            self.notes.clear();
            self.folders.clear();
            self.shares.clear();
            self.received.clear();
            self.online.clear();
            self.guest = None;
            self.wanted = None;
            self.view = View::All;
            self.thumbs.clear();
        }
        self.config = new;
        self.save_config();
        self.rename_me();
        apply_theme(ctx, &self.config.theme);
        self.restart_server();
        true
    }

    /// The ids in the list, in order.
    fn visible(&self) -> Vec<String> {
        let mut list: Vec<&Note> = Library::search(&self.notes, &self.search)
            .into_iter()
            .filter(|n| match &self.view {
                View::Trash => n.meta.trashed.is_some(),
                _ if n.meta.trashed.is_some() => false,
                View::All => true,
                View::Folder(f) => n.meta.folder.as_deref() == Some(f),
                View::Tag(t) => !n.is_locked() && markdown::tags(&n.body).contains(t),
            })
            .collect();
        match self.config.sort.as_str() {
            "title" => list.sort_by_cached_key(|n| n.title().to_lowercase()),
            "created" => list.sort_by_key(|n| std::cmp::Reverse(n.meta.created)),
            _ => {}
        }
        list.sort_by_key(|n| !n.meta.pinned);
        list.into_iter().map(|n| n.id.clone()).collect()
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        let live = |n: &&Note| n.meta.trashed.is_none();
        let mut view = None;
        let count = self.notes.iter().filter(live).count() + self.received.len();
        if ui.selectable_label(self.view == View::All, format!("All Notes  ({count})")).clicked() {
            view = Some(View::All);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.strong("Folders");
            if ui.small_button("+").on_hover_text("New folder").clicked() {
                self.dialog = Some(Dialog::Folder { id: None, name: String::new() });
            }
        });
        for folder in &self.folders {
            let count = self.notes.iter().filter(live).filter(|n| n.meta.folder.as_deref() == Some(&folder.id)).count();
            let selected = matches!(&self.view, View::Folder(f) if *f == folder.id);
            let row = ui.selectable_label(selected, format!("{}  ({count})", folder.name));
            if row.clicked() {
                view = Some(View::Folder(folder.id.clone()));
            }
            row.context_menu(|ui| {
                if ui.button("Rename…").clicked() {
                    self.dialog = Some(Dialog::Folder {
                        id: Some(folder.id.clone()),
                        name: folder.name.clone(),
                    });
                    ui.close();
                }
                if ui.button("Delete folder…").clicked() {
                    self.dialog = Some(Dialog::ConfirmDeleteFolder(folder.id.clone()));
                    ui.close();
                }
            });
        }
        let mut tags: Vec<String> = self
            .notes
            .iter()
            .filter(live)
            .filter(|n| !n.is_locked())
            .flat_map(|n| markdown::tags(&n.body))
            .collect();
        tags.sort();
        tags.dedup();
        if !tags.is_empty() {
            ui.add_space(8.0);
            ui.strong("Tags");
            ui.horizontal_wrapped(|ui| {
                for tag in tags {
                    if ui.selectable_label(self.view == View::Tag(tag.clone()), format!("#{tag}")).clicked() {
                        view = Some(View::Tag(tag));
                    }
                }
            });
        }
        ui.add_space(8.0);
        if ui.selectable_label(self.view == View::Trash, "Recently Deleted").clicked() {
            view = Some(View::Trash);
        }
        if let Some(view) = view {
            self.close();
            self.view = view;
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.small(concat!("PadCraft ", env!("CARGO_PKG_VERSION")));
            self.update_button(ui);
            if ui.button("Settings…").clicked() {
                self.described = None;
                self.dialog = Some(Dialog::Settings {
                    draft: self.config.clone(),
                    copy_notes: true,
                });
            }
            if let Some(server) = &self.server {
                ui.small(format!("Sharing on, port {}", server.addr.port()));
            }
            if self.unsaved() {
                ui.small("Saving…");
            } else if !self.loaded {
                ui.small("Opening the notes folder…");
            }
            if self.slow || store::is_network_folder(&self.config.library) {
                ui.colored_label(ui.visuals().warn_fg_color, "Slow notes folder (?)")
                    .on_hover_text(store::NETWORK_WARNING);
            }
            if !self.problems.is_empty() {
                ui.small(format!("{} file(s) unreadable", self.problems.len()))
                    .on_hover_text(self.problems.join("\n"));
            }
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("New note").on_hover_text("Ctrl+N").clicked() {
                self.new_note();
            }
            if ui.button("Add shared…").on_hover_text("Add a note someone shared with you").clicked() {
                self.dialog = Some(Dialog::AddShared { link: String::new() });
            }
            let before = self.config.sort.clone();
            let sort = egui::ComboBox::from_id_salt("sort")
                .selected_text(match before.as_str() {
                    "title" => "Title",
                    "created" => "Created",
                    _ => "Edited",
                })
                .show_ui(ui, |ui| {
                    for (value, name) in [("modified", "Edited"), ("created", "Created"), ("title", "Title")] {
                        ui.selectable_value(&mut self.config.sort, value.to_string(), name);
                    }
                });
            named(&sort.response, "Sort by");
            if self.config.sort != before {
                self.save_config();
            }
        });
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .id_salt("search")
                .hint_text("Search")
                .desired_width(f32::INFINITY),
        );
        edit_menu(&search);
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            search.request_focus();
        }
        let ids = self.visible();
        if self.view == View::Trash {
            ui.small("Deleted for good after 30 days.");
            if !ids.is_empty() && ui.button("Empty now…").clicked() {
                self.dialog = Some(Dialog::ConfirmPurge(ids.clone()));
            }
        }
        ui.separator();
        // Yours and theirs in one list. Shared notes belong to no folder, so only All shows them.
        let mut entries: Vec<Entry> = ids
            .iter()
            .filter_map(|id| self.notes.iter().find(|n| n.id == *id))
            .map(|n| Entry {
                id: n.id.clone(),
                theirs: false,
                pinned: n.meta.pinned,
                title: if n.is_sync_copy() { format!("{} (sync copy)", n.title()) } else { n.title() },
                preview: n.preview(),
                created: n.meta.created,
                modified: n.meta.modified,
                mark: self.shared_mark(&n.id),
            })
            .collect();
        if self.view == View::All {
            let words: Vec<String> = self.search.split_whitespace().map(str::to_lowercase).collect();
            for n in &self.received {
                let hay = if n.lock.is_some() { n.title() } else { n.text().to_string() }.to_lowercase();
                if !words.iter().all(|w| hay.contains(w)) {
                    continue;
                }
                let from = if n.from.is_empty() { "someone" } else { &n.from };
                let access = if n.write { "can edit" } else { "read only" };
                let away = match self.online.get(&n.id) {
                    Some(guest::Status::Offline) => " · offline",
                    Some(guest::Status::OwnerLocked) => " · owner locked",
                    _ => "",
                };
                entries.push(Entry {
                    id: n.id.clone(),
                    theirs: true,
                    pinned: false,
                    title: n.title(),
                    preview: if n.lock.is_some() { "Locked".into() } else { markdown::preview(n.text()) },
                    created: n.added,
                    modified: n.modified,
                    mark: Some(format!("« From {from} · {access}{away}")),
                });
            }
            match self.config.sort.as_str() {
                "title" => entries.sort_by_cached_key(|e| e.title.to_lowercase()),
                "created" => entries.sort_by_key(|e| std::cmp::Reverse(e.created)),
                _ => entries.sort_by_key(|e| std::cmp::Reverse(e.modified)),
            }
            entries.sort_by_key(|e| !e.pinned);
        }
        let mut pick = None;
        let mut section = String::new();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if entries.is_empty() {
                ui.label("No notes");
            }
            for entry in &entries {
                let heading = if entry.pinned {
                    "Pinned".to_string()
                } else if self.config.sort == "title" {
                    "Notes".to_string()
                } else {
                    age(if self.config.sort == "created" { entry.created } else { entry.modified })
                };
                if heading != section {
                    ui.add_space(6.0);
                    ui.small(RichText::new(&heading).strong());
                    section = heading;
                }
                let selected = if entry.theirs {
                    self.theirs.as_ref().is_some_and(|t| t.id == entry.id)
                } else {
                    self.open.as_ref().is_some_and(|o| o.base.id == entry.id)
                };
                let second = format!("{}  {}", date(entry.modified), entry.preview);
                if row(ui, selected, &entry.title, &second, entry.mark.as_deref()).clicked() {
                    pick = Some((entry.id.clone(), entry.theirs));
                }
            }
        });
        match pick {
            Some((id, true)) => self.select_theirs(&id),
            Some((id, false)) => self.select(&id),
            None => {}
        }
    }

    /// How one of your notes is shared, if it is.
    fn shared_mark(&self, id: &str) -> Option<String> {
        let links: Vec<&Share> = self.shares.iter().filter(|s| s.note == id && !s.expired()).collect();
        if links.is_empty() {
            return None;
        }
        let mut names: Vec<&str> = links.iter().map(|s| s.label.as_str()).filter(|l| !l.is_empty()).collect();
        names.dedup();
        let with = if names.is_empty() {
            String::new()
        } else {
            format!(" with {}", names.join(", "))
        };
        let access = if links.iter().any(|s| s.write) { "can edit" } else { "read only" };
        Some(format!("» Shared{with} · {access}"))
    }

    fn their_editor(&mut self, ui: &mut Ui) {
        let Some(theirs) = &mut self.theirs else { return };
        let Some(note) = self.received.iter().find(|n| n.id == theirs.id) else {
            return;
        };
        let from = if note.from.is_empty() { "someone" } else { &note.from }.to_string();
        if note.lock.is_some() && theirs.password.is_none() {
            let (title, id) = (note.title(), theirs.id.clone());
            let (mut unlock, mut remove) = (false, false);
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading(title);
                ui.label(format!("Shared by {from}. You have locked your copy."));
                let field = ui.add(egui::TextEdit::singleline(&mut self.unlock).password(true).hint_text("Password"));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                unlock = ui.button("Unlock").clicked() || enter;
                remove = ui.button("Remove from my list").clicked();
            });
            if unlock {
                self.unlock_theirs();
            }
            if remove {
                self.remove_theirs(&id);
            }
            return;
        }
        let online = self.online.get(&theirs.id).copied();
        // Typing while the owner is away or has it locked is kept and sent later.
        let editable = note.write && !note.waiting;
        use guest::Status::{Offline, Online, OwnerLocked};
        let state = match (online, note.write) {
            _ if note.waiting => "waiting for the owner to unlock it",
            (None, true) => "connecting…, you can edit",
            (None, false) => "connecting…",
            (Some(Offline), true) => "offline: your changes will be sent when it is back",
            (Some(Offline), false) => "offline: showing the last copy",
            (Some(OwnerLocked), true) => "the owner has it locked: your changes wait until they unlock it",
            (Some(OwnerLocked), false) => "the owner has it locked: showing their last saved text",
            (Some(Online), true) => "you can edit",
            (Some(Online), false) => "read only",
        };
        let waiting = note.pending.is_some() || theirs.changed.is_some();
        let (locked, can_lock) = (note.lock.is_some(), note.lock.is_none() && !note.waiting);
        let owner_note = note.note.clone();
        let can_attach = editable && note.lock.is_none() && !owner_note.is_empty();
        let id = theirs.id.clone();
        let (mut remove, mut lock, mut lock_now, mut unlock_for_good) = (false, false, false, false);
        let mut attach: Vec<PathBuf> = Vec::new();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("« Shared by {from} · {state}"));
            if waiting {
                ui.small(if online == Some(Online) { "Sending…" } else { "Changes waiting to be sent" });
            }
            if can_attach && ui.button("Attach…").on_hover_text("Or drop files onto the window").clicked() {
                attach = rfd::FileDialog::new().pick_files().unwrap_or_default();
            }
            if can_lock {
                lock = ui.button("Lock…").clicked();
            }
            if locked {
                lock_now = ui.button("Lock now").clicked();
                unlock_for_good = ui.button("Remove lock").clicked();
            }
            remove = ui.button("Remove from my list").clicked();
        });
        ui.separator();
        if remove {
            self.remove_theirs(&id);
            return;
        }
        if lock {
            self.dialog = Some(Dialog::LockShared {
                id: id.clone(),
                password: String::new(),
                again: String::new(),
            });
        }
        if lock_now {
            // Closing and opening again forgets the password.
            self.close();
            self.select_theirs(&id);
            return;
        }
        if unlock_for_good {
            self.save_theirs();
            let note = id.clone();
            self.job("The lock was not removed", move |l| l.unlock_received_for_good(&note));
            if let Some(n) = self.received.iter_mut().find(|n| n.id == id) {
                n.lock = None;
            }
            if let Some(t) = &mut self.theirs {
                t.password = None;
            }
            return;
        }
        if can_attach && self.dialog.is_none() {
            attach.extend(ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>()));
        }
        for path in attach {
            let note = id.clone();
            let ask = self.guest.as_ref().map(|g| g.ask.clone());
            self.store.run(move |library, reply| match library.attach_received(&note, &path) {
                Ok(link) => {
                    reply.send(Event::Attached { note, link });
                    if let Some(ask) = ask {
                        let _ = ask.send(guest::Ask::Now);
                    }
                }
                Err(e) => reply.send(Event::Message(e.to_string())),
            });
        }
        let (thumbs, store) = (&mut self.thumbs, &mut self.store);
        let Some(theirs) = &mut self.theirs else { return };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let dark = ui.visuals().dark_mode;
            let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
                let mut job = editor::layout(text.as_str(), dark);
                job.wrap.max_width = width;
                ui.painter().layout_job(job)
            };
            let editor_id = egui::Id::unique(("shared", &id));
            let mut fixed = theirs.text.as_str();
            let buffer: &mut dyn egui::TextBuffer = if editable { &mut theirs.text } else { &mut fixed };
            let response = ui.add(
                egui::TextEdit::multiline(buffer)
                    .id(editor_id)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY)
                    .desired_rows(24)
                    .lock_focus(true)
                    .layouter(&mut layouter),
            );
            edit_menu(&response);
            if response.changed() && editable {
                theirs.changed = Some(Instant::now());
            }
            attachments(ui, store, &owner_note, Some(&id), &theirs.text, thumbs);
        });
    }

    fn editor(&mut self, ui: &mut Ui) {
        if self.theirs.is_some() {
            self.their_editor(ui);
            return;
        }
        let Some(open) = &self.open else {
            ui.centered_and_justified(|ui| ui.label("Select a note, or press Ctrl+N for a new one."));
            return;
        };
        let (id, pinned, trashed, locked) = (
            open.base.id.clone(),
            open.base.meta.pinned,
            open.base.meta.trashed.is_some(),
            open.base.is_locked(),
        );
        let folder = open.base.meta.folder.clone();

        if trashed {
            ui.horizontal(|ui| {
                ui.label("This note is in Recently Deleted.");
                if ui.button("Recover").clicked() {
                    self.change_open(|n| n.meta.trashed = None);
                    self.view = View::All;
                }
                if ui.button("Delete for good…").clicked() {
                    self.dialog = Some(Dialog::ConfirmPurge(vec![id.clone()]));
                }
            });
            ui.separator();
            let Some(open) = &self.open else { return };
            if open.base.is_locked() {
                ui.label("Locked. Recover it to unlock it.");
            } else {
                egui::ScrollArea::vertical().show(ui, |ui| ui.label(editor::layout(&open.text, ui.visuals().dark_mode)));
            }
            return;
        }

        if open.needs_password() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                if let Some(open) = &self.open {
                    ui.heading(open.base.title());
                }
                ui.label("This note is locked.");
                let field = ui.add(egui::TextEdit::singleline(&mut self.unlock).password(true).hint_text("Password"));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let mut unlocked = false;
                if ui.button("Unlock").clicked() || enter {
                    if let Some(open) = &mut self.open
                        && let Some(info) = &open.base.meta.lock
                    {
                        match lock::decrypt(&self.unlock, info, &open.base.body) {
                            Ok(text) => {
                                open.text = text;
                                open.password = Some(self.unlock.clone());
                                self.status.clear();
                                unlocked = true;
                            }
                            Err(e) => self.status = e.to_string(),
                        }
                    }
                    self.unlock.clear();
                    if unlocked {
                        self.offer_unlocked();
                    }
                }
                if ui.button("Delete").clicked() {
                    self.change_open(|n| n.meta.trashed = Some(padcraft_core::now_ms()));
                    self.close();
                }
            });
            return;
        }

        let editor_id = egui::Id::unique(("editor", &id));
        let mut style = None;
        let mut wrap = None;
        let mut attach: Vec<PathBuf> = Vec::new();
        ui.horizontal_wrapped(|ui| {
            let menu = egui::ComboBox::from_id_salt("style").selected_text("Style").show_ui(ui, |ui| {
                for (value, name) in [
                    (LineStyle::Title, "Title"),
                    (LineStyle::Heading, "Heading"),
                    (LineStyle::Subheading, "Subheading"),
                    (LineStyle::Body, "Body"),
                    (LineStyle::Bullet, "Bulleted list"),
                    (LineStyle::Numbered, "Numbered list"),
                ] {
                    if ui.selectable_label(false, name).clicked() {
                        style = Some(value);
                    }
                }
            });
            named(&menu.response, "Style");
            for (text, hint, open, close) in [
                (RichText::new("B").strong(), "Bold (Ctrl+B)", "**", "**"),
                (RichText::new("I").italics(), "Italic (Ctrl+I)", "*", "*"),
                (RichText::new("U").underline(), "Underline (Ctrl+U)", "<u>", "</u>"),
                (RichText::new("S").strikethrough(), "Strikethrough", "~~", "~~"),
            ] {
                if ui.button(text).on_hover_text(hint).clicked() {
                    wrap = Some((open, close));
                }
            }
            if ui.button("Checklist").on_hover_text("Ctrl+Shift+L. Click a box to tick it.").clicked() {
                style = Some(LineStyle::Check);
            }
            if ui.button("Table").clicked() {
                wrap = Some(("\n| Column 1 | Column 2 |\n| --- | --- |\n|  |  |\n", ""));
            }
            if !locked && ui.button("Attach…").on_hover_text("Or drop files onto the window").clicked() {
                attach = rfd::FileDialog::new().pick_files().unwrap_or_default();
            }
            ui.separator();
            if ui.selectable_label(pinned, "Pin").clicked() {
                self.change_open(move |n| n.meta.pinned = !pinned);
            }
            let mut target = folder.clone();
            let name = |f: &Option<String>| {
                self.folders
                    .iter()
                    .find(|x| Some(&x.id) == f.as_ref())
                    .map_or("No folder".to_string(), |x| x.name.clone())
            };
            let moving = egui::ComboBox::from_id_salt("move").selected_text(name(&folder)).show_ui(ui, |ui| {
                ui.selectable_value(&mut target, None, "No folder");
                for f in &self.folders {
                    ui.selectable_value(&mut target, Some(f.id.clone()), &f.name);
                }
            });
            named(&moving.response, "Folder");
            if target != folder {
                self.change_open(move |n| n.meta.folder.clone_from(&target));
            }
            if locked {
                if ui.button("Lock now").clicked()
                    && let Some(open) = &self.open
                {
                    if open.unsaved() {
                        self.autosave(true);
                        self.status = "Still saving. Press Lock now again in a moment.".into();
                    } else if let Some(open) = &mut self.open {
                        if let Some(library) = &self.library {
                            library.set_unlocked(&open.base.id, None);
                        }
                        open.password = None;
                        open.text.clear();
                    }
                }
                if ui.button("Remove lock").clicked() {
                    self.remove_lock();
                }
            } else if ui.button("Lock…").clicked() {
                self.dialog = Some(Dialog::Lock {
                    password: String::new(),
                    again: String::new(),
                });
            }
            if ui.button("Share…").clicked() {
                self.autosave(true);
                self.status.clear();
                self.just_shared = None;
                self.share_edit = None;
                self.dialog = Some(Dialog::Share {
                    note: id.clone(),
                    write: false,
                    web: false,
                    label: String::new(),
                    days: 0,
                });
            }
            if ui.button("Export…").clicked()
                && let Some(open) = &self.open
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name(format!("{}.md", markdown::title(&open.text).replace(['/', '\\', ':'], "-")))
                    .save_file()
            {
                self.status = match std::fs::write(&path, &open.text) {
                    Ok(()) => format!("Exported to {}", path.display()),
                    Err(e) => e.to_string(),
                };
            }
            if ui.button("Delete").clicked() {
                self.change_open(|n| {
                    n.meta.trashed = Some(padcraft_core::now_ms());
                    n.meta.pinned = false;
                });
                self.close();
            }
        });
        ui.separator();

        let dialog_up = self.dialog.is_some();
        if !dialog_up {
            ui.input_mut(|i| {
                for (key, open, close) in [(Key::B, "**", "**"), (Key::I, "*", "*"), (Key::U, "<u>", "</u>")] {
                    if i.consume_key(Modifiers::COMMAND, key) {
                        wrap = Some((open, close));
                    }
                }
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::L) {
                    style = Some(LineStyle::Check);
                }
            });
            attach.extend(ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>()));
        }

        let Some(open) = &mut self.open else { return };
        let mut changed = false;

        // Toolbar actions work on the selection the editor last had.
        let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
        let end = open.text.chars().count();
        let selection = state.cursor.char_range().map_or(end..end, |r| {
            let r = r.as_sorted_char_range();
            r.start.0.min(end)..r.end.0.min(end)
        });
        let (from, to) = (editor::byte_of(&open.text, selection.start), editor::byte_of(&open.text, selection.end));
        let mut select = None;
        if let Some(style) = style {
            let new_end = markdown::set_line_style(&mut open.text, from, to, style);
            let c = editor::chars_to(&open.text, new_end);
            select = Some((c, c));
        } else if let Some((a, b)) = wrap {
            let (s, e) = markdown::toggle_wrap(&mut open.text, from, to, a, b);
            select = Some((editor::chars_to(&open.text, s), editor::chars_to(&open.text, e)));
        }
        for path in attach {
            let note = id.clone();
            self.store.run(move |library, reply| match library.attach(&note, &path) {
                Ok(link) => reply.send(Event::Attached { note, link }),
                Err(e) => reply.send(Event::Message(e.to_string())),
            });
        }
        if let Some((a, b)) = select {
            changed = true;
            state.cursor.set_char_range(Some(editor::cursor_range(a, b)));
            state.store(ui.ctx(), editor_id);
            ui.memory_mut(|m| m.request_focus(editor_id));
        }

        let thumbs = &mut self.thumbs;
        let store = &mut self.store;
        let focus = std::mem::take(&mut self.focus_editor);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let dark = ui.visuals().dark_mode;
            let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
                let mut job = editor::layout(text.as_str(), dark);
                job.wrap.max_width = width;
                ui.painter().layout_job(job)
            };
            let out = egui::TextEdit::multiline(&mut open.text)
                .id(editor_id)
                .frame(egui::Frame::NONE)
                .hint_text("Start typing…")
                .desired_width(f32::INFINITY)
                .desired_rows(24)
                .lock_focus(true)
                .layouter(&mut layouter)
                .show(ui);
            let response = &out.response.response;
            edit_menu(response);
            if focus {
                response.request_focus();
            }
            if response.changed() {
                changed = true;
                let enter = ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
                if enter
                    && let Some(range) = out.cursor_range
                    && let Some(to) = editor::continue_list(&mut open.text, range.primary.index.0)
                {
                    let mut state = out.state.clone();
                    state.cursor.set_char_range(Some(editor::cursor_range(to, to)));
                    state.store(ui.ctx(), editor_id);
                }
            }
            if response.clicked()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let at = out.galley.cursor_from_pos(pointer - out.galley_pos).index.0;
                if let Some(line) = editor::checkbox_line(&open.text, at) {
                    changed |= markdown::toggle_check(&mut open.text, line);
                }
            }
            attachments(ui, store, &id, None, &open.text, thumbs);
        });
        if changed {
            open.changed = Some(Instant::now());
        }
    }
}

/// The right-click menu of a text field.
pub(crate) fn edit_menu(field: &egui::Response) {
    keep_selection(field);
    let selected = egui::TextEdit::load_state(&field.ctx, field.id)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|r| !r.is_empty());
    field.context_menu(|ui| {
        let mut command = None;
        if ui.add_enabled(selected, egui::Button::new("Cut")).clicked() {
            command = Some(egui::ViewportCommand::RequestCut);
        }
        if ui.add_enabled(selected, egui::Button::new("Copy")).clicked() {
            command = Some(egui::ViewportCommand::RequestCopy);
        }
        if ui.button("Paste").clicked() {
            command = Some(egui::ViewportCommand::RequestPaste);
        }
        if let Some(command) = command {
            // The text arrives at whatever has the focus, so give it back to the field first.
            field.request_focus();
            ui.ctx().send_viewport_cmd(command);
            // The answer is delivered with the next frame, so make sure there is one.
            ui.ctx().request_repaint();
            ui.close();
        }
    });
}

/// Clicks move a text field's cursor, on the way to the menu and on it, which would drop the
/// selection that Cut and Copy are meant for. This holds it from the right-click until the menu goes.
fn keep_selection(field: &egui::Response) {
    let ctx = &field.ctx;
    let key = field.id.with("selection");
    let Some(mut state) = egui::TextEdit::load_state(ctx, field.id) else { return };
    let current = state.cursor.char_range();
    let right = field.contains_pointer() && ctx.input(|i| i.pointer.secondary_down() || i.pointer.secondary_released());
    if !right && !field.context_menu_opened() {
        ctx.data_mut(|d| d.insert_temp(key, current));
    } else if let Some(Some(before)) = ctx.data(|d| d.get_temp::<Option<egui::text::CCursorRange>>(key))
        && !before.is_empty()
        && current != Some(before)
    {
        state.cursor.set_char_range(Some(before));
        state.store(ctx, field.id);
    }
}

/// Gives a drop-down a name for screen readers.
fn named(response: &egui::Response, name: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, name));
}

/// A line of the note list, yours or shared with you.
struct Entry {
    id: String,
    theirs: bool,
    pinned: bool,
    title: String,
    preview: String,
    created: i64,
    modified: i64,
    /// Set for a shared note, either way round.
    mark: Option<String>,
}

/// One entry in the note list: the title over a quieter second line, both cut to fit, and a
/// third line for a shared note.
fn row(ui: &mut Ui, selected: bool, title: &str, second: &str, mark: Option<&str>) -> egui::Response {
    let height = if mark.is_some() { 61.0 } else { 44.0 };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::ListBoxOption,
            true,
            selected,
            format!("{title}, {second}{}", mark.map(|m| format!(", {m}")).unwrap_or_default()),
        )
    });
    let visuals = ui.visuals();
    if selected {
        ui.painter().rect_filled(rect, 6.0, visuals.selection.bg_fill);
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let strong = visuals.strong_text_color();
    let quiet = if selected { visuals.text_color() } else { visuals.weak_text_color() };
    let third = mark.map(|m| (m, 12.0, quiet, 41.0));
    for (text, size, color, y) in [(title, 14.5, strong, 5.0), (second, 12.0, quiet, 24.0)].into_iter().chain(third) {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 16.0);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(rect.min + egui::vec2(8.0, y), galley, color);
    }
    response
}

/// Pictures and files the note refers to, under the text.
/// `shared` is the id of a note shared with you, whose files are kept apart.
fn attachments(ui: &mut Ui, store: &mut Store, id: &str, shared: Option<&str>, text: &str, thumbs: &mut HashMap<(String, String), Thumb>) {
    let prefix = format!("(attachments/{id}/");
    for name in text.split(&prefix).skip(1).filter_map(|s| s.split(')').next()) {
        let key = (id.to_string(), name.to_string());
        let thumb = thumbs.entry(key).or_insert_with(|| {
            let (note, name) = (id.to_string(), name.to_string());
            let shared = shared.map(str::to_string);
            store.run(move |library, reply| {
                let picture = match file_of(library, &note, shared.as_deref(), &name) {
                    None => Picture::Missing,
                    Some(path) if padcraft_core::library::is_image(&name) => load_image(&path).map_or(Picture::File, Picture::Image),
                    Some(_) => Picture::File,
                };
                reply.send(Event::Picture { note, name, picture });
            });
            Thumb::Loading
        });
        match thumb {
            Thumb::Loading => {
                ui.small(format!("{name}: loading…"));
            }
            Thumb::Missing => {
                ui.small(format!("{name}: not here yet (still syncing?)"));
            }
            Thumb::Ready(texture) => {
                ui.add(
                    egui::Image::new(&*texture)
                        .max_width(ui.available_width().min(520.0))
                        .max_height(420.0)
                        .alt_text(name),
                );
            }
            Thumb::File => {
                ui.horizontal(|ui| {
                    ui.label(name);
                    if ui.button("Save a copy…").clicked()
                        && let Some(to) = rfd::FileDialog::new().set_file_name(name).save_file()
                    {
                        let (note, name) = (id.to_string(), name.to_string());
                        let shared = shared.map(str::to_string);
                        store.run(move |library, reply| {
                            let copied =
                                file_of(library, &note, shared.as_deref(), &name).map(|from| std::fs::read(from).and_then(|data| std::fs::write(to, data)));
                            if !matches!(copied, Some(Ok(()))) {
                                reply.send(Event::Message(format!("{name} could not be copied")));
                            }
                        });
                    }
                });
            }
        }
    }
}

fn file_of(library: &Library, note: &str, shared: Option<&str>, name: &str) -> Option<PathBuf> {
    match shared {
        Some(id) => library.received_attachment(id, name),
        None => library.attachment(note, name),
    }
}

fn load_image(path: &std::path::Path) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?.thumbnail(1200, 1200).to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw()))
}

fn local(ms: i64) -> DateTime<Local> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&Local)
}

fn days_ago(ms: i64) -> i64 {
    (Local::now().date_naive() - local(ms).date_naive()).num_days()
}

fn date(ms: i64) -> String {
    match days_ago(ms) {
        0 => local(ms).format("%H:%M").to_string(),
        _ => local(ms).format("%Y-%m-%d").to_string(),
    }
}

/// The list's section heading for a time.
fn age(ms: i64) -> String {
    match days_ago(ms) {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=7 => "Previous 7 Days".into(),
        8..=30 => "Previous 30 Days".into(),
        _ if local(ms).year() == Local::now().year() => local(ms).format("%B").to_string(),
        _ => local(ms).year().to_string(),
    }
}

fn apply_theme(ctx: &Context, theme: &str) {
    ctx.set_theme(match theme {
        "light" => egui::ThemePreference::Light,
        "dark" => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    });
    use egui::{Color32, Theme};
    for (theme, panel, paper, select, ink) in [
        (Theme::Light, (0xf2, 0xee, 0xe2), (0xff, 0xfd, 0xf7), (0xf7, 0xd7, 0x74), (0x16, 0x14, 0x0f)),
        (Theme::Dark, (0x23, 0x22, 0x1e), (0x1a, 0x19, 0x16), (0x6b, 0x4c, 0x05), (0xef, 0xe9, 0xdc)),
    ] {
        ctx.style_mut_of(theme, |style| {
            let rgb = |c: (u8, u8, u8)| Color32::from_rgb(c.0, c.1, c.2);
            let v = &mut style.visuals;
            v.panel_fill = rgb(panel);
            v.window_fill = rgb(panel);
            v.extreme_bg_color = rgb(paper);
            v.selection.bg_fill = rgb(select);
            v.selection.stroke.color = rgb(ink);
        });
    }
}

impl eframe::App for PadCraft {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.receive();
        self.update_tick(ctx);
        self.autosave(self.quitting);
        if self.unsaved() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Closing waits for the writes, with the window still alive to say so.
        if ctx.input(|i| i.viewport().close_requested()) && self.busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quitting = true;
            self.status = "Saving before closing…".into();
            self.close();
        }
        if self.quitting && !self.busy() {
            self.quitting = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.quitting {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if self.dialog.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.new_note();
        }
        egui::Panel::left("folders")
            .default_size(180.0)
            .size_range(140.0..=300.0)
            .show(ui, |ui| self.sidebar(ui));
        egui::Panel::left("list")
            .default_size(270.0)
            .size_range(200.0..=440.0)
            .show(ui, |ui| self.list(ui));
        if !self.status.is_empty() {
            egui::Panel::bottom("status").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&self.status);
                    if ui.small_button("Dismiss").clicked() {
                        self.status.clear();
                    }
                });
            });
        }
        let paper = ui.visuals().extreme_bg_color;
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(paper))
            .show(ui, |ui| self.editor(ui));
        dialogs::show(self, &ui.ctx().clone());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Start the new version only once everything is written.
        if self.finish(Duration::from_secs(60)) {
            self.updates.restart_if_installed();
        }
    }
}

/// Leaves guests of a locked note a current copy.
fn publish(library: &Library, reply: &store::Reply, id: &str, password: &str) {
    if let Err(e) = library.publish_locked(id, password) {
        reply.send(Event::Message(format!("The shared copy was not updated: {e}")));
    }
}
