//! Drives the real window headlessly: keys in, files out.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use eframe::App;
use egui::{Key, Modifiers};
use egui_kittest::{Harness, kittest::Queryable};
use padcraft_core::{Library, config::Config};
use padcraft_ui_egui::PadCraft;

fn app(lib: &Library) -> Harness<'static, Option<PadCraft>> {
    let config = Config {
        library: lib.root().to_path_buf(),
        ..Config::default()
    };
    let mut harness = Harness::builder().with_size(egui::vec2(1200.0, 700.0)).build_ui_state(
        move |ui, app: &mut Option<PadCraft>| {
            let app = app.get_or_insert_with(|| PadCraft::new(ui.ctx(), config.clone()));
            app.logic(ui.ctx(), &mut eframe::Frame::_new_kittest());
            app.ui(ui, &mut eframe::Frame::_new_kittest());
        },
        None,
    );
    harness.run_steps(1);
    settle(&mut harness);
    harness
}

/// Lets the background work finish and the window take it in.
fn settle(h: &mut Harness<'static, Option<PadCraft>>) {
    let until = Instant::now() + Duration::from_secs(20);
    while h.state().as_ref().unwrap().busy() {
        assert!(Instant::now() < until, "still busy");
        std::thread::sleep(Duration::from_millis(5));
        h.run_steps(1);
    }
    h.run_steps(3);
}

fn library() -> Library {
    let dir = std::env::temp_dir().join(format!("nc-ui-{}", padcraft_core::random_hex(8).unwrap()));
    Library::open(dir).unwrap()
}

fn type_text(h: &mut Harness<'static, Option<PadCraft>>, text: &str) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(2);
}

fn press(h: &mut Harness<'static, Option<PadCraft>>, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    h.run_steps(3);
}

fn quit(h: &mut Harness<'static, Option<PadCraft>>) {
    h.state_mut().as_mut().unwrap().on_exit(None);
}

#[test]
fn typing_a_list_continues_it_and_saves() {
    let lib = library();
    let mut h = app(&lib);
    press(&mut h, Modifiers::COMMAND, Key::N);
    type_text(&mut h, "- [ ] milk");
    press(&mut h, Modifiers::NONE, Key::Enter);
    type_text(&mut h, "eggs");
    press(&mut h, Modifiers::NONE, Key::Enter);
    press(&mut h, Modifiers::NONE, Key::Enter);
    type_text(&mut h, "done");
    quit(&mut h);
    let notes = lib.notes().unwrap().0;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].body, "- [ ] milk\n- [ ] eggs\ndone");
}

#[test]
fn an_untouched_new_note_is_not_kept() {
    let lib = library();
    let mut h = app(&lib);
    press(&mut h, Modifiers::COMMAND, Key::N);
    quit(&mut h);
    assert!(lib.notes().unwrap().0.is_empty());
}

#[test]
fn typing_survives_a_change_from_another_computer() {
    let lib = library();
    let id = lib.create("Title\n\nfirst\n\nlast", None).unwrap().id;
    let mut h = app(&lib);
    h.get_by_role(egui::accesskit::Role::MultilineTextInput).focus();
    h.run_steps(2);
    press(&mut h, Modifiers::COMMAND, Key::End);
    type_text(&mut h, " mine");
    lib.update(&id, |n| n.body = "Title\n\ntheirs\n\nlast".into()).unwrap();
    quit(&mut h);
    let body = lib.read(&id).unwrap().body;
    assert!(body.contains("theirs") && body.contains("last mine"), "{body}");
}

#[test]
fn a_slow_disk_does_not_freeze_the_window_or_lose_typing() {
    let lib = library();
    let mut h = app(&lib);
    h.state().as_ref().unwrap().set_disk_delay(Duration::from_millis(800));
    let started = Instant::now();
    press(&mut h, Modifiers::COMMAND, Key::N);
    type_text(&mut h, "one");
    // Leaving the note sends a save that will take a while; keep working meanwhile.
    press(&mut h, Modifiers::COMMAND, Key::N);
    type_text(&mut h, "two");
    press(&mut h, Modifiers::COMMAND, Key::N);
    type_text(&mut h, "three");
    assert!(started.elapsed() < Duration::from_millis(800), "the window waited for the disk");
    quit(&mut h);
    let mut bodies: Vec<String> = lib.notes().unwrap().0.into_iter().map(|n| n.body).collect();
    bodies.sort();
    assert_eq!(bodies, ["one", "three", "two"]);
}

