//! Keeps notes shared with you up to date, on a thread of its own: the other computer may be
//! slow or away, and neither the window nor the notes folder should wait for it.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use egui::Context;
use padcraft_core::Library;
use padcraft_core::library::attachment_names;
use padcraft_core::received::Received;
use padcraft_share::client::{self, Failure, Remote};

const POLL: Duration = Duration::from_secs(5);

pub enum Ask {
    Add(String),
    Now,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Status {
    Offline,
    Online,
    /// Reachable, but the owner has the note locked.
    OwnerLocked,
}

pub enum News {
    Added(String),
    Online(String, Status),
    /// Something on disk changed.
    Changed,
    Message(String),
}

pub struct Guest {
    pub ask: Sender<Ask>,
    pub news: Receiver<News>,
}

impl Guest {
    pub fn start(ctx: &Context, library: Library) -> Guest {
        let (ask, asks) = channel();
        let (tell, news) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let say = |n: News| {
                let _ = tell.send(n);
                ctx.request_repaint();
            };
            let mut online = HashMap::new();
            let mut next = Some(Ask::Now);
            loop {
                if let Some(Ask::Add(url)) = next {
                    add(&library, &url, &say);
                }
                for note in library.received() {
                    let up = sync(&library, &note, &say);
                    if online.insert(note.id.clone(), up) != Some(up) {
                        say(News::Online(note.id, up));
                    }
                }
                next = match asks.recv_timeout(POLL) {
                    Ok(a) => Some(a),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
            }
        });
        Guest { ask, news }
    }
}

fn add(library: &Library, url: &str, say: &impl Fn(News)) {
    if let Some(known) = library.received().into_iter().find(|n| n.url == url) {
        say(News::Added(known.id));
        return;
    }
    let me = match library.identity() {
        Ok(me) => me,
        Err(e) => return say(News::Message(format!("Shared note not added: {e}"))),
    };
    let said = match client::fetch(url, &me) {
        Ok(r) => match library
            .add_received(url, &r.from, r.write, r.body.as_deref().unwrap_or_default())
            .and_then(|note| {
                if r.body.is_none() {
                    library.update_received(&note.id, |n| n.waiting = true)?;
                }
                Ok(note)
            }) {
            Ok(note) => {
                say(News::Changed);
                say(News::Added(note.id));
                return;
            }
            Err(e) => e.to_string(),
        },
        Err(Failure::Gone | Failure::ReadOnly) => "that link has expired or was turned off".into(),
        Err(Failure::Refused(why)) => why,
        Err(Failure::Claimed) => "someone else has already used that link. Ask the owner for a new one".into(),
        Err(Failure::Offline(why)) => {
            format!("the owner's computer did not answer. Check that PadCraft is open there with sharing on, and is up to date ({why})")
        }
    };
    say(News::Message(format!("Shared note not added: {said}")));
}

/// Brings one note up to date.
fn sync(library: &Library, note: &Received, say: &impl Fn(News)) -> Status {
    let title = note.title();
    let Ok(me) = library.identity() else { return Status::Offline };
    // A copy you have locked is only checked for the share ending: nothing is read or sent.
    // Files go before the text that mentions them.
    if !note.concealed
        && let Some(status) = upload(library, note, &me, say)
    {
        return status;
    }
    let result = match &note.pending {
        Some(p) => client::push(&note.url, &me, &p.base, &p.body),
        None => client::fetch(&note.url, &me),
    };
    match result {
        Ok(remote) => {
            if remote.outcome == "conflict" {
                say(News::Message(format!(
                    "\u{201c}{title}\u{201d} was changed by someone else too. The owner has your version as a conflicted copy."
                )));
            }
            let status = if remote.locked { Status::OwnerLocked } else { Status::Online };
            if !note.concealed {
                take(library, note, remote, say);
            }
            if status == Status::Online {
                download(library, &note.id, &me, say);
            }
            status
        }
        Err(Failure::Gone | Failure::Claimed) => {
            if library.remove_received(&note.id).is_ok() {
                say(News::Changed);
                say(News::Message(format!("\u{201c}{title}\u{201d} is no longer shared with you")));
            }
            Status::Online
        }
        Err(Failure::ReadOnly) => {
            let _ = library.update_received(&note.id, |n| {
                n.write = false;
                n.pending = None;
            });
            say(News::Changed);
            say(News::Message(format!(
                "\u{201c}{title}\u{201d} is now read only; your last change was not accepted"
            )));
            Status::Online
        }
        Err(Failure::Offline(_) | Failure::Refused(_)) => Status::Offline,
    }
}

/// Sends files you added. `Some` to stop there and try again later.
fn upload(library: &Library, note: &Received, me: &[u8; 32], say: &impl Fn(News)) -> Option<Status> {
    for name in &note.uploads {
        let Some(path) = library.received_attachment(&note.id, name) else {
            continue; // Not synced to this computer yet.
        };
        match client::push_file(&note.url, me, name, &path) {
            Ok(()) => {}
            // The text request that follows says what happened to the share.
            Err(Failure::Gone | Failure::Claimed | Failure::ReadOnly) => return None,
            Err(Failure::Refused(why)) => say(News::Message(format!("{name} was not accepted: {why}"))),
            Err(Failure::Offline(why)) => {
                if why.contains("updating") {
                    say(News::Message(format!("{name} is waiting: {why}")));
                }
                return Some(Status::Offline);
            }
        }
        let _ = library.update_received(&note.id, |n| n.uploads.retain(|u| u != name));
        say(News::Changed);
    }
    None
}

/// Fetches files the note mentions that are not here yet. A copy you have locked keeps none:
/// they would sit there unencrypted.
fn download(library: &Library, id: &str, me: &[u8; 32], say: &impl Fn(News)) {
    let Some(note) = library.received().into_iter().find(|n| n.id == id) else {
        return;
    };
    if note.lock.is_some() || note.note.is_empty() {
        return;
    }
    let Some(folder) = library.received_files(id) else { return };
    for name in attachment_names(note.text(), &note.note) {
        let to = folder.join(&name);
        if !to.exists() && client::fetch_file(&note.url, me, &name, &to).is_ok() {
            say(News::Changed);
        }
    }
}

fn take(library: &Library, asked: &Received, remote: Remote, say: &impl Fn(News)) {
    let mut changed = false;
    let _ = library.update_received(&asked.id, |n| {
        let before = n.clone();
        // While the owner has it locked, nothing of yours has been taken.
        if let Some(sent) = &asked.pending
            && !remote.locked
        {
            match &mut n.pending {
                Some(now) if now.body == sent.body => n.pending = None,
                // Typing went on while this was on its way.
                Some(now) => now.base.clone_from(&sent.body),
                None => {}
            }
        }
        if let Some(body) = remote.body {
            n.waiting = false;
            if n.body != body {
                n.modified = padcraft_core::now_ms();
                n.body = body;
            }
        }
        n.write = remote.write;
        if !remote.note.is_empty() {
            n.note = remote.note;
        }
        n.from = remote.from;
        changed = *n != before;
    });
    if changed {
        say(News::Changed);
    }
}
