#![allow(clippy::unwrap_used)]
use std::io::{Read, Write};

use padcraft_core::Library;
use padcraft_share::{Request, handle, start};

fn library() -> Library {
    let dir = std::env::temp_dir().join(format!("nc-share-{}", padcraft_core::random_hex(8).unwrap()));
    Library::open(dir).unwrap()
}

fn call(lib: &Library, method: &str, path: &str, body: &str) -> (u16, String) {
    let r = handle(
        lib,
        &Request {
            method: method.into(),
            path: path.into(),
            body: body.into(),
        },
    );
    (r.status, String::from_utf8_lossy(&r.body).into_owned())
}

#[test]
fn read_links_cannot_write_and_write_links_can() {
    let lib = library();
    let n = lib.create("hello", None).unwrap();
    let read = lib.create_share(&n.id, false, "", None).unwrap().token;
    let write = lib.create_share(&n.id, true, "", None).unwrap().token;
    assert_eq!(call(&lib, "GET", &format!("/s/{read}"), "").0, 200);
    assert_eq!(call(&lib, "POST", &format!("/s/{read}"), "base=hello&body=bad").0, 403);
    assert_eq!(call(&lib, "GET", &format!("/s/{read}/edit"), "").0, 404);
    assert_eq!(lib.read(&n.id).unwrap().body, "hello");
    assert_eq!(call(&lib, "POST", &format!("/s/{write}"), "base=hello&body=hi+there%0D%0Aline").0, 200);
    assert_eq!(lib.read(&n.id).unwrap().body, "hi there\nline");
}

#[test]
fn a_page_runs_nothing_from_the_note_and_leaks_no_other_note() {
    let lib = library();
    let other = lib.create("private", None).unwrap();
    let dir = lib.root().join("attachments").join(&other.id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("s.txt"), "secret").unwrap();
    let n = lib
        .create(
            &format!(
                "<script>x()</script>\n\n[a](javascript:alert(1)) ![t](https://tracker.example/p.png) [b](attachments/{}/s.txt)",
                other.id
            ),
            None,
        )
        .unwrap();
    let token = lib.create_share(&n.id, false, "", None).unwrap().token;
    let (_, page) = call(&lib, "GET", &format!("/s/{token}"), "");
    assert!(
        !page.contains("<script") && !page.contains("javascript:") && !page.contains("tracker.example"),
        "{page}"
    );
    assert_eq!(call(&lib, "GET", &format!("/s/{token}/a/s.txt"), "").0, 404);
    assert_eq!(call(&lib, "GET", &format!("/s/{token}/a/..%2F..%2Fnotes"), "").0, 404);
}