#[test]
fn typing_during_a_save_makes_no_conflict() {
    let lib = library();
    let mut h = app(&lib);
    h.state().as_ref().unwrap().set_disk_delay(Duration::from_millis(500));
    press(&mut h, Modifiers::COMMAND, Key::N);
    type_text(&mut h, "start");
    // Past the autosave pause, so a save is on its way while more is typed.
    std::thread::sleep(Duration::from_millis(900));
    h.run_steps(2);
    type_text(&mut h, " and more");
    quit(&mut h);
    let notes = lib.notes().unwrap().0;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].body, "start and more");
}

#[test]
fn a_change_from_another_computer_appears_by_itself() {
    let lib = library();
    let id = lib.create("old words", None).unwrap().id;
    let mut h = app(&lib);
    lib.update(&id, |n| n.body = "new words from elsewhere".into()).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while h.query_all_by_value("new words from elsewhere").next().is_none() {
        assert!(Instant::now() < until, "never appeared");
        std::thread::sleep(Duration::from_millis(100));
        h.run_steps(1);
    }
}

/// A real mouse click: move, press and release in separate frames.
fn mouse(h: &mut Harness<'static, Option<PadCraft>>, at: egui::Pos2, button: egui::PointerButton) -> Vec<egui::ViewportCommand> {
    let mut commands = Vec::new();
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(1);
        commands.extend(h.output().viewport_output.values().flat_map(|v| v.commands.clone()));
    }
    commands
}

/// Right-clicks the note and picks `item`; returns what the window system was asked for.
fn menu(h: &mut Harness<'static, Option<PadCraft>>, item: &str) -> Vec<egui::ViewportCommand> {
    let editor = h.get_by_role(egui::accesskit::Role::MultilineTextInput).rect();
    mouse(h, editor.left_top() + egui::vec2(120.0, 60.0), egui::PointerButton::Secondary);
    h.run_steps(3);
    let at = h.get_by_label(item).rect().center();
    mouse(h, at, egui::PointerButton::Primary)
}

#[test]
fn the_right_click_menu_pastes_copies_and_cuts() {
    let lib = library();
    let mut h = app(&lib);
    press(&mut h, Modifiers::COMMAND, Key::N);
    type_text(&mut h, "kept ");

    assert!(menu(&mut h, "Paste").contains(&egui::ViewportCommand::RequestPaste));
    // The window system answers on the very next frame.
    h.event(egui::Event::Paste("pasted".into()));
    h.run_steps(3);

    press(&mut h, Modifiers::COMMAND, Key::A);
    assert!(menu(&mut h, "Copy").contains(&egui::ViewportCommand::RequestCopy));
    h.event(egui::Event::Copy);
    h.run_steps(1);
    let copied = format!("{:?}", h.output().platform_output.commands);
    assert!(copied.contains("kept pasted"), "copied: {copied}");

    h.run_steps(3);
    assert!(menu(&mut h, "Cut").contains(&egui::ViewportCommand::RequestCut));
    h.event(egui::Event::Cut);
    h.run_steps(3);
    quit(&mut h);
    let bodies: Vec<String> = lib.notes().unwrap().0.into_iter().map(|n| n.body).collect();
    assert!(bodies.iter().all(String::is_empty), "{bodies:?}");
}

/// Steps the window until `done`, for work that waits on the shared-note thread.
fn wait(h: &mut Harness<'static, Option<PadCraft>>, what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(40);
    while !done() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(20));
        h.run_steps(1);
    }
    settle(h);
}

