//! Share links for people outside the sync account. A record lives in the library, so any of your
//! computers that runs the share server honours the same links, and revoking one syncs too.
//!
//! There are two kinds. A web link opens in any browser. A PadCraft link works only between two
//! PadCrafts: encrypted, and tied to whoever uses it first. The latter live in `appshares/`, which
//! older versions ignore, so they can never serve one to a browser.

use serde::{Deserialize, Serialize};

use crate::{Error, Library, Result, seal};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    /// 256 random bits. Whoever has the link has the access.
    #[serde(skip)]
    pub token: String,
    pub note: String,
    pub write: bool,
    /// Who it was made for; shown only to you.
    #[serde(default)]
    pub label: String,
    /// Your name, shown to the person who adds the link.
    #[serde(default)]
    pub from: String,
    pub created: i64,
    #[serde(default)]
    pub expires: Option<i64>,
    /// Set for a PadCraft link.
    #[serde(default)]
    pub app: Option<AppKey>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppKey {
    /// The owner's private key for this link.
    pub private: String,
    /// The public key of the first PadCraft that used it; no other is answered.
    #[serde(default)]
    pub claim: Option<String>,
    #[serde(default)]
    pub claimed_at: Option<i64>,
    /// While the note is locked: its last text, sealed so only the guest can open it.
    #[serde(default)]
    pub snapshot: Option<String>,
    /// Which locked version the snapshot was made from.
    #[serde(default)]
    pub snapshot_of: Option<String>,
    /// Turned off. Kept so that the guest can be told, in a message it can trust.
    #[serde(default)]
    pub revoked: bool,
}

impl Share {
    pub fn expired(&self) -> bool {
        self.expires.is_some_and(|t| t <= crate::now_ms())
    }

    pub fn revoked(&self) -> bool {
        self.app.as_ref().is_some_and(|a| a.revoked)
    }

    /// The link to send, given where this computer is reached.
    pub fn link(&self, base: &str) -> String {
        match self.app.as_ref().and_then(|a| seal::unhex32(&a.private)) {
            Some(private) => format!("{base}/p/{}{}", self.token, seal::hex(&seal::public_key(&private))),
            None => format!("{base}/s/{}", self.token),
        }
    }
}

fn valid_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a token leads to. `Gone` is only said when it is certain, because the person who added
/// the link then deletes their copy; anything doubtful is `Unavailable`.
#[derive(Debug)]
pub enum Lookup {
    Found(Box<(Share, crate::Note)>),
    Gone,
    Unavailable,
}

