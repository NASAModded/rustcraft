//! GitHub release auto-updater.
//!
//! Checks the repository's latest GitHub release against this build, shows an in-app notice
//! when a newer version exists, downloads the RustCraft Setup installer in the background and
//! launches it silently to replace this build. The game exits right after the installer is
//! launched; the installer waits a moment, replaces the files in the per-user install folder
//! and starts the new version again.

use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const UPDATE_REPO: &str = "NASAModded/rustcraft";
pub const REPO_URL: &str = "https://github.com/NASAModded/rustcraft";
pub const RELEASES_URL: &str = "https://github.com/NASAModded/rustcraft/releases";
const DEFAULT_FEED: &str = "https://api.github.com/repos/NASAModded/rustcraft/releases/latest";
const USER_AGENT: &str = "RustCraft-Updater";
const INSTALLER_PREFIX: &str = "rustcraft-setup";
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Feed URL override for local testing (`RUSTCRAFT_UPDATE_FEED`), otherwise the GitHub API.
pub fn feed_url() -> String {
    env_nonempty("RUSTCRAFT_UPDATE_FEED").unwrap_or_else(|| DEFAULT_FEED.to_string())
}

fn dry_run() -> bool {
    env_nonempty("RUSTCRAFT_UPDATE_DRY_RUN").as_deref() == Some("1")
}

/// Information about a published installer release.
#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub html_url: String,
    pub download_url: String,
    pub asset_name: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate {
        version: String,
    },
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        received: u64,
        total: u64,
    },
    /// Download finished but launching the installer was suppressed (dry run / tests).
    Ready {
        release: ReleaseInfo,
        path: PathBuf,
    },
    Installing(ReleaseInfo),
    Failed {
        message: String,
        /// Kept so the UI can offer a retry when downloading/launching failed.
        release: Option<ReleaseInfo>,
    },
}

enum UpdateEvent {
    Checked(Result<Option<ReleaseInfo>, String>),
    Progress { received: u64, total: u64 },
    Downloaded(Result<PathBuf, String>),
}

