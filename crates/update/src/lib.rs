//! Finds a newer release on GitHub and puts it in place of the running copy.
//!
//! A download is used only if its SHA-256 matches the release's `SHA256SUMS.txt`. That catches a
//! damaged or swapped file; it does not protect against someone who controls the GitHub account.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/jlrosssc/PadCraft/releases/latest";
const DOWNLOADS: &str = "https://github.com/jlrosssc/PadCraft/releases/download/";
pub const RELEASES_PAGE: &str = "https://github.com/jlrosssc/PadCraft/releases/latest";
const APP_ID: &str = "io.github.jlrosssc.padcraft";
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Without the `v`.
    pub version: String,
    /// (file name, address)
    pub assets: Vec<(String, String)>,
}

/// How this copy was installed, which decides what to download and how to put it in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    Flatpak,
    /// The `.app` bundle.
    Mac(PathBuf),
    /// The folder holding the programs, from the zip.
    Windows(PathBuf),
    /// The folder holding the programs, from the tar.gz.
    Linux(PathBuf),
}

fn numbers(version: &str) -> Option<Vec<u64>> {
    version.trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((numbers(candidate), numbers(current)), (Some(a), Some(b)) if a > b)
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .user_agent("PadCraft")
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| format!("could not reach GitHub: {e}"))?;
    let mut data = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_DOWNLOAD)
        .read_to_end(&mut data)
        .map_err(|e| format!("the download stopped: {e}"))?;
    Ok(data)
}