#[test]
fn deleted_notes_and_unknown_tokens_are_not_served_over_a_real_socket() {
    let lib = library();
    let n = lib.create("socket note", None).unwrap();
    let token = lib.create_share(&n.id, false, "", None).unwrap().token;
    let server = start(lib.clone(), "127.0.0.1:0").unwrap();
    let get = |path: &str| {
        let mut s = std::net::TcpStream::connect(server.addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    assert!(get(&format!("/s/{token}")).contains("socket note"));
    assert!(get("/s/0000").starts_with("HTTP/1.1 404"));
    lib.trash(&n.id).unwrap();
    assert!(get(&format!("/s/{token}")).starts_with("HTTP/1.1 404"));
}

#[test]
fn a_padcraft_link_is_sealed_tied_to_one_guest_and_ends_only_when_told() {
    use padcraft_share::client::{Failure, fetch, parse_link, push};
    let lib = library();
    let n = lib.create("Title\none\ntwo\nthree", None).unwrap();
    let share = lib.create_app_share(&n.id, true, "Bob", None).unwrap();
    let server = start(lib.clone(), "127.0.0.1:0").unwrap();
    let url = share.link(&format!("http://{}", server.addr));
    assert_eq!(parse_link(&format!(" {url} ")), Some(url.clone()));
    assert_eq!(parse_link("http://host/p/short"), None);
    assert_eq!(parse_link(&format!("Joe shared a note.\n3. Paste this.\n\n{url}\n")), Some(url.clone()));
    // Never a web page.
    assert_eq!(call(&lib, "GET", &format!("/s/{}", share.token), "").0, 404);

    let (me, thief) = ([7u8; 32], [9u8; 32]);
    let first = fetch(&url, &me).unwrap();
    assert!(first.write);
    assert_eq!(fetch(&url, &thief), Err(Failure::Claimed));
    assert_eq!(push(&url, &thief, first.body.as_deref().unwrap(), "stolen"), Err(Failure::Claimed));
    // Someone without the right owner key learns nothing and claims nothing.
    let mut wrong = url.clone();
    let end = if wrong.ends_with('0') { "1" } else { "0" };
    wrong.replace_range(wrong.len() - 1.., end);
    assert!(matches!(fetch(&wrong, &me), Err(Failure::Offline(_))));

    // Both sides change different lines while apart: both are kept.
    let mut owner = lib.read(&n.id).unwrap();
    let before = owner.clone();
    owner.body = "Title\nONE\ntwo\nthree".into();
    lib.save(&before, &owner).unwrap();
    let merged = push(&url, &me, first.body.as_deref().unwrap(), "Title\none\ntwo\nTHREE").unwrap();
    assert_eq!(merged.outcome, "merged");
    assert!(!merged.locked);
    assert_eq!(lib.read(&n.id).unwrap().body, "Title\nONE\ntwo\nTHREE");
    // The same line: the owner keeps theirs and gets the guest's as a copy.
    let clash = push(&url, &me, first.body.as_deref().unwrap(), "Title\nuno\ntwo\nthree").unwrap();
    assert_eq!(clash.outcome, "conflict");
    assert_eq!(lib.notes().unwrap().0.len(), 2);

    // A folder that has gone missing is not a revocation.
    let notes = lib.root().join("notes");
    let aside = lib.root().join("aside");
    std::fs::rename(&notes, &aside).unwrap();
    assert!(matches!(fetch(&url, &me), Err(Failure::Offline(_))));
    std::fs::rename(&aside, &notes).unwrap();

    lib.revoke_share(&share.token).unwrap();
    assert!(lib.shares().is_empty());
    assert_eq!(fetch(&url, &me), Err(Failure::Gone));
    drop(server);
    assert!(matches!(fetch(&url, &me), Err(Failure::Offline(_))));
}

#[test]
fn nothing_readable_crosses_the_network() {
    let lib = library();
    let n = lib.create("very secret words", None).unwrap();
    let share = lib.create_app_share(&n.id, false, "", None).unwrap();
    // Stand between the two and record both directions.
    let server = start(lib.clone(), "127.0.0.1:0").unwrap();
    let tap = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = share.link(&format!("http://{}", tap.local_addr().unwrap()));
    let to = server.addr;
    let wire = std::thread::spawn(move || {
        let (mut client, _) = tap.accept().unwrap();
        let mut up = std::net::TcpStream::connect(to).unwrap();
        let (mut from_client, mut to_server) = (client.try_clone().unwrap(), up.try_clone().unwrap());
        let sent = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = from_client.read(&mut buf) {
                seen.extend_from_slice(&buf[..n]);
                if to_server.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            seen
        });
        let mut back = Vec::new();
        up.read_to_end(&mut back).unwrap();
        client.write_all(&back).unwrap();
        client.shutdown(std::net::Shutdown::Both).unwrap();
        back.extend(sent.join().unwrap());
        back
    });
    let got = padcraft_share::client::fetch(&url, &[3u8; 32]).unwrap();
    assert_eq!(got.body.as_deref(), Some("very secret words"));
    let wire = String::from_utf8_lossy(&wire.join().unwrap()).into_owned();
    assert!(wire.contains("POST /p/"));
    assert!(!wire.contains("secret words") && !wire.contains(&share.token), "{wire}");
}

fn lock_note(lib: &Library, id: &str, password: &str, text: &str) {
    let (info, body) = padcraft_core::lock::encrypt(password, "Title", text).unwrap();
    lib.update(id, |n| {
        n.meta.lock = Some(info);
        n.body = body;
    })
    .unwrap();
}

#[test]
fn a_locked_note_serves_its_last_text_to_its_guest_and_takes_changes_only_while_unlocked() {
    use padcraft_share::client::{fetch, push};
    let lib = library();
    let n = lib.create("Title\nfirst", None).unwrap();
    let share = lib.create_app_share(&n.id, true, "", None).unwrap();
    let server = start(lib.clone(), "127.0.0.1:0").unwrap();
    let url = share.link(&format!("http://{}", server.addr));
    let me = [5u8; 32];

    // Locked before anyone added it: nothing to hand out yet.
    lock_note(&lib, &n.id, "pw", "Title\nfirst");
    let none = fetch(&url, &me).unwrap();
    assert!(none.locked && none.body.is_none());

    // Once there is a guest, a save while unlocked leaves them a copy; the files hold no text.
    lock_note(&lib, &n.id, "pw", "Title\nsecond version");
    lib.publish_locked(&n.id, "pw").unwrap();
    let seen = fetch(&url, &me).unwrap();
    assert!(seen.locked);
    assert_eq!(seen.body.as_deref(), Some("Title\nsecond version"));
    let record = std::fs::read_to_string(lib.root().join("appshares").join(format!("{}.json", share.token))).unwrap();
    assert!(!record.contains("second version"));

    // A change waits while locked.
    let before = lib.read(&n.id).unwrap().body;
    let held = push(&url, &me, "Title\nsecond version", "Title\nfrom guest").unwrap();
    assert!(held.locked);
    assert_eq!(lib.read(&n.id).unwrap().body, before);

    // Unlocked in the app (the server shares its memory), it is taken and kept encrypted.
    lib.set_unlocked(&n.id, Some("pw"));
    let taken = push(&url, &me, "Title\nsecond version", "Title\nfrom guest").unwrap();
    assert!(!taken.locked);
    let disk = lib.read(&n.id).unwrap();
    assert!(disk.is_locked() && !disk.body.contains("guest"));
    assert_eq!(
        padcraft_core::lock::decrypt("pw", disk.meta.lock.as_ref().unwrap(), &disk.body).unwrap(),
        "Title\nfrom guest"
    );
    lib.set_unlocked(&n.id, None);
    assert_eq!(fetch(&url, &me).unwrap().body.as_deref(), Some("Title\nfrom guest"));
}

#[test]
fn a_guests_own_lock_keeps_their_copy_unreadable_on_disk() {
    let lib = library();
    let n = lib.add_received("http://x/p/y", "Joe", true, "Title\nhidden words").unwrap();
    lib.lock_received(&n.id, "mine").unwrap();
    let file = || std::fs::read_to_string(lib.root().join("received").join(format!("{}.json", n.id))).unwrap();
    assert!(!file().contains("hidden words"));
    assert!(lib.received()[0].concealed && lib.received()[0].body.is_empty());
    // Nothing is lost by a change that arrives while it is locked.
    lib.update_received(&n.id, |r| r.write = false).unwrap();

    lib.set_received_unlocked(&n.id, Some("mine"));
    assert_eq!(lib.received()[0].body, "Title\nhidden words");
    lib.update_received(&n.id, |r| r.body = "Title\nnew words".into()).unwrap();
    assert!(!file().contains("new words"));
    lib.set_received_unlocked(&n.id, None);
    assert!(lib.unlock_received_for_good(&n.id).is_err());
    lib.set_received_unlocked(&n.id, Some("mine"));
    lib.unlock_received_for_good(&n.id).unwrap();
    assert!(file().contains("new words"));
}

#[test]
fn attachments_cross_both_ways_in_pieces_and_only_where_allowed() {
    use padcraft_share::client::{Failure, fetch, fetch_file, push_file};
    let lib = library();
    let n = lib.create("Files", None).unwrap();
    // Bigger than two pieces.
    let big: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
    let source = lib.root().join("big.bin");
    std::fs::write(&source, &big).unwrap();
    let link = lib.attach(&n.id, &source).unwrap();
    lib.update(&n.id, |n| n.body = format!("Files\n{link}")).unwrap();
    lib.create("other", None).unwrap();

    let write = lib.create_app_share(&n.id, true, "", None).unwrap();
    let read = lib.create_app_share(&n.id, false, "", None).unwrap();
    let server = start(lib.clone(), "127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.addr);
    let (url, ro) = (write.link(&base), read.link(&base));
    let me = [8u8; 32];
    assert_eq!(fetch(&url, &me).unwrap().note, n.id);

    let here = library();
    let to = here.root().join("got").join("big.bin");
    fetch_file(&url, &me, "big.bin", &to).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), big);
    // Only files the note mentions.
    assert!(matches!(fetch_file(&url, &me, "../../notes", &to), Err(Failure::Refused(_))));

    push_file(&url, &me, "ab12-up.bin", &source).unwrap();
    assert_eq!(std::fs::read(lib.attachment(&n.id, "ab12-up.bin").unwrap()).unwrap(), big);
    assert_eq!(push_file(&ro, &me, "no.bin", &source), Err(Failure::ReadOnly));
    assert!(matches!(push_file(&url, &me, "../escape", &source), Err(Failure::Refused(_))));
    // Never over a file that is there.
    let small = here.root().join("small");
    std::fs::write(&small, "x").unwrap();
    assert!(matches!(push_file(&url, &me, "big.bin", &small), Err(Failure::Refused(_))));
}