pub struct Updater {
    pub status: UpdateStatus,
    pub last_checked: Option<Instant>,
    /// Set once the installer has been launched; the app should shut down so it can run.
    pub exit_requested: bool,
    tx: Sender<UpdateEvent>,
    rx: Receiver<UpdateEvent>,
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

impl Updater {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            status: UpdateStatus::Idle,
            last_checked: None,
            exit_requested: false,
            tx,
            rx,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.status, UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Installing(_))
    }

    pub fn available(&self) -> Option<&ReleaseInfo> {
        match &self.status {
            UpdateStatus::Available(rel) => Some(rel),
            _ => None,
        }
    }

    /// Starts a background check against the update feed. Ignored while another operation runs.
    pub fn check_async(&mut self) {
        if self.is_busy() {
            return;
        }
        self.status = UpdateStatus::Checking;
        self.last_checked = Some(Instant::now());
        let feed = feed_url();
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new().name("rustcraft-update-check".into()).spawn(move || {
            let res = check_latest(&feed);
            let _ = tx.send(UpdateEvent::Checked(res));
        });
        if spawned.is_err() {
            self.status = UpdateStatus::Failed {
                message: "could not start the update checker thread".into(),
                release: None,
            };
        }
    }

    /// Downloads the installer for `release` in the background and launches it when done.
    pub fn install_async(&mut self, release: ReleaseInfo) {
        if self.is_busy() {
            return;
        }
        let total = release.size;
        self.status = UpdateStatus::Downloading {
            release: release.clone(),
            received: 0,
            total,
        };
        let tx = self.tx.clone();
        let thread_release = release.clone();
        let spawned = std::thread::Builder::new().name("rustcraft-update-download".into()).spawn(move || {
            let res = download_installer(&thread_release, &tx);
            let _ = tx.send(UpdateEvent::Downloaded(res));
        });
        if spawned.is_err() {
            self.status = UpdateStatus::Failed {
                message: "could not start the update download thread".into(),
                release: Some(release),
            };
        }
    }

    /// Drains background events; call once per frame from the UI thread.
    pub fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UpdateEvent::Checked(Ok(Some(rel))) => {
                    self.status = UpdateStatus::Available(rel);
                    self.last_checked = Some(Instant::now());
                }
                UpdateEvent::Checked(Ok(None)) => {
                    self.status = UpdateStatus::UpToDate { version: CURRENT_VERSION.to_string() };
                    self.last_checked = Some(Instant::now());
                }
                UpdateEvent::Checked(Err(message)) => {
                    self.status = UpdateStatus::Failed { message, release: None };
                    self.last_checked = Some(Instant::now());
                }
                UpdateEvent::Progress { received, total } => {
                    if let UpdateStatus::Downloading { received: r, total: t, .. } = &mut self.status {
                        *r = received;
                        if total > 0 {
                            *t = total;
                        }
                    }
                }
                UpdateEvent::Downloaded(Ok(path)) => {
                    let release = match &self.status {
                        UpdateStatus::Downloading { release, .. } => release.clone(),
                        _ => continue,
                    };
                    if dry_run() {
                        log::info!("update: downloaded installer to {} (dry run)", path.display());
                        self.status = UpdateStatus::Ready { release, path };
                    } else {
                        match launch_installer(&path) {
                            Ok(()) => {
                                log::info!("update: launched installer {} for {}", path.display(), release.version);
                                self.status = UpdateStatus::Installing(release);
                                self.exit_requested = true;
                            }
                            Err(message) => {
                                self.status = UpdateStatus::Failed { message, release: Some(release) };
                            }
                        }
                    }
                }
                UpdateEvent::Downloaded(Err(message)) => {
                    let release = match &self.status {
                        UpdateStatus::Downloading { release, .. } => Some(release.clone()),
                        _ => None,
                    };
                    self.status = UpdateStatus::Failed { message, release };
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Version parsing & release metadata
// ---------------------------------------------------------------------------

/// Parses `v1.2.3`, `1.2`, `1.2.3-beta.1` etc. into (major, minor, patch).
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next().unwrap_or(s);
    let mut it = core.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next().unwrap_or("0").parse().ok()?;
    let patch = it.next().unwrap_or("0").parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

/// Only HTTPS downloads are accepted (plain HTTP is allowed solely for loopback test feeds).
pub fn trusted_url(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost")
}

/// Picks the `RustCraft-Setup*.exe` asset from a GitHub release payload.
pub fn parse_release(v: &Value) -> Result<ReleaseInfo, String> {
    let tag = v
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("release has no tag_name")?
        .to_string();
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if parse_version(&version).is_none() {
        return Err(format!("unsupported release tag '{tag}'"));
    }
    let html_url = v.get("html_url").and_then(Value::as_str).unwrap_or(RELEASES_URL).to_string();
    let notes = v.get("body").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let ver_l = version.to_ascii_lowercase();
    let mut best: Option<(u8, String, String, u64)> = None;
    if let Some(assets) = v.get("assets").and_then(Value::as_array) {
        for a in assets {
            let Some(name) = a.get("name").and_then(Value::as_str) else { continue };
            let lname = name.to_ascii_lowercase();
            if !(lname.starts_with(INSTALLER_PREFIX) && lname.ends_with(".exe")) {
                continue;
            }
            let Some(url) = a.get("browser_download_url").and_then(Value::as_str) else { continue };
            let size = a.get("size").and_then(Value::as_u64).unwrap_or(0);
            let score = if lname.contains(&ver_l) { 0 } else { 1 };
            let better = match &best {
                Some((s, _, _, _)) => score < *s,
                None => true,
            };
            if better {
                best = Some((score, name.to_string(), url.to_string(), size));
            }
        }
    }
    let (_, asset_name, download_url, size) =
        best.ok_or_else(|| format!("release {tag} has no RustCraft-Setup*.exe installer asset"))?;
    Ok(ReleaseInfo { version, tag, notes, html_url, download_url, asset_name, size })
}

fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .user_agent(USER_AGENT)
        .build()
        .new_agent()
}

