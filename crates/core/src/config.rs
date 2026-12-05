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
    /// Shown to people you share notes with. Never filled in from the computer.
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
        self.name.trim().into()
    }

    /// The start of every share link, without a trailing slash.
    pub fn share_base(&self) -> String {
        let url = self.public_url.trim().trim_end_matches('/');
        if !url.is_empty() {
            return url.into();
        }
        let host = tailscale_address().unwrap_or_else(lan_address);
        format!("http://{host}:{}", self.share_port)
    }

    /// Who can open a link made now, in words.
    pub fn reach(&self) -> String {
        let url = self.public_url.trim();
        if url.starts_with("https://") {
            "Works for anyone who can reach your public address.".into()
        } else if !url.is_empty() {
            format!("Works for whoever can reach {url}.")
        } else if tailscale_address().is_some() {
            "Works for devices on your Tailscale network.".into()
        } else {
            "Works only on your home network or VPN.".into()
        }
    }
}

/// This computer's Tailscale address, if Tailscale is carrying traffic: the route to its own
/// service address leaves from an address in 100.64.0.0/10. Nothing is sent.
fn tailscale_address() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("100.100.100.100:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]) => Some(ip.to_string()),
        _ => None,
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