#[test]
fn a_shared_note_edited_offline_reaches_its_owner_and_revoking_removes_it() {
    let owner = library();
    let n = owner.create("Plans\nfrom owner", None).unwrap();
    let share = owner.create_app_share(&n.id, true, "", None).unwrap();
    let token = share.token.clone();
    let server = padcraft_share::start(owner.clone(), "127.0.0.1:0").unwrap();
    let address = server.addr.to_string();
    let url = share.link(&format!("http://{address}"));
    let guest = library();
    guest.add_received(&url, "Joe", true, "Plans\nfrom owner").unwrap();
    drop(server);

    // The owner is away: the guest still types, and it is kept.
    let mut h = app(&guest);
    h.get_by_label_contains("From Joe").click();
    h.run_steps(3);
    wait(&mut h, "offline mark", || true);
    h.get_by_role(egui::Role::MultilineTextInput).focus();
    h.run_steps(2);
    press(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "Plans\nfrom guest");
    wait(&mut h, "edit kept", || guest.received()[0].pending.is_some());

    let _server = padcraft_share::start(owner.clone(), &address).unwrap();
    wait(&mut h, "sent", || owner.read(&n.id).unwrap().body == "Plans\nfrom guest");
    wait(&mut h, "cleared", || guest.received()[0].pending.is_none());

    owner.revoke_share(&token).unwrap();
    wait(&mut h, "removed", || guest.received().is_empty());
    assert!(h.query_by_label_contains("From Joe").is_none());
}

#[test]
fn your_shared_notes_are_marked_in_the_list() {
    let lib = library();
    let n = lib.create("Roadmap", None).unwrap();
    lib.create("Diary", None).unwrap();
    lib.create_share(&n.id, true, "Bob", None).unwrap();
    let h = app(&lib);
    h.get_by_label_contains("» Shared with Bob · can edit");
    assert!(h.query_all_by_label_contains("» Shared").count() == 1);
}

#[test]
fn locking_your_note_keeps_the_padcraft_link_and_updates_what_the_guest_sees() {
    let lib = library();
    let n = lib.create("Title\nbefore", None).unwrap();
    let share = lib.create_app_share(&n.id, true, "", None).unwrap();
    lib.create_share(&n.id, false, "", None).unwrap();
    let server = padcraft_share::start(lib.clone(), "127.0.0.1:0").unwrap();
    let url = share.link(&format!("http://{}", server.addr));
    let me = [4u8; 32];
    padcraft_share::client::fetch(&url, &me).unwrap();

    let mut h = app(&lib);
    h.get_by_label("Lock…").click();
    h.run_steps(3);
    // The two password fields of the dialog.
    for i in 0..2 {
        let fields: Vec<_> = h.query_all_by_role(egui::Role::PasswordInput).collect();
        fields[i].focus();
        drop(fields);
        h.run_steps(2);
        type_text(&mut h, "pw");
    }
    h.get_by_label("Lock").click();
    h.run_steps(3);
    settle(&mut h);
    assert!(lib.read(&n.id).unwrap().is_locked());
    // The web link is off, the PadCraft one stays.
    assert_eq!(lib.shares().len(), 1);
    let seen = padcraft_share::client::fetch(&url, &me).unwrap();
    assert!(seen.locked);
    assert_eq!(seen.body.as_deref(), Some("Title\nbefore"));
}

#[test]
fn a_guest_can_lock_their_copy_and_open_it_again() {
    let lib = library();
    lib.add_received("http://127.0.0.1:1/p/x", "Joe", true, "Plans\nhidden words").unwrap();
    let mut h = app(&lib);
    h.get_by_label_contains("From Joe").click();
    h.run_steps(3);
    h.get_by_label("Lock…").click();
    h.run_steps(3);
    for i in 0..2 {
        let fields: Vec<_> = h.query_all_by_role(egui::Role::PasswordInput).collect();
        fields[i].focus();
        drop(fields);
        h.run_steps(2);
        type_text(&mut h, "mine");
    }
    h.get_by_label("Lock").click();
    h.run_steps(3);
    wait(&mut h, "locked", || lib.received()[0].lock.is_some());
    h.get_by_role(egui::Role::PasswordInput).focus();
    h.run_steps(2);
    type_text(&mut h, "mine");
    h.get_by_label("Unlock").click();
    h.run_steps(3);
    settle(&mut h);
    h.get_by_label("Remove lock").click();
    h.run_steps(3);
    wait(&mut h, "unlocked for good", || lib.received()[0].lock.is_none());
    assert_eq!(lib.received()[0].body, "Plans\nhidden words");
}

