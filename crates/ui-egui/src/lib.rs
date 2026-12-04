//! PadCraft's window: folders, the note list and the editor.

mod dialogs;
mod editor;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local};
use egui::{Context, Key, Modifiers, RichText, Ui};
use padcraft_core::config::Config;
use padcraft_core::markdown::{self, LineStyle};
use padcraft_core::{Folder, Library, Note, SaveOutcome, lock};

use dialogs::Dialog;

const AUTOSAVE: Duration = Duration::from_millis(700);
const POLL: Duration = Duration::from_secs(2);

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
    changed: Option<Instant>,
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
            fresh,
        }
    }

    fn needs_password(&self) -> bool {
        self.base.is_locked() && self.password.is_none()
    }
}

pub struct PadCraft {
    config: Config,
    library: Option<Library>,
    notes: Vec<Note>,
    folders: Vec<Folder>,
    view: View,
    search: String,
    open: Option<Open>,
    unlock: String,
    dialog: Option<Dialog>,
    server: Option<padcraft_share::Server>,
    status: String,
    problems: Vec<String>,
    fingerprint: u64,
    polled: Instant,
    thumbs: HashMap<PathBuf, Option<egui::TextureHandle>>,
    focus_editor: bool,
}

impl PadCraft {
    pub fn new(ctx: &Context, config: Config) -> PadCraft {
        apply_theme(ctx, &config.theme);
        let mut app = PadCraft {
            config,
            library: None,
            notes: Vec::new(),
            folders: Vec::new(),
            view: View::All,
            search: String::new(),
            open: None,
            unlock: String::new(),
            dialog: None,
            server: None,
            status: String::new(),
            problems: Vec::new(),
            fingerprint: 0,
            polled: Instant::now(),
            thumbs: HashMap::new(),
            focus_editor: false,
        };
        match Library::open(&app.config.library) {
            Ok(library) => {
                if let Err(e) = library.purge_expired() {
                    app.status = e.to_string();
                }
                app.library = Some(library);
            }
            Err(e) => app.status = format!("Cannot open {}: {e}", app.config.library.display()),
        }
        app.reload();
        app.restart_server();
        if let Some(first) = app.visible().first().cloned() {
            app.select(&first);
        }
        app
    }

    fn report<T>(&mut self, result: padcraft_core::Result<T>) -> Option<T> {
        result.map_err(|e| self.status = e.to_string()).ok()
    }

