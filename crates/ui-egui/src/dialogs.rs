//! The windows on top of the main one.

use egui::{Context, Id, Modal};
use padcraft_core::config::{Config, cloud_folders};

use crate::{PadCraft, edit_menu};

pub enum Dialog {
    Settings {
        draft: Config,
        copy_notes: bool,
    },
    Share {
        note: String,
        write: bool,
        web: bool,
        label: String,
        days: u32,
    },
    Folder {
        id: Option<String>,
        name: String,
    },
    AddShared {
        link: String,
    },
    LockShared {
        id: String,
        password: String,
        again: String,
    },
    Lock {
        password: String,
        again: String,
    },
    ConfirmPurge(Vec<String>),
    ConfirmDeleteFolder(String),
}

fn buttons(ui: &mut egui::Ui, ok: &str) -> (bool, bool) {
    ui.add_space(8.0);
    ui.horizontal(|ui| (ui.button(ok).clicked(), ui.button("Cancel").clicked())).inner
}

pub fn show(app: &mut PadCraft, ctx: &Context) {
    let Some(mut dialog) = app.dialog.take() else { return };
    let mut keep = true;
    let modal = Modal::new(Id::unique("dialog")).show(ctx, |ui| {
        ui.set_width(460.0);
        match &mut dialog {
            Dialog::Settings { draft, copy_notes } => {
                ui.heading("Settings");
                ui.add_space(6.0);
                ui.strong("Where notes are kept");
                ui.label("To use your notes on several computers, pick a folder inside OneDrive, Nextcloud, Dropbox or another sync client, and choose the same folder on each computer.");
                let mut path = draft.library.display().to_string();
                ui.horizontal(|ui| {
                    let field = ui.add(egui::TextEdit::singleline(&mut path).desired_width(360.0));
                    edit_menu(&field);
                    if field.changed() {
                        draft.library = path.clone().into();
                    }
                    if ui.button("Browse…").clicked()
                        && let Some(dir) = rfd::FileDialog::new().pick_folder()
                    {
                        draft.library = dir;
                    }
                });
                if crate::store::is_network_folder(&draft.library) {
                    ui.colored_label(ui.visuals().warn_fg_color, crate::store::NETWORK_WARNING);
                }
                let found = cloud_folders();
                if !found.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Found:");
                        for (name, dir) in found {
                            if ui.button(&name).on_hover_text(dir.display().to_string()).clicked() {
                                draft.library = crate::store::folder_inside(&dir);
                            }
                        }
                    });
                }
                ui.label(app.describe(&draft.library));
                if draft.library != app.config.library {
                    ui.checkbox(copy_notes, "Copy my current notes there");
                }
                ui.separator();
                ui.strong("Sharing with people outside your account");
                ui.checkbox(&mut draft.share_enabled, "Answer share links while PadCraft is open");
                ui.horizontal(|ui| {
                    ui.label("Port");
                    ui.add(egui::DragValue::new(&mut draft.share_port).range(1024..=65535));
                });
                ui.label("Your name, as people you share with see it");
                let name = ui.add(egui::TextEdit::singleline(&mut draft.name).hint_text(Config::default().display_name()).desired_width(440.0));
                edit_menu(&name);
                ui.label("Public address (optional)");
                let address = ui.add(egui::TextEdit::singleline(&mut draft.public_url).hint_text("https://my-computer.example.ts.net").desired_width(440.0));
                edit_menu(&address);
                ui.small("Without one, links use this computer's network address and work only on your network or VPN. The connection is plain HTTP; for the internet use an HTTPS front such as Tailscale Funnel.");
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Appearance");
                    for (value, name) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
                        ui.selectable_value(&mut draft.theme, value.to_string(), name);
                    }
                });
                ui.separator();
                ui.strong("Updates");
                ui.checkbox(&mut draft.check_updates, "Check GitHub for new versions");
                if ui.button("Check now").clicked() {
                    app.check_for_updates(true);
                }
                if let Some(answer) = app.update_status() {
                    ui.label(answer);
                }
                let (ok, cancel) = buttons(ui, "Apply");
                if ok {
                    keep = !app.apply_settings(draft.clone(), *copy_notes, ui.ctx());
                }
                keep &= !cancel;
            }
            Dialog::Share { note, write, web, label, days } => {
                ui.heading("Share with someone outside your account");
                if !app.config.share_enabled {
                    ui.label("Share links are not being answered on this computer.");
                    if ui.button("Turn sharing on").clicked() {
                        app.config.share_enabled = true;
                        app.save_config();
                        app.restart_server();
                    }
                } else if app.server.is_none() {
                    ui.colored_label(ui.visuals().error_fg_color, "The share server could not start. Check the port in Settings.");
                } else {
                    ui.small("Links work while PadCraft is open on this computer. Anyone who has a link gets its access.");
                }
                ui.separator();
                let locked = app.notes.iter().any(|n| n.id == *note && n.is_locked());
                *web &= !locked;
                ui.horizontal(|ui| {
                    ui.selectable_value(web, false, "PadCraft (encrypted, one person)");
                    ui.add_enabled_ui(!locked, |ui| ui.selectable_value(web, true, "Web browser"));
                });
                if locked {
                    ui.small("This note is locked: they see your last saved text. Their changes arrive while you have it unlocked.");
                }
                if *web {
                    ui.colored_label(ui.visuals().warn_fg_color, "Anyone with this link gets in, and over a plain http:// address it can be read on the network.");
                } else {
                    ui.small("They add it with “Add shared…”. Only the first PadCraft to use the link is let in.");
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(write, false, "Can read");
                    ui.selectable_value(write, true, "Can read and write");
                });
                ui.add(egui::TextEdit::singleline(label).hint_text("Who is it for? (only you see this)").desired_width(440.0));
                ui.horizontal(|ui| {
                    ui.label("Expires after");
                    ui.add(egui::DragValue::new(days).range(0..=365));
                    ui.label(if *days == 0 { "days (never)" } else { "days" });
                });
                if ui.button("Create link and copy it").clicked() {
                    app.create_share(note, *write, *web, label.trim(), (*days > 0).then_some(*days));
                    label.clear();
                }
                ui.separator();
                let shares: Vec<_> = app.shares.iter().filter(|s| s.note == *note).cloned().collect();
                if shares.is_empty() {
                    ui.label("No links for this note yet.");
                }
                egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for share in shares {
                        ui.horizontal(|ui| {
                            ui.label(if share.write { "Read and write" } else { "Read only" });
                            ui.label(if share.label.is_empty() { "(unnamed)" } else { &share.label });
                            match &share.app {
                                None => ui.small("web"),
                                Some(a) if a.claim.is_some() => ui.small("PadCraft, in use"),
                                Some(_) => ui.small("PadCraft, not used yet"),
                            };
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(share.link(&app.config.share_base()));
                                app.status = "Link copied".into();
                            }
                            if ui.button("Turn off").clicked() {
                                app.revoke_share(&share.token);
                            }
                        });
                    }
                });
                ui.add_space(8.0);
                if !app.status.is_empty() {
                    ui.label(&app.status);
                }
                keep = !ui.button("Done").clicked();
            }
            Dialog::LockShared { id, password, again } => {
                ui.heading("Lock your copy");
                ui.label("Your password, for this copy only; the owner never gets it. A forgotten password cannot be recovered. Nothing is received or sent while it is locked.");
                ui.add(egui::TextEdit::singleline(password).password(true).hint_text("Password"));
                ui.add(egui::TextEdit::singleline(again).password(true).hint_text("Password again"));
                let matching = !password.is_empty() && password == again;
                if !matching && !again.is_empty() {
                    ui.label("The passwords do not match");
                }
                let (ok, cancel) = buttons(ui, "Lock");
                if ok && matching {
                    app.lock_theirs(id, password);
                    keep = false;
                }
                keep &= !cancel;
            }
            Dialog::AddShared { link } => {
                ui.heading("Add a note shared with you");
                ui.label("Paste the link you were sent. The note appears in your list until the owner turns the link off.");
                let field = ui.add(egui::TextEdit::singleline(link).hint_text("https://…/s/…").desired_width(440.0));
                edit_menu(&field);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let valid = padcraft_share::client::parse_link(link);
                if !link.trim().is_empty() && valid.is_none() {
                    ui.colored_label(ui.visuals().warn_fg_color, "That is not a PadCraft share link.");
                }
                let (ok, cancel) = buttons(ui, "Add");
                if (ok || enter)
                    && let Some(url) = valid
                {
                    app.add_shared(url);
                    keep = false;
                }
                keep &= !cancel;
            }
            Dialog::Folder { id, name } => {
                ui.heading(if id.is_some() { "Rename folder" } else { "New folder" });
                let field = ui.add(egui::TextEdit::singleline(name).hint_text("Name"));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if !enter {
                    field.request_focus();
                }
                let (ok, cancel) = buttons(ui, "Save");
                if (ok || enter) && !name.trim().is_empty() {
                    app.save_folder(id.as_deref(), name);
                    keep = false;
                }
                keep &= !cancel;
            }
            Dialog::Lock { password, again } => {
                ui.heading("Lock this note");
                ui.label("The text is encrypted with this password. There is no way to recover a forgotten password. The title stays visible. Web links stop working; PadCraft links keep showing your last saved text.");
                ui.add(egui::TextEdit::singleline(password).password(true).hint_text("Password"));
                ui.add(egui::TextEdit::singleline(again).password(true).hint_text("Password again"));
                let (ok, cancel) = buttons(ui, "Lock");
                if ok {
                    if password.is_empty() || password != again {
                        app.status = "The passwords do not match".into();
                        ui.label(&app.status);
                    } else {
                        app.lock_open_note(password);
                        keep = false;
                    }
                }
                keep &= !cancel;
            }
            Dialog::ConfirmPurge(ids) => {
                ui.heading("Delete for good?");
                ui.label(format!("{} note(s) will be removed from every computer. This cannot be undone.", ids.len()));
                let (ok, cancel) = buttons(ui, "Delete");
                if ok {
                    app.purge(ids);
                }
                keep = !(ok || cancel);
            }
            Dialog::ConfirmDeleteFolder(id) => {
                ui.heading("Delete this folder?");
                ui.label("Its notes move to Recently Deleted.");
                let (ok, cancel) = buttons(ui, "Delete folder");
                if ok {
                    app.delete_folder(id);
                }
                keep = !(ok || cancel);
            }
        }
    });
    if keep && !modal.should_close() {
        app.dialog = Some(dialog);
    }
}