fn parse_release(json: &[u8]) -> Result<Release, String> {
    let value: serde_json::Value = serde_json::from_slice(json).map_err(|e| format!("GitHub's answer was not understood: {e}"))?;
    let version = value["tag_name"].as_str().ok_or("no release found")?.trim_start_matches('v').to_string();
    let assets = value["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
        .filter(|(_, url)| url.starts_with(DOWNLOADS))
        .collect();
    Ok(Release { version, assets })
}

/// The latest release if it is newer than `current` and has a download for this installation.
pub fn check(current: &str) -> Result<Option<Release>, String> {
    let release = parse_release(&get(LATEST)?)?;
    if !is_newer(&release.version, current) {
        return Ok(None);
    }
    // A release still being built has no files for us yet.
    let install = Install::detect()?;
    let ready = release.asset(&install.asset_name(&release.version)).is_some() && release.asset("SHA256SUMS.txt").is_some();
    Ok(ready.then_some(release))
}

impl Release {
    fn asset(&self, name: &str) -> Option<&str> {
        self.assets.iter().find(|(n, _)| n == name).map(|(_, url)| url.as_str())
    }
}

impl Install {
    pub fn detect() -> Result<Install, String> {
        if Path::new("/.flatpak-info").exists() {
            return Ok(Install::Flatpak);
        }
        let exe = std::env::current_exe().and_then(|e| e.canonicalize()).map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("cannot tell where PadCraft is")?.to_path_buf();
        if cfg!(target_os = "macos") {
            let app = exe
                .ancestors()
                .find(|p| p.extension().is_some_and(|e| e == "app"))
                .ok_or("this copy is not an app bundle")?;
            if app.to_string_lossy().contains("/AppTranslocation/") {
                return Err("move PadCraft into Applications first, then open it from there".into());
            }
            Ok(Install::Mac(app.to_path_buf()))
        } else if cfg!(windows) {
            Ok(Install::Windows(dir))
        } else {
            Ok(Install::Linux(dir))
        }
    }

    pub fn asset_name(&self, version: &str) -> String {
        let (platform, ext) = match self {
            Install::Flatpak => ("linux-x86_64", "flatpak"),
            Install::Mac(_) => ("macos-universal", "zip"),
            Install::Windows(_) => ("windows-x64", "zip"),
            Install::Linux(_) => ("linux-x86_64", "tar.gz"),
        };
        format!("padcraft-{version}-{platform}.{ext}")
    }
}

/// Whether `sums` (the text of `SHA256SUMS.txt`) vouches for `data` under `name`.
pub fn verified(sums: &str, name: &str, data: &[u8]) -> bool {
    let actual: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    sums.lines().any(|line| {
        let mut parts = line.split_whitespace();
        parts.next().is_some_and(|sum| sum.eq_ignore_ascii_case(&actual)) && parts.next().is_some_and(|n| n.trim_start_matches('*') == name)
    })
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Puts the new program files over the old. The old ones are renamed first, which also works for a
/// program that is running on Windows, and are put back if anything goes wrong.
fn replace_files(from: &Path, to: &Path, names: &[&str]) -> Result<(), String> {
    for name in names {
        let (new, current, old) = (from.join(name), to.join(name), to.join(format!("{name}.old")));
        if !new.is_file() {
            return Err(format!("the download has no {name}"));
        }
        let _ = std::fs::remove_file(&old);
        if current.exists() {
            std::fs::rename(&current, &old).map_err(|e| format!("cannot replace {}: {e}", current.display()))?;
        }
        if let Err(e) = std::fs::copy(&new, &current) {
            let _ = std::fs::rename(&old, &current);
            return Err(format!("cannot write {}: {e}", current.display()));
        }
    }
    Ok(())
}

/// Downloads `release`, checks it and installs it. The running program carries on until restarted.
pub fn install(release: &Release, work: &Path) -> Result<(), String> {
    let target = Install::detect()?;
    let name = target.asset_name(&release.version);
    let url = release.asset(&name).ok_or("this release has no download for this computer")?;
    let sums = get(release.asset("SHA256SUMS.txt").ok_or("this release has no checksums")?)?;
    let data = get(url)?;
    if !verified(&String::from_utf8_lossy(&sums), &name, &data) {
        return Err("the download does not match its checksum, so it was not installed".into());
    }
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let file = work.join(&name);
    std::fs::write(&file, &data).map_err(|e| e.to_string())?;
    let unpacked = work.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;

    match &target {
        Install::Flatpak => run(
            "flatpak-spawn",
            &["--host", "flatpak", "install", "--user", "--noninteractive", "--reinstall"]
                .map(std::ffi::OsStr::new)
                .into_iter()
                .chain([file.as_os_str()])
                .collect::<Vec<_>>(),
        )?,
        Install::Mac(app) => {
            run("ditto", &["-x".as_ref(), "-k".as_ref(), file.as_os_str(), unpacked.as_os_str()])?;
            let new = unpacked.join("PadCraft.app");
            if !new.join("Contents/MacOS/padcraft").is_file() {
                return Err("the download has no app in it".into());
            }
            // Copy beside the old app first, so that the swap is two renames.
            let beside = app.with_extension("app.new");
            let old = app.with_extension("app.old");
            let _ = std::fs::remove_dir_all(&beside);
            let _ = std::fs::remove_dir_all(&old);
            run("ditto", &[new.as_os_str(), beside.as_os_str()])?;
            std::fs::rename(app, &old).map_err(|e| format!("cannot replace the app: {e}"))?;
            if let Err(e) = std::fs::rename(&beside, app) {
                let _ = std::fs::rename(&old, app);
                return Err(format!("cannot replace the app: {e}"));
            }
            let _ = std::fs::remove_dir_all(old);
        }
        Install::Windows(dir) => {
            run("tar", &["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), unpacked.as_os_str()])?;
            replace_files(&unpacked.join("PadCraft"), dir, &["padcraft.exe", "padcraft-cli.exe"])?;
        }
        Install::Linux(dir) => {
            run("tar", &["-xzf".as_ref(), file.as_os_str(), "-C".as_ref(), unpacked.as_os_str()])?;
            let folder = format!("padcraft-{}-linux-x86_64", release.version);
            replace_files(&unpacked.join(folder), dir, &["padcraft", "padcraft-cli"])?;
        }
    }
    let _ = std::fs::remove_dir_all(work);
    Ok(())
}

/// Starts the installed copy. Call it as the last thing before this one ends.
pub fn restart() -> Result<(), String> {
    let mut command = match Install::detect()? {
        Install::Flatpak => {
            let mut c = Command::new("flatpak-spawn");
            c.args(["--host", "sh", "-c", &format!("sleep 2; exec flatpak run {APP_ID}")]);
            c
        }
        Install::Mac(app) => {
            let mut c = Command::new("open");
            c.arg("-n").arg(app);
            c
        }
        Install::Windows(dir) => Command::new(dir.join("padcraft.exe")),
        Install::Linux(dir) => Command::new(dir.join("padcraft")),
    };
    command.spawn().map(drop).map_err(|e| format!("could not restart: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_higher_version_is_newer() {
        assert!(is_newer("0.1.10", "0.1.9") && is_newer("v0.2.0", "0.1.9"));
        assert!(!is_newer("0.1.4", "0.1.4") && !is_newer("0.1.3", "0.1.4") && !is_newer("nightly", "0.1.4"));
    }

    #[test]
    fn a_download_must_match_the_checksum_listed_under_its_own_name() {
        let sums = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824  a.zip\n";
        assert!(verified(sums, "a.zip", b"hello"));
        assert!(!verified(sums, "a.zip", b"hellO"));
        assert!(!verified(sums, "b.zip", b"hello"));
    }

    #[test]
    fn files_from_elsewhere_are_ignored() {
        let json = br#"{"tag_name":"v9.0.0","assets":[
            {"name":"a","browser_download_url":"https://evil.example/a"},
            {"name":"b","browser_download_url":"https://github.com/jlrosssc/PadCraft/releases/download/v9.0.0/b"}]}"#;
        let release = parse_release(json).unwrap();
        assert_eq!(release.assets.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["b"]);
    }
}