/// Synchronously checks the feed. `Ok(Some(release))` means a newer version is available.
pub fn check_latest(feed: &str) -> Result<Option<ReleaseInfo>, String> {
    if !trusted_url(feed) {
        return Err("update feed must use HTTPS".into());
    }
    let agent = http_agent(Duration::from_secs(15));
    let resp = agent
        .get(feed)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("update check failed: {e}"))?;
    let body = resp.into_body().read_to_vec().map_err(|e| format!("reading update feed failed: {e}"))?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| format!("invalid update feed JSON: {e}"))?;
    let rel = parse_release(&v)?;
    if is_newer(&rel.version, CURRENT_VERSION) {
        Ok(Some(rel))
    } else {
        Ok(None)
    }
}

/// Entry point for `--check-update`: prints the result and returns the process exit code.
pub fn cli_check() -> i32 {
    match check_latest(&feed_url()) {
        Ok(Some(rel)) => {
            println!("RustCraft {CURRENT_VERSION}: update available -> v{} ({})", rel.version, rel.download_url);
            0
        }
        Ok(None) => {
            println!("RustCraft {CURRENT_VERSION}: up to date");
            0
        }
        Err(e) => {
            eprintln!("RustCraft {CURRENT_VERSION}: {e}");
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Download & silent install
// ---------------------------------------------------------------------------

fn safe_component(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    if out.is_empty() || out.chars().all(|c| c == '.') {
        "update".into()
    } else {
        out
    }
}

pub fn update_temp_dir() -> PathBuf {
    std::env::temp_dir().join("RustCraft-Update")
}

/// Downloads the setup installer into the temp folder, streaming progress events.
fn download_installer(release: &ReleaseInfo, tx: &Sender<UpdateEvent>) -> Result<PathBuf, String> {
    if !trusted_url(&release.download_url) {
        return Err("installer URL must use HTTPS".into());
    }
    let dir = update_temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let file_name = format!("RustCraft-Setup-{}.exe", safe_component(&release.version));
    let final_path = dir.join(&file_name);
    let part_path = dir.join(format!("{file_name}.part"));
    let _ = std::fs::remove_file(&part_path);

    let agent = http_agent(Duration::from_secs(600));
    let mut resp = agent
        .get(&release.download_url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(release.size);

    let mut file = std::fs::File::create(&part_path).map_err(|e| format!("cannot write {}: {e}", part_path.display()))?;
    let mut reader = resp.body_mut().as_reader();
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0u64;
    let mut header = [0u8; 2];
    let mut last_report = Instant::now();
    let fail = |msg: String, part: &Path| -> String {
        let _ = std::fs::remove_file(part);
        msg
    };
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return Err(fail(format!("download read failed: {e}"), &part_path)),
        };
        let take = (2usize.saturating_sub(got as usize)).min(n);
        if take > 0 {
            header[..take].copy_from_slice(&buf[..take]);
        }
        if let Err(e) = file.write_all(&buf[..n]) {
            return Err(fail(format!("download write failed: {e}"), &part_path));
        }
        got += n as u64;
        if got > MAX_INSTALLER_BYTES {
            return Err(fail("installer download is unexpectedly large".into(), &part_path));
        }
        if last_report.elapsed() >= Duration::from_millis(75) {
            let _ = tx.send(UpdateEvent::Progress { received: got, total });
            last_report = Instant::now();
        }
    }
    let _ = file.flush();
    drop(file);
    if got < 16 || &header != b"MZ" {
        return Err(fail("downloaded update is not a Windows executable".into(), &part_path));
    }
    if release.size > 0 && got != release.size {
        return Err(fail(format!("installer size mismatch (expected {} bytes, got {got})", release.size), &part_path));
    }
    let _ = std::fs::remove_file(&final_path);
    std::fs::rename(&part_path, &final_path).map_err(|e| fail(format!("cannot finalize installer: {e}"), &part_path))?;
    let _ = tx.send(UpdateEvent::Progress { received: got, total: got });
    Ok(final_path)
}

/// Writes a tiny detached batch script that waits briefly (so the game can shut down and
/// release the exe file lock) and then runs the Inno Setup installer silently. The installer
/// replaces the files and launches the new version through its `[Run]` entry.
fn launch_installer(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("downloaded installer is missing".into());
    }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let script = dir.join("install_update.cmd");
    let body = format!(
        "@echo off\r\nping -n 3 127.0.0.1 >nul\r\nstart \"\" \"{}\" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS\r\n",
        path.display()
    );
    std::fs::write(&script, body).map_err(|e| format!("cannot write update script: {e}"))?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        Command::new("cmd")
            .args(["/C", &script.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .spawn()
            .map_err(|e| format!("cannot start installer: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = script;
        Err("auto-update is only supported on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_ordering() {
        assert!(parse_version("v1.2.3") == Some((1, 2, 3)));
        assert!(parse_version("1.2") == Some((1, 2, 0)));
        assert!(parse_version("0.1.0-beta.1") == Some((0, 1, 0)));
        assert!(parse_version("1.2.3.4").is_none());
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn parses_github_release_and_prefers_installer() {
        let v = json!({
            "tag_name": "v0.2.0",
            "name": "RustCraft 0.2.0",
            "body": "Release notes here",
            "html_url": "https://github.com/NASAModded/rustcraft/releases/tag/v0.2.0",
            "assets": [
                { "name": "RustCraft.exe", "browser_download_url": "https://example.invalid/RustCraft.exe", "size": 100 },
                { "name": "SHA256SUMS.txt", "browser_download_url": "https://example.invalid/SHA256SUMS.txt", "size": 10 },
                { "name": "RustCraft-Setup-0.2.0.exe", "browser_download_url": "https://example.invalid/RustCraft-Setup-0.2.0.exe", "size": 12345 }
            ]
        });
        let rel = parse_release(&v).expect("release should parse");
        assert_eq!(rel.version, "0.2.0");
        assert_eq!(rel.tag, "v0.2.0");
        assert_eq!(rel.asset_name, "RustCraft-Setup-0.2.0.exe");
        assert_eq!(rel.download_url, "https://example.invalid/RustCraft-Setup-0.2.0.exe");
        assert_eq!(rel.size, 12345);
        assert_eq!(rel.notes, "Release notes here");
    }

    #[test]
    fn rejects_release_without_installer() {
        let v = json!({
            "tag_name": "v0.3.0",
            "assets": [ { "name": "RustCraft.exe", "browser_download_url": "https://example.invalid/RustCraft.exe", "size": 100 } ]
        });
        let err = parse_release(&v).unwrap_err();
        assert!(err.contains("no RustCraft-Setup"), "{err}");
    }

    #[test]
    fn url_policy() {
        assert!(trusted_url("https://github.com/NASAModded/rustcraft/releases/download/v0.1.0/RustCraft-Setup-0.1.0.exe"));
        assert!(trusted_url("http://127.0.0.1:8765/latest.json"));
        assert!(trusted_url("http://localhost:8765/latest.json"));
        assert!(!trusted_url("http://example.com/RustCraft-Setup.exe"));
        assert!(!trusted_url("file:///C:/Windows/System32/calc.exe"));
    }

    #[test]
    fn sanitizes_file_names() {
        assert_eq!(safe_component("0.1.0"), "0.1.0");
        assert_eq!(safe_component("../../evil"), ".._.._evil");
        assert_eq!(safe_component(""), "update");
    }
}