impl Library {
    pub fn lookup_share(&self, token: &str) -> Lookup {
        if !valid_token(token) {
            return Lookup::Gone;
        }
        // A folder that is not there says nothing about any one link.
        if !self.root().join("shares").is_dir() || !self.root().join("notes").is_dir() {
            return Lookup::Unavailable;
        }
        let text = match std::fs::read_to_string(self.root().join("shares").join(format!("{token}.json"))) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Lookup::Gone,
            Err(_) => return Lookup::Unavailable,
        };
        let Ok(mut share) = serde_json::from_str::<Share>(&text) else {
            return Lookup::Unavailable;
        };
        share.token = token.into();
        if share.expired() {
            return Lookup::Gone;
        }
        match self.read(&share.note) {
            Ok(note) if note.is_locked() || note.meta.trashed.is_some() => Lookup::Gone,
            Ok(note) => Lookup::Found(Box::new((share, note))),
            Err(Error::NotFound) => Lookup::Gone,
            Err(_) => Lookup::Unavailable,
        }
    }

    /// A link for a web browser.
    pub fn create_share(&self, note: &str, write: bool, label: &str, days: Option<u32>) -> Result<Share> {
        self.new_share(note, write, label, days, None)
    }

    /// An encrypted link for one other PadCraft.
    pub fn create_app_share(&self, note: &str, write: bool, label: &str, days: Option<u32>) -> Result<Share> {
        let app = AppKey {
            private: crate::random_hex(32)?,
            claim: None,
            claimed_at: None,
            snapshot: None,
            snapshot_of: None,
            revoked: false,
        };
        self.new_share(note, write, label, days, Some(app))
    }

    fn share_path(&self, token: &str, app: bool) -> std::path::PathBuf {
        self.root().join(if app { "appshares" } else { "shares" }).join(format!("{token}.json"))
    }

    fn write_share(&self, share: &Share) -> Result<()> {
        let json = serde_json::to_string_pretty(share).map_err(|e| Error::Invalid(e.to_string()))?;
        self.write_atomic(&self.share_path(&share.token, share.app.is_some()), json.as_bytes())
    }

    fn new_share(&self, note: &str, write: bool, label: &str, days: Option<u32>, app: Option<AppKey>) -> Result<Share> {
        let target = self.read(note)?;
        // A web page would have to show the text without the password.
        if target.is_locked() && app.is_none() {
            return Err(Error::Invalid("a locked note cannot be shared".into()));
        }
        if target.meta.trashed.is_some() {
            return Err(Error::Invalid("a deleted note cannot be shared".into()));
        }
        let created = crate::now_ms();
        let share = Share {
            token: crate::random_hex(32)?,
            note: note.into(),
            write,
            label: label.into(),
            from: crate::config::Config::load().display_name(),
            created,
            expires: days.map(|d| created + i64::from(d) * 86_400_000),
            app,
        };
        self.write_share(&share)?;
        Ok(share)
    }

    fn read_share(&self, token: &str, app: bool) -> Option<Share> {
        if !valid_token(token) {
            return None;
        }
        let text = std::fs::read_to_string(self.share_path(token, app)).ok()?;
        let mut share: Share = serde_json::from_str(&text).ok()?;
        share.token = token.into();
        (share.app.is_some() == app).then_some(share)
    }

    /// The share for a token, if it is still on and has not expired.
    pub fn share(&self, token: &str) -> Option<Share> {
        self.read_share(token, false)
            .or_else(|| self.read_share(token, true))
            .filter(|s| !s.expired() && !s.revoked())
    }

    fn tokens(&self, folder: &str) -> Vec<String> {
        std::fs::read_dir(self.root().join(folder))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_string()))
            .collect()
    }

    pub fn shares(&self) -> Vec<Share> {
        let mut tokens = self.tokens("shares");
        tokens.extend(self.tokens("appshares"));
        let mut out: Vec<Share> = tokens.iter().filter_map(|t| self.share(t)).collect();
        out.sort_by_key(|s| s.created);
        out
    }

    /// The PadCraft link a request names, turned off or expired ones included: those are answered
    /// too. `Err` if the folder cannot say.
    pub fn app_share(&self, id: &str) -> Result<Option<Share>> {
        if !self.root().join("notes").is_dir() {
            return Err(Error::NotFound);
        }
        let Some(token) = self.tokens("appshares").into_iter().find(|t| seal::share_id(t) == id) else {
            return Ok(None);
        };
        self.read_share(&token, true).map(Some).ok_or(Error::NotFound)
    }

    /// Ties a link to the first guest that uses it. False if another already has it.
    pub fn claim_share(&self, token: &str, guest: &str) -> Result<bool> {
        let _guard = self.guard()?;
        let mut share = self.read_share(token, true).ok_or(Error::NotFound)?;
        let Some(app) = &mut share.app else { return Err(Error::NotFound) };
        match &app.claim {
            Some(owner) => Ok(owner == guest),
            None => {
                app.claim = Some(guest.into());
                app.claimed_at = Some(crate::now_ms());
                self.write_share(&share)?;
                Ok(true)
            }
        }
    }

    /// For a locked note: leaves each guest who has added it a copy of the text that only they
    /// can read, so your computer can hand it out without the password. Needs the password now.
    pub fn publish_locked(&self, note: &str, password: &str) -> Result<()> {
        let target = self.read(note)?;
        let Some(info) = &target.meta.lock else { return Ok(()) };
        let version = seal::share_id(&target.body);
        let stale: Vec<Share> = self
            .shares()
            .into_iter()
            .filter(|s| s.note == note)
            .filter(|s| s.app.as_ref().is_some_and(|a| a.claim.is_some() && a.snapshot_of.as_ref() != Some(&version)))
            .collect();
        if stale.is_empty() {
            return Ok(());
        }
        let text = crate::lock::decrypt(password, info, &target.body)?;
        let _guard = self.guard()?;
        for share in stale {
            let Some(mut share) = self.read_share(&share.token, true) else { continue };
            let id = seal::share_id(&share.token);
            let Some(app) = &mut share.app else { continue };
            let Some(guest) = app.claim.as_deref().and_then(seal::unhex32) else {
                continue;
            };
            if app.revoked {
                continue;
            }
            app.snapshot = Some(seal::hex(&seal::seal_for(&guest, id.as_bytes(), text.as_bytes())?));
            app.snapshot_of = Some(version.clone());
            self.write_share(&share)?;
        }
        Ok(())
    }

    /// Puts your name as it is now on every link that is on.
    pub fn name_shares(&self, from: &str) -> Result<()> {
        let _guard = self.guard()?;
        for mut share in self.shares().into_iter().filter(|s| s.from != from) {
            share.from = from.into();
            self.write_share(&share)?;
        }
        Ok(())
    }

    /// Changes a link that is on, which stays the same link. `days` counts from now, `Some(0)`
    /// meaning never; `None` leaves the expiry alone.
    pub fn edit_share(&self, token: &str, write: bool, label: &str, days: Option<u32>) -> Result<()> {
        let _guard = self.guard()?;
        let mut share = self.share(token).ok_or(Error::NotFound)?;
        share.write = write;
        share.label = label.into();
        if let Some(days) = days {
            share.expires = (days > 0).then(|| crate::now_ms() + i64::from(days) * 86_400_000);
        }
        self.write_share(&share)
    }

    pub fn revoke_share(&self, token: &str) -> Result<()> {
        if !valid_token(token) {
            return Err(Error::NotFound);
        }
        if self.share_path(token, true).exists() {
            let _guard = self.guard()?;
            let mut share = self.read_share(token, true).ok_or(Error::NotFound)?;
            if let Some(app) = &mut share.app {
                app.revoked = true;
                app.snapshot = None;
            }
            return self.write_share(&share);
        }
        Ok(std::fs::remove_file(self.share_path(token, false))?)
    }
}
