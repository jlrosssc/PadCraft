//! PadCraft's core: the note library on disk, merging, locking, share records and settings.
//! No GUI and no network here; the app, the CLI, the MCP server and the web share sit on top.

pub mod config;
pub mod library;
pub mod lock;
pub mod markdown;
pub mod note;
pub mod received;
pub mod seal;
pub mod share;

pub use library::{Library, SaveOutcome};
pub use note::{Folder, Meta, Note};

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    NotFound,
    Invalid(String),
    WrongPassword,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "file error: {e}"),
            Error::NotFound => write!(f, "not found"),
            Error::Invalid(m) => write!(f, "{m}"),
            Error::WrongPassword => write!(f, "wrong password"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::NotFound
        } else {
            Error::Io(e)
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// `n` random bytes from the operating system, as lowercase hex.
pub fn random_hex(n: usize) -> Result<String> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|e| Error::Invalid(format!("no random numbers: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Milliseconds since 1970, UTC.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
