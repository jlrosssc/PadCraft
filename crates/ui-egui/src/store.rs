//! All access to the library happens here, on one background thread, in the order asked for.
//! A synced or network folder can take seconds to answer; the window must never wait for it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use egui::{ColorImage, Context};
use padcraft_core::library::NoteCache;
use padcraft_core::received::Received;
use padcraft_core::share::Share;
use padcraft_core::{Folder, Library, Note, SaveOutcome};

const POLL: Duration = Duration::from_secs(2);
const SLOWEST_POLL: Duration = Duration::from_secs(60);
const SLOW: Duration = Duration::from_millis(300);

pub enum Picture {
    Image(ColorImage),
    /// There, but not a picture.
    File,
    /// Not there (yet).
    Missing,
}

pub enum Event {
    Opened(Library),
    Snapshot {
        /// How many jobs had run when this was read.
        after: u64,
        notes: Vec<Note>,
        folders: Vec<Folder>,
        shares: Vec<Share>,
        received: Vec<Received>,
        problems: Vec<String>,
        slow: bool,
    },
    Saved {
        sent: Box<Note>,
        result: Box<Result<SaveOutcome, String>>,
    },
    /// A note after a pin, move, lock or similar change.
    Updated(Note),
    Attached {
        note: String,
        link: String,
    },
    Shared(Box<Share>),
    /// The notes shared with you, read again.
    Received(Vec<Received>),
    Picture {
        note: String,
        name: String,
        picture: Picture,
    },
    Message(String),
}

/// Sends events to the window and wakes it.
#[derive(Clone)]
pub struct Reply {
    tx: Sender<Event>,
    ctx: Context,
}

impl Reply {
    pub fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }
}

type Job = Box<dyn FnOnce(&Library, &Reply) + Send>;

pub struct Store {
    jobs: Sender<Job>,
    pub events: Receiver<Event>,
    /// Jobs asked for so far.
    pub sent: u64,
    pending: Arc<AtomicUsize>,
    /// Added before every job and check, to stand in for a slow disk in tests.
    pub delay_ms: Arc<AtomicU64>,
}

impl Store {
    /// Opens the library at `root` on the worker, first copying notes from `copy_from`.
    pub fn open(ctx: &Context, root: PathBuf, copy_from: Option<PathBuf>) -> Store {
        let (jobs, queue) = channel::<Job>();
        let (tx, events) = channel();
        let reply = Reply { tx, ctx: ctx.clone() };
        let pending = Arc::new(AtomicUsize::new(1));
        let delay_ms = Arc::new(AtomicU64::new(0));
        let (left, delay) = (pending.clone(), delay_ms.clone());
        std::thread::spawn(move || work(&root, copy_from.as_deref(), &queue, &reply, &left, &delay));
        Store {
            jobs,
            events,
            sent: 0,
            pending,
            delay_ms,
        }
    }

    pub fn run(&mut self, job: impl FnOnce(&Library, &Reply) + Send + 'static) {
        self.sent += 1;
        self.pending.fetch_add(1, Ordering::SeqCst);
        if self.jobs.send(Box::new(job)).is_err() {
            self.pending.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// True while opening, or while anything asked for has not finished.
    pub fn busy(&self) -> bool {
        self.pending.load(Ordering::SeqCst) > 0
    }
}

fn work(root: &Path, copy_from: Option<&Path>, queue: &Receiver<Job>, reply: &Reply, pending: &AtomicUsize, delay: &AtomicU64) {
    let pause = || std::thread::sleep(Duration::from_millis(delay.load(Ordering::SeqCst)));
    pause();
    let opened = Library::open(root);
    // A copy that fails is reported, but the chosen folder still opens.
    if let (Ok(library), Some(old)) = (&opened, copy_from)
        && let Err(e) = Library::open(old).and_then(|old| old.copy_into(library))
    {
        reply.send(Event::Message(format!(
            "Not all notes were copied: {e}. The originals are still in {}",
            old.display()
        )));
    }
    let library = match opened {
        Ok(library) => library,
        Err(e) => {
            reply.send(Event::Message(format!("Cannot open {}: {e}", root.display())));
            pending.store(0, Ordering::SeqCst);
            // Answer nothing, but keep the count right for whatever is still asked.
            for _job in queue {
                pending.fetch_sub(1, Ordering::SeqCst);
            }
            return;
        }
    };
    reply.send(Event::Opened(library.clone()));

    let mut cache = NoteCache::new();
    let mut seen = None;
    let mut done = 0;
    let mut slow = false;
    let mut check = |done: u64, slow: &mut bool| -> Duration {
        pause();
        let started = Instant::now();
        let fingerprint = library.fingerprint();
        let mut took = started.elapsed();
        if seen != Some(fingerprint) {
            match library.notes_cached(&mut cache) {
                Ok((notes, problems)) => {
                    seen = Some(fingerprint);
                    let (folders, shares) = (library.folders(), library.shares());
                    let received = library.received();
                    took = started.elapsed();
                    *slow = took > SLOW;
                    reply.send(Event::Snapshot {
                        after: done,
                        notes,
                        folders,
                        shares,
                        received,
                        problems,
                        slow: *slow,
                    });
                }
                Err(e) => reply.send(Event::Message(format!("The notes folder cannot be read: {e}"))),
            }
        }
        // A folder that is slow to look at is looked at less often.
        (took * 10).clamp(POLL, SLOWEST_POLL)
    };

    if let Err(e) = library.purge_expired() {
        reply.send(Event::Message(e.to_string()));
    }
    let mut next = Instant::now() + check(done, &mut slow);
    pending.fetch_sub(1, Ordering::SeqCst);
    loop {
        match queue.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(job) => {
                pause();
                job(&library, reply);
                done += 1;
                pending.fetch_sub(1, Ordering::SeqCst);
            }
            Err(RecvTimeoutError::Timeout) => next = Instant::now() + check(done, &mut slow),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Folders that are reached over the network each time, rather than kept on this computer.
pub fn is_network_folder(path: &Path) -> bool {
    let text = path.to_string_lossy();
    // Linux: GNOME Online Accounts and other GVFS mounts, also as handed to a Flatpak by the file
    // chooser. Windows: network shares. macOS: mounted volumes are not covered, as USB disks are too.
    (text.starts_with("/run/user/") && (text.contains("/gvfs/") || text.contains("/doc/"))) || text.starts_with("\\\\")
}

pub const NETWORK_WARNING: &str = "This folder is reached over the network every time, so saving is slow and fails when the connection does. \
Use your provider's sync app and choose the folder it keeps on this computer.";

/// How many notes a folder holds, in words. Reads the folder without creating anything in it.
pub fn describe_folder(path: &Path) -> String {
    match std::fs::read_dir(path.join("notes")) {
        Ok(entries) => {
            let count = entries.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".md")).count();
            format!("Notes found in this folder: {count}")
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "No PadCraft notes in this folder yet".into(),
        Err(e) => format!("This folder cannot be read: {e}"),
    }
}

/// The PadCraft folder inside a sync client's folder: an existing one whatever its capitals.
pub fn folder_inside(cloud: &Path) -> PathBuf {
    std::fs::read_dir(cloud)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("padcraft") && e.path().is_dir())
        .map_or_else(|| cloud.join("PadCraft"), |e| e.path())
}