#[test]
fn sharing_asks_for_a_name_and_lists_the_person() {
    let lib = library();
    lib.create("Roadmap", None).unwrap();
    // Sharing already on, so nothing is written to the settings file.
    let config = Config {
        library: lib.root().to_path_buf(),
        share_enabled: true,
        share_port: 0,
        name: "Joe".into(),
        ..Config::default()
    };
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
        move |ui, app: &mut Option<PadCraft>| {
            let app = app.get_or_insert_with(|| PadCraft::new(ui.ctx(), config.clone()));
            app.logic(ui.ctx(), &mut eframe::Frame::_new_kittest());
            app.ui(ui, &mut eframe::Frame::_new_kittest());
        },
        None,
    );
    h.run_steps(1);
    settle(&mut h);
    h.get_by_label("Share…").click();
    h.run_steps(3);
    h.get_by_label("Create link and copy message").click();
    h.run_steps(3);
    assert!(lib.shares().is_empty(), "no link without a name");
    // The search box is the other single-line field; the dialog's comes last.
    // Search, then who it is for, then your own name.
    let fields: Vec<_> = h.query_all_by_role(egui::Role::TextInput).collect();
    fields[fields.len() - 2].focus();
    drop(fields);
    h.run_steps(2);
    type_text(&mut h, "Harold");
    h.get_by_label("Create link and copy message").click();
    h.run_steps(3);
    settle(&mut h);
    assert_eq!(lib.shares().len(), 1);
    lib.name_shares("Papa").unwrap();
    assert_eq!(lib.shares()[0].from, "Papa");
    h.get_by_label_contains("Harold · can read · has not added it yet");
    h.get_by_label_contains("Now send the copied message to Harold");

    let token = lib.shares()[0].token.clone();
    // The list scrolls: bring each control into view before clicking it.
    h.get_by_label("Edit").scroll_to_me();
    h.run_steps(20);
    h.get_by_label("Edit").click();
    h.run_steps(3);
    h.query_all_by_label("Can edit").last().unwrap().scroll_to_me();
    h.run_steps(20);
    h.query_all_by_label("Can edit").last().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Save changes").scroll_to_me();
    h.run_steps(20);
    h.get_by_label("Save changes").click();
    h.run_steps(3);
    settle(&mut h);
    let shares = lib.shares();
    assert!(shares.len() == 1 && shares[0].token == token && shares[0].write && shares[0].expires.is_none());
}

#[test]
fn a_guest_gets_files_and_adds_one_that_reaches_the_owner() {
    let owner = library();
    let n = owner.create("Plans", None).unwrap();
    let source = owner.root().join("map.txt");
    std::fs::write(&source, "the map").unwrap();
    let link = owner.attach(&n.id, &source).unwrap();
    owner.update(&n.id, |n| n.body = format!("Plans\n{link}\n")).unwrap();
    let share = owner.create_app_share(&n.id, true, "", None).unwrap();
    let server = padcraft_share::start(owner.clone(), "127.0.0.1:0").unwrap();
    let url = share.link(&format!("http://{}", server.addr));

    let guest = library();
    let added = guest.add_received(&url, "Joe", true, &owner.read(&n.id).unwrap().body).unwrap();
    let mut h = app(&guest);
    wait(&mut h, "file fetched", || guest.received_attachment(&added.id, "map.txt").is_some());
    h.get_by_label_contains("· can edit").click();
    h.run_steps(3);
    wait(&mut h, "note id known", || guest.received()[0].note == n.id);
    h.get_by_label("Attach…");

    let mine = guest.root().join("photo notes.txt");
    std::fs::write(&mine, "from the guest").unwrap();
    // As the Attach button does, without its file chooser.
    let markdown = guest.attach_received(&added.id, &mine).unwrap();
    let before = guest.received()[0].body.clone();
    guest
        .update_received(&added.id, |r| {
            r.pending = Some(padcraft_core::received::Pending {
                base: before.clone(),
                body: format!("{before}{markdown}\n"),
            });
        })
        .unwrap();
    wait(&mut h, "sent", || owner.read(&n.id).unwrap().body.contains("photo-notes.txt"));
    let name = padcraft_core::library::attachment_names(&owner.read(&n.id).unwrap().body, &n.id)
        .into_iter()
        .find(|f| f.contains("photo"))
        .unwrap();
    assert_eq!(std::fs::read_to_string(owner.attachment(&n.id, &name).unwrap()).unwrap(), "from the guest");
}
