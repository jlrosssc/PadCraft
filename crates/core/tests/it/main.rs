#![allow(clippy::unwrap_used)]
use padcraft_core::{Library, Note, SaveOutcome, lock, markdown};

fn library() -> Library {
    let dir = std::env::temp_dir().join(format!("nc-core-{}", padcraft_core::random_hex(8).unwrap()));
    Library::open(dir).unwrap()
}

fn edit(n: &Note, body: &str) -> Note {
    Note {
        body: body.into(),
        ..n.clone()
    }
}

#[test]
fn two_computers_editing_different_lines_both_survive() {
    let lib = library();
    let base = lib.create("List\n\nmilk\n\neggs", None).unwrap();
    lib.save(&base, &edit(&base, "List\n\noat milk\n\neggs")).unwrap();
    let out = lib.save(&base, &edit(&base, "List\n\nmilk\n\neggs\n\nbread")).unwrap();
    assert!(matches!(out, SaveOutcome::Merged(_)));
    let body = lib.read(&base.id).unwrap().body;
    assert!(body.contains("oat milk") && body.contains("bread"), "{body}");
}

#[test]
fn overlapping_edits_make_a_copy_and_lose_nothing() {
    let lib = library();
    let base = lib.create("one", None).unwrap();
    lib.save(&base, &edit(&base, "theirs")).unwrap();
    let SaveOutcome::Conflict { current, copy } = lib.save(&base, &edit(&base, "mine")).unwrap() else {
        panic!("no conflict")
    };
    assert_eq!(current.body, "theirs");
    assert!(copy.body.contains("mine"));
    assert_eq!(lib.notes().unwrap().0.len(), 2);
}

#[test]
fn a_sync_clients_conflict_file_shows_as_its_own_note() {
    let lib = library();
    let n = lib.create("hello", None).unwrap();
    let path = lib.root().join("notes");
    std::fs::copy(path.join(format!("{}.md", n.id)), path.join(format!("{} (conflicted copy).md", n.id))).unwrap();
    let notes = lib.notes().unwrap().0;
    assert_eq!(notes.len(), 2);
    assert_eq!(notes.iter().filter(|n| n.is_sync_copy()).count(), 1);
}

#[test]
fn names_cannot_leave_the_library() {
    let lib = library();
    assert!(lib.read("../../etc/passwd").is_err());
    assert!(lib.attachment("..", "x").is_none());
    assert!(lib.share("../x").is_none());
}

#[test]
fn locked_body_needs_the_password() {
    let (info, sealed) = lock::encrypt("pw", "Secret", "Secret\nthe code is 42").unwrap();
    assert!(!sealed.contains("42"));
    assert!(lock::decrypt("nope", &info, &sealed).is_err());
    assert!(lock::decrypt("pw", &info, &sealed).unwrap().contains("42"));
}

#[test]
fn shares_expire_revoke_and_refuse_locked_notes() {
    let lib = library();
    let n = lib.create("x", None).unwrap();
    assert!(lib.share(&lib.create_share(&n.id, false, "", Some(0)).unwrap().token).is_none());
    let s = lib.create_share(&n.id, true, "Sam", None).unwrap();
    assert!(lib.share(&s.token).is_some());
    lib.revoke_share(&s.token).unwrap();
    assert!(lib.share(&s.token).is_none());
    let (info, sealed) = lock::encrypt("pw", "x", "x").unwrap();
    lib.update(&n.id, |n| {
        n.meta.lock = Some(info);
        n.body = sealed;
    })
    .unwrap();
    assert!(lib.create_share(&n.id, false, "", None).is_err());
}

#[test]
fn list_editing() {
    let mut t = String::from("a\nb");
    markdown::set_line_style(&mut t, 0, 3, markdown::LineStyle::Check);
    assert!(markdown::toggle_check(&mut t, 1));
    assert_eq!(t, "- [ ] a\n- [x] b");
    assert_eq!(markdown::continuation("3. milk").as_deref(), Some("4. "));
    assert_eq!(markdown::continuation("- [ ] ").as_deref(), Some(""));
}

#[test]
fn copying_to_another_folder_repairs_blank_files_and_keeps_others() {
    let (from, to) = (library(), library());
    let a = from.create("first", None).unwrap();
    let b = from.create("second", None).unwrap();
    std::fs::write(to.root().join("notes").join(format!("{}.md", a.id)), "").unwrap();
    to.put(&edit(&b, "newer here")).unwrap();
    from.copy_into(&to).unwrap();
    assert_eq!(to.read(&a.id).unwrap().body, "first");
    assert_eq!(to.read(&b.id).unwrap().body, "newer here");
}
