//! Settings for this computer. They are not synced: each computer chooses its own library folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub library: PathBuf,
    /// Serve share links while the app is open.
    pub share_enabled: bool,
    pub share_port: u16,
    /// The address outsiders use, e.g. a Tailscale Funnel `https://` address. Empty: LAN address.
    pub public_url: String,
    /// "system", "light" or "dark".
    pub theme: String,
    /// "modified", "created" or "title".
    pub sort: String,
    /// Ask GitHub now and then whether there is a newer version.
    pub check_updates: bool,
    /// Shown to people you share notes with. Empty: the computer account name.
    pub name: String,
}

impl Default for Config {
    fn default() -> Self {
        let base = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        Config {
            library: base.join("PadCraft"),
            share_enabled: false,
            share_port: 8787,
            public_url: String::new(),
            theme: "system".into(),
            sort: "modified".into(),
            check_updates: true,
            name: String::new(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PADCRAFT_CONFIG_DIR") {
        return dir.into();
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("padcraft")
}

impl Config {
    pub fn load() -> Config {
        std::fs::read_to_string(config_dir().join("config.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self).map_err(|e| Error::Invalid(e.to_string()))?;
        std::fs::write(dir.join("config.json"), json)?;
        Ok(())
    }

    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.into();
        }
        std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
    }

    /// The start of every share link, without a trailing slash.
    pub fn share_base(&self) -> String {
        let url = self.public_url.trim().trim_end_matches('/');
        if !url.is_empty() {
            return url.into();
        }
        format!("http://{}:{}", lan_address(), self.share_port)
    }
}

/// This computer's address on its network. Connecting a UDP socket sends nothing.
fn lan_address() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map_or_else(|_| "localhost".into(), |a| a.ip().to_string())
}

/// Folders that a sync client already mirrors on this computer, as (name, path).
pub fn cloud_folders() -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let Some(home) = dirs::home_dir() else { return found };
    let mut scan = |dir: &Path| {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let known = [
                "OneDrive",
                "Nextcloud",
                "ownCloud",
                "Dropbox",
                "Google Drive",
                "GoogleDrive",
                "iCloud Drive",
                "pCloudDrive",
                "MEGA",
                "Syncthing",
                "Sync",
            ]
            .iter()
            .any(|p| name == *p || name.starts_with(&format!("{p}-")) || name.starts_with(&format!("{p} - ")));
            if known && entry.path().is_dir() {
                found.push((name, entry.path()));
            }
        }
    };
    scan(&home);
    // macOS keeps File Provider clients here.
    scan(&home.join("Library").join("CloudStorage"));
    found.sort();
    found
}