    fn save_config(&mut self) {
        let result = self.config.save();
        self.report(result);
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

    fn reload(&mut self) {
        let Some(library) = self.library.clone() else { return };
        self.fingerprint = library.fingerprint();
        self.folders = library.folders();
        if let Some((notes, problems)) = self.report(library.notes()) {
            self.notes = notes;
            self.problems = problems;
        }
        // Follow a change made elsewhere to the note on screen.
        let Some(open) = &mut self.open else { return };
        match self.notes.iter().find(|n| n.id == open.base.id) {
            Some(disk) if *disk != open.base => {
                if open.changed.is_some() {
                    self.flush();
                } else if let Some(password) = open.password.clone()
                    && let Some(info) = &disk.meta.lock
                    && let Ok(text) = lock::decrypt(&password, info, &disk.body)
                {
                    open.base = disk.clone();
                    open.text = text;
                } else {
                    *open = Open::new(disk.clone(), false);
                }
            }
            None if open.changed.is_none() => self.open = None,
            _ => {}
        }
    }

    /// Writes the open note if it has unsaved changes. False if it could not be written.
    fn flush(&mut self) -> bool {
        let Some(library) = self.library.clone() else { return true };
        let Some(open) = &mut self.open else { return true };
        if open.changed.is_none() {
            return true;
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
                    return false;
                }
            }
        } else {
            new.body = open.text.clone();
        }
        match library.save(&open.base, &new) {
            Ok(outcome) => {
                open.changed = None;
                match &outcome {
                    SaveOutcome::Saved(_) => {}
                    SaveOutcome::Merged(_) => self.status = "Combined with changes from another computer".into(),
                    SaveOutcome::Conflict { .. } => {
                        self.status = "This note was also changed elsewhere. Your version is saved as a conflicted copy.".into();
                    }
                }
                let saved = outcome.note().clone();
                if !matches!(outcome, SaveOutcome::Saved(_)) {
                    match (&open.password, &saved.meta.lock) {
                        (Some(p), Some(info)) => match lock::decrypt(p, info, &saved.body) {
                            Ok(text) => open.text = text,
                            Err(_) => open.password = None,
                        },
                        (_, None) => open.text = saved.body.clone(),
                        (None, Some(_)) => {}
                    }
                }
                open.base = saved;
                self.reload();
                true
            }
            Err(e) => {
                self.status = format!("Not saved: {e}");
                false
            }
        }
    }

    /// Saves and closes the open note, dropping one that was created and left empty.
    fn close(&mut self) -> bool {
        if !self.flush() {
            return false;
        }
        if let Some(open) = self.open.take()
            && open.fresh
            && !open.base.is_locked()
            && open.text.trim().is_empty()
            && let Some(library) = self.library.clone()
        {
            let result = library.purge(&open.base.id);
            self.report(result);
            self.reload();
        }
        true
    }

    fn select(&mut self, id: &str) {
        if self.open.as_ref().is_some_and(|o| o.base.id == id) || !self.close() {
            return;
        }
        self.unlock.clear();
        self.open = self.notes.iter().find(|n| n.id == id).map(|n| Open::new(n.clone(), false));
    }

    fn new_note(&mut self) {
        if !self.close() {
            return;
        }
        let Some(library) = self.library.clone() else { return };
        let folder = match &self.view {
            View::Folder(f) => Some(f.clone()),
            View::Trash | View::Tag(_) => {
                self.view = View::All;
                None
            }
            View::All => None,
        };
        let created = library.create("", folder.as_deref());
        if let Some(note) = self.report(created) {
            self.search.clear();
            self.open = Some(Open::new(note, true));
            self.focus_editor = true;
            self.reload();
        }
    }

    fn change_open(&mut self, change: impl FnOnce(&mut Note)) {
        if !self.flush() {
            return;
        }
        let (Some(library), Some(open)) = (self.library.clone(), &mut self.open) else {
            return;
        };
        let updated = library.update(&open.base.id, change);
        match updated {
            Ok(note) => open.base = note,
            Err(e) => self.status = e.to_string(),
        }
        self.reload();
    }

    fn lock_open_note(&mut self, password: &str) {
        if !self.flush() {
            return;
        }
        let Some(open) = &self.open else { return };
        if open.text.contains(&format!("attachments/{}/", open.base.id)) {
            self.status = "Notes with attachments cannot be locked: the files would not be encrypted.".into();
            return;
        }
        match lock::encrypt(password, &markdown::title(&open.text), &open.text) {
            Ok((info, body)) => {
                let id = open.base.id.clone();
                self.change_open(|n| {
                    n.meta.lock = Some(info);
                    n.body = body;
                });
                // Earlier plain versions must not outlive the lock.
                if let Some(library) = &self.library {
                    let _ = std::fs::remove_dir_all(library.root().join("history").join(&id));
                    for share in library.shares().into_iter().filter(|s| s.note == id) {
                        let _ = library.revoke_share(&share.token);
                    }
                }
                if let Some(open) = &mut self.open {
                    open.text.clear();
                    open.password = None;
                }
                self.status = "Locked".into();
            }
            Err(e) => self.status = e.to_string(),
        }
    }

    fn remove_lock(&mut self) {
        if !self.flush() {
            return;
        }
        let Some(open) = &mut self.open else { return };
        if open.password.take().is_none() {
            return;
        }
        let text = open.text.clone();
        self.change_open(|n| {
            n.meta.lock = None;
            n.body = text;
        });
    }

    fn save_folder(&mut self, id: Option<&str>, name: &str) {
        let Some(library) = self.library.clone() else { return };
        match id {
            Some(id) => {
                let result = library.rename_folder(id, name);
                self.report(result);
            }
            None => {
                let result = library.create_folder(name);
                if let Some(folder) = self.report(result) {
                    self.view = View::Folder(folder.id);
                }
            }
        }
        self.reload();
    }

    fn delete_folder(&mut self, id: &str) {
        if !self.close() {
            return;
        }
        if let Some(library) = self.library.clone() {
            let result = library.delete_folder(id);
            self.report(result);
        }
        self.view = View::All;
        self.reload();
    }

    fn purge(&mut self, ids: &[String]) {
        self.open = None;
        if let Some(library) = self.library.clone() {
            for id in ids {
                let result = library.purge(id);
                self.report(result);
            }
        }
        self.reload();
    }

    /// Returns false if the new settings could not be used.
    fn apply_settings(&mut self, new: Config, copy_notes: bool, ctx: &Context) -> bool {
        if new.library != self.config.library {
            if !new.library.is_absolute() {
                self.status = "The folder must be a full path".into();
                return false;
            }
            if !self.close() {
                return false;
            }
            let opened = Library::open(&new.library).and_then(|library| {
                if copy_notes && let Some(old) = &self.library {
                    old.copy_into(&library)?;
                }
                Ok(library)
            });
            let Some(library) = self.report(opened) else { return false };
            self.library = Some(library);
            self.view = View::All;
            self.thumbs.clear();
        }
        self.config = new;
        self.save_config();
        apply_theme(ctx, &self.config.theme);
        self.restart_server();
        self.reload();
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
        let count = self.notes.iter().filter(live).count();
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
        if let Some(view) = view
            && self.close()
        {
            self.view = view;
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            if ui.button("Settings…").clicked() {
                self.dialog = Some(Dialog::Settings {
                    draft: self.config.clone(),
                    copy_notes: true,
                });
            }
            if let Some(server) = &self.server {
                ui.small(format!("Sharing on, port {}", server.addr.port()));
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
        let mut pick = None;
        let mut section = String::new();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if ids.is_empty() {
                ui.label("No notes");
            }
            for id in &ids {
                let Some(note) = self.notes.iter().find(|n| n.id == *id) else { continue };
                let heading = if note.meta.pinned {
                    "Pinned".to_string()
                } else if self.config.sort == "title" {
                    "Notes".to_string()
                } else {
                    age(if self.config.sort == "created" {
                        note.meta.created
                    } else {
                        note.meta.modified
                    })
                };
                if heading != section {
                    ui.add_space(6.0);
                    ui.small(RichText::new(&heading).strong());
                    section = heading;
                }
                let selected = self.open.as_ref().is_some_and(|o| o.base.id == *id);
                let mut title = note.title();
                if note.is_sync_copy() {
                    title = format!("{title} (sync copy)");
                }
                let second = format!("{}  {}", date(note.meta.modified), note.preview());
                if row(ui, selected, &title, &second).clicked() {
                    pick = Some(id.clone());
                }
            }
        });
        if let Some(id) = pick {
            self.select(&id);
        }
    }

    fn editor(&mut self, ui: &mut Ui) {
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
                if ui.button("Unlock").clicked() || enter {
                    if let Some(open) = &mut self.open
                        && let Some(info) = &open.base.meta.lock
                    {
                        match lock::decrypt(&self.unlock, info, &open.base.body) {
                            Ok(text) => {
                                open.text = text;
                                open.password = Some(self.unlock.clone());
                                self.status.clear();
                            }
                            Err(e) => self.status = e.to_string(),
                        }
                    }
                    self.unlock.clear();
                }
                if ui.button("Delete").clicked() {
                    self.change_open(|n| n.meta.trashed = Some(padcraft_core::now_ms()));
                    self.open = None;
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
                self.change_open(|n| n.meta.pinned = !pinned);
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
                self.change_open(|n| n.meta.folder = target);
            }
            if locked {
                if ui.button("Lock now").clicked()
                    && self.flush()
                    && let Some(open) = &mut self.open
                {
                    open.password = None;
                    open.text.clear();
                }
                if ui.button("Remove lock").clicked() {
                    self.remove_lock();
                }
            } else {
                if ui.button("Lock…").clicked() {
                    self.dialog = Some(Dialog::Lock {
                        password: String::new(),
                        again: String::new(),
                    });
                }
                if ui.button("Share…").clicked() && self.flush() {
                    self.status.clear();
                    self.dialog = Some(Dialog::Share {
                        note: id.clone(),
                        write: false,
                        label: String::new(),
                        days: 0,
                    });
                }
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
                self.open = None;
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

        let library = self.library.clone();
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
        if let (false, Some(library)) = (attach.is_empty(), &library) {
            for path in attach {
                match library.attach(&id, &path) {
                    Ok(link) => {
                        if !open.text.is_empty() && !open.text.ends_with('\n') {
                            open.text.push('\n');
                        }
                        open.text.push_str(&link);
                        open.text.push('\n');
                        changed = true;
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
        }
        if let Some((a, b)) = select {
            changed = true;
            state.cursor.set_char_range(Some(editor::cursor_range(a, b)));
            state.store(ui.ctx(), editor_id);
            ui.memory_mut(|m| m.request_focus(editor_id));
        }

        let thumbs = &mut self.thumbs;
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
            if let Some(library) = &library {
                attachments(ui, library, &id, &open.text, thumbs);
            }
        });
        if changed {
            open.changed = Some(Instant::now());
        }
    }
}

/// Gives a drop-down a name for screen readers.
fn named(response: &egui::Response, name: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, name));
}

