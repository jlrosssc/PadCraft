use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use padcraft_core::share::{Lookup, Share};
use padcraft_core::{Library, Note, SaveOutcome};

use crate::page::{document, escape, markdown};
use crate::{Request, Response};

const MAX_HEAD: u64 = 16 * 1024;
/// A form carries the old and the new text, percent-encoded.
const MAX_BODY: usize = 6 * 1024 * 1024;
const MAX_NOTE: usize = 512 * 1024;
const MAX_CONNECTIONS: usize = 32;
const DEADLINE: Duration = Duration::from_secs(30);

/// A running server; dropping it stops it.
#[derive(Debug)]
pub struct Server {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept.
        let mut to = self.addr;
        if to.ip().is_unspecified() {
            to.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
        }
        let _ = TcpStream::connect_timeout(&to, Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn start(library: Library, bind: &str) -> std::io::Result<Server> {
    let listener = TcpListener::bind(bind)?;
    let addr = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let thread = std::thread::Builder::new().name("share".into()).spawn(move || {
        for stream in listener.incoming() {
            if stopping.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                active.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (library, done) = (library.clone(), active.clone());
            let spawned = std::thread::Builder::new().spawn(move || {
                serve_one(&library, stream);
                done.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                active.fetch_sub(1, Ordering::SeqCst);
            }
        }
    })?;
    Ok(Server {
        addr,
        stop,
        thread: Some(thread),
    })
}

/// A reader that gives up once the whole request has taken too long.
struct Timed<'a>(&'a TcpStream, Instant);

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.1.elapsed() > DEADLINE {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let mut s = self.0;
        s.read(buf)
    }
}

fn read_request(stream: &TcpStream) -> Option<Result<Request, u16>> {
    let mut reader = BufReader::new(Timed(stream, Instant::now()));
    let mut head = (&mut reader).take(MAX_HEAD);
    let mut line = String::new();
    head.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if head.read_line(&mut h).ok()? == 0 {
            return Some(Err(431));
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((name, value)) = h.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    if length > MAX_BODY {
        return Some(Err(413));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let path = target.split('?').next().unwrap_or_default().to_string();
    Some(Ok(Request { method, path, body }))
}

fn serve_one(library: &Library, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    let response = match read_request(&stream) {
        Some(Ok(request)) => handle(library, &request),
        Some(Err(status)) => message(status, "Too large", "That is more than this page accepts."),
        None => return,
    };
    let mut out = &stream;
    let mut head = format!(
        "HTTP/1.1 {} -\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nX-Robots-Tag: noindex\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'\r\n",
        response.status,
        response.content_type,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = out.write_all(head.as_bytes()).and_then(|()| out.write_all(&response.body));
}

fn html(status: u16, title: &str, body: &str) -> Response {
    Response {
        status,
        content_type: "text/html; charset=utf-8",
        headers: Vec::new(),
        body: document(title, body).into_bytes(),
    }
}

fn message(status: u16, title: &str, text: &str) -> Response {
    html(status, title, &format!("<h1>{}</h1><p>{}</p>", escape(title), escape(text)))
}

fn gone() -> Response {
    message(404, "Not available", "This link does not exist, has expired, or was turned off.")
}

fn json(status: u16, value: &serde_json::Value) -> Response {
    Response {
        status,
        content_type: "application/json",
        headers: Vec::new(),
        body: value.to_string().into_bytes(),
    }
}

/// What PadCraft itself asks, for a note someone added to their list: GET reads, POST
/// `{"base","body"}` saves.
fn api(library: &Library, token: &str, request: &Request) -> Response {
    let (share, note) = match library.lookup_share(token) {
        Lookup::Found(found) => *found,
        Lookup::Gone => return json(410, &serde_json::json!({"padcraft": 1, "gone": true})),
        Lookup::Unavailable => return json(503, &serde_json::json!({"padcraft": 1})),
    };
    let reply = |body: &str, outcome: &str| {
        json(
            200,
            &serde_json::json!({"padcraft": 1, "from": share.from, "write": share.write, "body": body, "outcome": outcome}),
        )
    };
    match request.method.as_str() {
        "GET" => reply(&note.body, "read"),
        "POST" if share.write => {
            let sent: Option<serde_json::Value> = serde_json::from_slice(&request.body).ok();
            let field = |name: &str| sent.as_ref()?.get(name)?.as_str().map(|s| s.replace("\r\n", "\n"));
            let (Some(base_text), Some(text)) = (field("base"), field("body")) else {
                return json(400, &serde_json::json!({"padcraft": 1}));
            };
            if text.len() > MAX_NOTE {
                return json(413, &serde_json::json!({"padcraft": 1}));
            }
            match store(library, &note, base_text, text) {
                Ok(SaveOutcome::Saved(n)) => reply(&n.body, "saved"),
                Ok(SaveOutcome::Merged(n)) => reply(&n.body, "merged"),
                Ok(SaveOutcome::Conflict { current, .. }) => reply(&current.body, "conflict"),
                Err(_) => json(503, &serde_json::json!({"padcraft": 1})),
            }
        }
        _ => json(403, &serde_json::json!({"padcraft": 1})),
    }
}

/// An outsider's change to a note.
fn store(library: &Library, note: &Note, base: String, text: String) -> padcraft_core::Result<SaveOutcome> {
    // The owner can always get back what was there before.
    library.keep_history(note)?;
    let base = Note { body: base, ..note.clone() };
    let new = Note { body: text, ..note.clone() };
    library.save(&base, &new)
}

/// Answers one request. Routes: `/s/<token>` (read; POST saves), `/s/<token>/edit`,
/// `/s/<token>/a/<attachment>`.
pub fn handle(library: &Library, request: &Request) -> Response {
    let mut parts = request.path.trim_start_matches('/').splitn(4, '/');
    if parts.next() != Some("s") {
        return gone();
    }
    let Some(token) = parts.next() else {
        return gone();
    };
    let rest = (parts.next(), parts.next());
    if rest == (Some("api"), None) {
        return api(library, token, request);
    }
    let Lookup::Found(found) = library.lookup_share(token) else {
        return gone();
    };
    let (share, note) = *found;
    match (request.method.as_str(), rest) {
        ("GET", (None | Some(""), None)) => view(&share, &note, ""),
        ("GET", (Some("edit"), None)) if share.write => edit(&share, &note.body, &note.body, ""),
        ("POST", (None | Some(""), None)) if share.write => save(library, &share, &note, &request.body),
        ("POST", _) => message(403, "Read only", "This link lets you read the note, not change it."),
        ("GET", (Some("a"), Some(name))) => attachment(library, &note, &percent_decode(name, false)),
        _ => gone(),
    }
}

fn view(share: &Share, note: &Note, notice: &str) -> Response {
    let access = if share.write {
        format!("You can read and change this note. <a href=\"/s/{}/edit\">Edit</a>", share.token)
    } else {
        "You can read this note.".to_string()
    };
    let notice = if notice.is_empty() {
        String::new()
    } else {
        format!("<p class=\"msg\">{}</p>", escape(notice))
    };
    let body = format!(
        "<header>Shared from PadCraft. {access}</header>{notice}{}",
        markdown(&note.body, &note.id, &share.token)
    );
    html(200, &note.title(), &body)
}

fn edit(share: &Share, base: &str, text: &str, notice: &str) -> Response {
    let notice = if notice.is_empty() {
        String::new()
    } else {
        format!("<p class=\"msg\">{}</p>", escape(notice))
    };
    // The textarea swallows one leading newline, so give it one to swallow.
    let text = escape(text).replace("&#10;", "\n").replace("&#13;", "");
    let body = format!(
        "<header>Editing a note shared from PadCraft. <a href=\"/s/{t}\">Cancel</a></header>{notice}<form method=\"post\" action=\"/s/{t}\"><input type=\"hidden\" name=\"base\" value=\"{}\"><textarea name=\"body\" aria-label=\"Note text\">\n{text}</textarea><button type=\"submit\">Save</button></form>",
        escape(base),
        t = share.token,
    );
    html(200, "Edit note", &body)
}

fn save(library: &Library, share: &Share, note: &Note, form: &[u8]) -> Response {
    let field = |name: &str| -> Option<String> {
        std::str::from_utf8(form)
            .ok()?
            .split('&')
            .find_map(|pair| pair.split_once('=').filter(|(k, _)| *k == name))
            .map(|(_, v)| percent_decode(v, true).replace("\r\n", "\n"))
    };
    let (Some(base_text), Some(text)) = (field("base"), field("body")) else {
        return message(400, "Not saved", "The form was incomplete.");
    };
    if text.len() > MAX_NOTE {
        return message(413, "Not saved", "The note is too long.");
    }
    match store(library, note, base_text, text.clone()) {
        Ok(SaveOutcome::Saved(n)) => view(share, &n, "Saved."),
        Ok(SaveOutcome::Merged(n)) => view(share, &n, "Saved, and combined with changes made while you were editing."),
        Ok(SaveOutcome::Conflict { current, .. }) => edit(
            share,
            &current.body,
            &text,
            "Someone else changed the same lines. Your text is below and was also set aside for the owner. Save again to replace theirs.",
        ),
        Err(_) => message(500, "Not saved", "The note could not be saved. Copy your text and try later."),
    }
}

fn attachment(library: &Library, note: &Note, name: &str) -> Response {
    // Only files this note owns and still mentions.
    if !note.body.contains(&format!("attachments/{}/{name}", note.id)) {
        return gone();
    }
    let Some(data) = library.attachment(&note.id, name).and_then(|p| std::fs::read(p).ok()) else {
        return gone();
    };
    let lower = name.to_lowercase();
    let (content_type, inline) = match lower.rsplit('.').next() {
        Some("png") => ("image/png", true),
        Some("jpg" | "jpeg") => ("image/jpeg", true),
        Some("gif") => ("image/gif", true),
        Some("webp") => ("image/webp", true),
        // Anything that could run in a browser is only ever downloaded.
        _ => ("application/octet-stream", false),
    };
    let headers = if inline {
        Vec::new()
    } else {
        vec![("Content-Disposition", "attachment".to_string())]
    };
    Response {
        status: 200,
        content_type,
        headers,
        body: data,
    }
}

fn percent_decode(s: &str, plus_is_space: bool) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'+' if plus_is_space => out.push(b' '),
            b'%' => {
                let hex = |c: Option<u8>| c.and_then(|c| char::from(c).to_digit(16));
                let mut ahead = bytes.clone();
                match (hex(ahead.next()), hex(ahead.next())) {
                    (Some(h), Some(l)) => {
                        out.push(u8::try_from(h * 16 + l).unwrap_or(b'?'));
                        bytes = ahead;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