/// One entry in the note list: the title over a quieter second line, both cut to fit.
fn row(ui: &mut Ui, selected: bool, title: &str, second: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, format!("{title}, {second}")));
    let visuals = ui.visuals();
    if selected {
        ui.painter().rect_filled(rect, 6.0, visuals.selection.bg_fill);
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let strong = visuals.strong_text_color();
    let quiet = if selected { visuals.text_color() } else { visuals.weak_text_color() };
    for (text, size, color, y) in [(title, 14.5, strong, 5.0), (second, 12.0, quiet, 24.0)] {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 16.0);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(rect.min + egui::vec2(8.0, y), galley, color);
    }
    response
}

/// Pictures and files the note refers to, under the text.
fn attachments(ui: &mut Ui, library: &Library, id: &str, text: &str, thumbs: &mut HashMap<PathBuf, Option<egui::TextureHandle>>) {
    let prefix = format!("(attachments/{id}/");
    for name in text.split(&prefix).skip(1).filter_map(|s| s.split(')').next()) {
        let Some(path) = library.attachment(id, name) else {
            ui.small(format!("{name}: not here yet (still syncing?)"));
            continue;
        };
        if padcraft_core::library::is_image(name) {
            let texture = thumbs.entry(path.clone()).or_insert_with(|| load_image(ui.ctx(), &path));
            if let Some(texture) = texture {
                ui.add(
                    egui::Image::new(&*texture)
                        .max_width(ui.available_width().min(520.0))
                        .max_height(420.0)
                        .alt_text(name),
                );
                continue;
            }
        }
        ui.horizontal(|ui| {
            ui.label(name);
            if ui.button("Save a copy…").clicked()
                && let Some(to) = rfd::FileDialog::new().set_file_name(name).save_file()
            {
                let _ = std::fs::copy(&path, to);
            }
        });
    }
}

fn load_image(ctx: &Context, path: &std::path::Path) -> Option<egui::TextureHandle> {
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?.thumbnail(1200, 1200).to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
    Some(ctx.load_texture(path.display().to_string(), color, egui::TextureOptions::LINEAR))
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
        if self.open.as_ref().and_then(|o| o.changed).is_some_and(|t| t.elapsed() >= AUTOSAVE) {
            self.flush();
        }
        if self.polled.elapsed() >= POLL {
            self.polled = Instant::now();
            if self.library.as_ref().is_some_and(|l| l.fingerprint() != self.fingerprint) {
                self.reload();
            }
        }
        ctx.request_repaint_after(if self.open.as_ref().is_some_and(|o| o.changed.is_some()) {
            AUTOSAVE
        } else {
            POLL
        });
        if ctx.input(|i| i.viewport().close_requested()) && !self.flush() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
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
        self.close();
    }
}
