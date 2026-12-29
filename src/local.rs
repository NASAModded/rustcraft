//! Singleplayer worlds.
//!
//! Each world lives in `<data_dir>/saves/<slug>/`. Playing a world launches the official vanilla
//! 1.21.1 server jar (downloaded on first use from Mojang's public version manifest, like the
//! client jar) as a hidden local process restricted to 127.0.0.1 and connects to it through the
//! normal protocol. This mirrors how the vanilla client runs its integrated server, while keeping
//! full vanilla world generation, mobs and block behaviour without bundling any Mojang code.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldEntry {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub seed: String,
    #[serde(default = "default_gamemode")]
    pub gamemode: String,
    #[serde(default)]
    pub created_unix: u64,
    #[serde(default)]
    pub last_played_unix: u64,
}

fn default_gamemode() -> String {
    "survival".into()
}

impl WorldEntry {
    pub fn dir(&self, data_dir: &Path) -> PathBuf {
        data_dir.join("saves").join(&self.slug)
    }
    pub fn gamemode_label(&self) -> &'static str {
        if self.gamemode == "creative" {
            "Creative"
        } else {
            "Survival"
        }
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn list_worlds(data_dir: &Path) -> Vec<WorldEntry> {
    let mut out = Vec::new();
    let saves = data_dir.join("saves");
    if let Ok(rd) = std::fs::read_dir(&saves) {
        for e in rd.flatten() {
            let meta = e.path().join("world.json");
            if let Ok(text) = std::fs::read_to_string(&meta) {
                if let Ok(mut w) = serde_json::from_str::<WorldEntry>(&text) {
                    if w.slug.is_empty() {
                        w.slug = e.file_name().to_string_lossy().into_owned();
                    }
                    out.push(w);
                }
            }
        }
    }
    out.sort_by(|a, b| {
        b.last_played_unix
            .cmp(&a.last_played_unix)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

pub fn create_world(data_dir: &Path, name: &str, seed: &str, gamemode: &str) -> Result<WorldEntry> {
    let name = name.trim();
    let name = if name.is_empty() { "New World" } else { name };
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c == ' ' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .replace(' ', "-");
    let base = if base.is_empty() { "world".to_string() } else { base };
    let saves = data_dir.join("saves");
    std::fs::create_dir_all(&saves)?;
    let mut slug = base.clone();
    let mut n = 2;
    while saves.join(&slug).exists() {
        slug = format!("{base}-{n}");
        n += 1;
    }
    let dir = saves.join(&slug);
    std::fs::create_dir_all(&dir)?;
    let now = now_unix();
    let entry = WorldEntry {
        slug,
        name: name.to_string(),
        seed: seed.trim().to_string(),
        gamemode: if gamemode == "creative" { "creative".into() } else { "survival".into() },
        created_unix: now,
        last_played_unix: now,
    };
    save_world_meta(&dir, &entry)?;
    Ok(entry)
}

pub fn save_world_meta(dir: &Path, entry: &WorldEntry) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("world.json"), serde_json::to_string_pretty(entry)?)?;
    Ok(())
}

pub fn delete_world(data_dir: &Path, entry: &WorldEntry) -> Result<()> {
    let slug = entry.slug.trim();
    if slug.is_empty() || slug == "." || slug == ".." || slug.contains('/') || slug.contains('\\') || slug.contains(':') {
        bail!("refusing to delete a world with an invalid folder name");
    }
    let dir = data_dir.join("saves").join(slug);
    if !dir.exists() {
        return Ok(());
    }
    if std::fs::remove_dir_all(&dir).is_ok() {
        return Ok(());
    }
    // Windows can leave read-only files behind (e.g. server-generated locks/logs): clear the
    // flag on every entry and retry.
    fn clear_readonly(root: &Path) {
        let Ok(rd) = std::fs::read_dir(root) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                clear_readonly(&p);
            }
            if let Ok(md) = std::fs::metadata(&p) {
                let mut perms = md.permissions();
                if perms.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = std::fs::set_permissions(&p, perms);
                }
            }
        }
    }
    clear_readonly(&dir);
    std::fs::remove_dir_all(&dir).with_context(|| format!("could not delete {}", dir.display()))?;
    Ok(())
}

/// Picks the local vanilla server's view/simulation distances. Low-end machines (integrated GPU
/// or <= 4 logical cores) get a smaller view radius and a 4-chunk simulation radius so the
/// in-process Java server keeps 20 TPS (mobs, animals and hit registration stay responsive).
pub fn local_server_profile(client_render_distance: i32, integrated_gpu: bool) -> (i32, i32) {
    let view = client_render_distance.clamp(4, 10);
    let low_end = integrated_gpu || std::thread::available_parallelism().map(|n| n.get() <= 4).unwrap_or(false);
    if low_end {
        (view.min(8), 4)
    } else {
        (view, (view / 2).clamp(3, 5).min(view))
    }
}

/// A usable Java 21+ runtime for the singleplayer server.
#[derive(Debug, Clone)]
pub struct JavaRuntime {
    pub path: PathBuf,
    pub version: String,
    pub major: u32,
    /// True when the runtime ships with RustCraft (installer-bundled or local runtime folder).
    pub bundled: bool,
}

#[cfg(windows)]
fn java_exe_name() -> &'static str {
    "java.exe"
}
#[cfg(not(windows))]
fn java_exe_name() -> &'static str {
    "java"
}

fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Parses the major version from `java -version` output (`openjdk version "21.0.13" ...`).
pub fn parse_java_version(text: &str) -> Option<(String, u32)> {
    for line in text.lines() {
        let Some(idx) = line.find("version \"") else { continue };
        let rest = &line[idx + 9..];
        let Some(end) = rest.find('"') else { continue };
        let version = rest[..end].trim().to_string();
        let mut parts = version.split('.');
        let first = parts.next()?;
        let major: u32 = if first == "1" { parts.next()?.parse().ok()? } else { first.parse().ok()? };
        return Some((version, major));
    }
    None
}

fn probe_java(path: &Path) -> Option<(String, u32)> {
    let mut cmd = Command::new(path);
    cmd.arg("-version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_console(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    parse_java_version(&text)
}

fn java_candidates(data_dir: &Path) -> Vec<(PathBuf, bool)> {
    let mut out: Vec<(PathBuf, bool)> = Vec::new();
    // Explicit override (full path to java.exe or a runtime/JDK directory).
    for var in ["RUSTCRAFT_JAVA", "FERRITE_JAVA"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().trim_matches('"');
            if !v.is_empty() {
                let p = PathBuf::from(v);
                if p.is_dir() {
                    out.push((p.join("bin").join(java_exe_name()), false));
                } else {
                    out.push((p, false));
                }
            }
        }
    }
    // Runtime bundled next to RustCraft.exe by the installer (or extracted beside a portable exe).
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for sub in ["runtime", "jre"] {
                out.push((dir.join(sub).join("bin").join(java_exe_name()), true));
            }
        }
    }
    // Runtime downloaded/extracted into the data folder.
    out.push((data_dir.join("runtime").join("java21").join("bin").join(java_exe_name()), true));
    // System Java on PATH, then common install folders.
    out.push((PathBuf::from(java_exe_name()), false));
    #[cfg(windows)]
    {
        if let Ok(pf) = std::env::var("ProgramFiles") {
            let pf = PathBuf::from(pf);
            for vendor in ["Microsoft", "Eclipse Adoptium", "Java", "Zulu", "BellSoft", "Amazon Corretto", "AdoptOpenJDK"] {
                let dir = pf.join(vendor);
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                let mut found: Vec<PathBuf> = Vec::new();
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                    if name.contains("21") || name.contains("22") || name.contains("23") {
                        found.push(e.path().join("bin").join("java.exe"));
                    }
                }
                found.sort();
                for p in found {
                    out.push((p, false));
                }
            }
        }
    }
    out
}

/// Finds a Java 21+ runtime: the bundled runtime next to the executable first, then an explicit
/// override, a runtime in the data folder, system Java on PATH and common install folders.
pub fn find_java(data_dir: &Path) -> Option<JavaRuntime> {
    for (path, bundled) in java_candidates(data_dir) {
        // Skip obviously missing absolute paths without spawning a process.
        if path.is_absolute() && !path.is_file() {
            continue;
        }
        if let Some((version, major)) = probe_java(&path) {
            if major >= 21 {
                return Some(JavaRuntime { path, version, major, bundled });
            }
        }
    }
    None
}

/// Human-readable Java status for the launcher UI.
#[derive(Debug, Clone)]
pub struct JavaStatus {
    pub found: bool,
    pub bundled: bool,
    pub version: String,
    pub path: String,
}

pub fn java_status(data_dir: &Path) -> JavaStatus {
    match find_java(data_dir) {
        Some(j) => JavaStatus {
            found: true,
            bundled: j.bundled,
            version: j.version,
            path: j.path.display().to_string(),
        },
        None => JavaStatus { found: false, bundled: false, version: String::new(), path: String::new() },
    }
}

/// Where the singleplayer server jar is cached.
pub fn server_jar_path(data_dir: &Path) -> PathBuf {
    data_dir.join("versions").join("1.21.1").join("server.jar")
}

fn sha1_hex(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(bytes);
    let d: [u8; 20] = h.finalize().into();
    let mut s = String::with_capacity(40);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Downloads the official vanilla 1.21.1 server jar on first use (cached under
/// `<data_dir>/versions/1.21.1/server.jar`) and verifies its SHA-1.
pub fn ensure_server_jar(data_dir: &Path, progress: &dyn Fn(&str)) -> Result<PathBuf> {
    let jar = server_jar_path(data_dir);
    if jar.is_file() && std::fs::metadata(&jar).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        return Ok(jar);
    }
    progress("Resolving the Minecraft 1.21.1 server download...");
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(240)))
        .build()
        .new_agent();
    let manifest: serde_json::Value = agent
        .get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
        .call()
        .context("version manifest request failed")?
        .into_body()
        .read_json()
        .context("bad version manifest")?;
    let version_url = manifest
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|v| v.get("id").and_then(|i| i.as_str()) == Some("1.21.1")))
        .and_then(|v| v.get("url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow!("1.21.1 not found in the Mojang version manifest"))?
        .to_string();
    let version: serde_json::Value = agent
        .get(&version_url)
        .call()
        .context("version json request failed")?
        .into_body()
        .read_json()
        .context("bad version json")?;
    let server = version
        .get("downloads")
        .and_then(|d| d.get("server"))
        .ok_or_else(|| anyhow!("no server download listed for 1.21.1"))?;
    let url = server
        .get("url")
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow!("missing server download url"))?
        .to_string();
    let sha1 = server.get("sha1").and_then(|s| s.as_str()).unwrap_or("").to_string();
    progress("Downloading the vanilla 1.21.1 server jar (first run only, ~50 MB)...");
    let mut resp = agent.get(&url).call().context("server jar download failed")?;
    if resp.status().as_u16() >= 400 {
        bail!("server jar download failed (HTTP {})", resp.status());
    }
    use std::io::Read as _;
    let mut bytes: Vec<u8> = Vec::with_capacity(54 * 1024 * 1024);
    resp.body_mut()
        .as_reader()
        .read_to_end(&mut bytes)
        .context("reading server jar download")?;
    if !sha1.is_empty() && sha1_hex(&bytes) != sha1.to_ascii_lowercase() {
        bail!("the downloaded server jar failed SHA-1 verification");
    }
    if let Some(parent) = jar.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = jar.with_extension("jar.part");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &jar)?;
    Ok(jar)
}

pub struct LocalServer {
    child: Child,
    pub port: u16,
    pub world_dir: PathBuf,
    pid_file: PathBuf,
}

impl LocalServer {
    pub fn shutdown(&mut self) {
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = stdin.write_all(b"stop\n");
            let _ = stdin.flush();
        }
        let mut exited = false;
        for _ in 0..40 {
            if let Ok(Some(_)) = self.child.try_wait() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_file(&self.pid_file);
    }
}

/// A previous RustCraft run may have been killed without stopping its local server. Reap the stale
/// process recorded in `server.pid` so the world's session lock is free again.
fn reap_stale_server(dir: &Path) {
    let pid_file = dir.join("server.pid");
    let Ok(text) = std::fs::read_to_string(&pid_file) else { return };
    let Ok(pid) = text.trim().parse::<u32>() else {
        let _ = std::fs::remove_file(&pid_file);
        return;
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill").args(["-9", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    std::thread::sleep(Duration::from_millis(500));
    let _ = std::fs::remove_file(&pid_file);
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Shared slot holding the running local server so the UI thread can stop it when leaving.
pub type LocalServerSlot = Arc<Mutex<Option<LocalServer>>>;

#[derive(Debug, Clone)]
pub enum LocalEvent {
    Progress(String),
    Ready { port: u16 },
    Failed(String),
}

/// Starts downloading (if needed) and booting the local server on a background thread.
/// The running server process is placed into the returned slot once it is ready to accept
/// connections; dropping the slot's contents stops the server cleanly (`stop` on stdin).
pub fn launch_world_async(
    data_dir: PathBuf,
    world: WorldEntry,
    view_distance: i32,
    simulation_distance: i32,
) -> (Receiver<LocalEvent>, LocalServerSlot) {
    let slot: LocalServerSlot = Arc::new(Mutex::new(None));
    let slot_thread = slot.clone();
    let (tx, rx) = mpsc::channel();
    log::info!(
        "local world: launching '{}' from {} (view {} / simulation {})",
        world.name,
        data_dir.display(),
        view_distance,
        simulation_distance
    );
    let _ = std::thread::Builder::new()
        .name("rustcraft-local-world".into())
        .spawn(move || {
            if let Err(e) = launch_world(&data_dir, world, &slot_thread, &tx, view_distance, simulation_distance) {
                let _ = tx.send(LocalEvent::Failed(format!("{e:#}")));
            }
        });
    (rx, slot)
}

fn launch_world(
    data_dir: &Path,
    mut world: WorldEntry,
    slot: &LocalServerSlot,
    tx: &Sender<LocalEvent>,
    view_distance: i32,
    simulation_distance: i32,
) -> Result<()> {
    let progress = |s: &str| {
        log::info!("local world: {s}");
        let _ = tx.send(LocalEvent::Progress(s.to_string()));
    };
    progress("Checking the Java 21 runtime...");
    let java = find_java(data_dir).ok_or_else(|| {
        anyhow!(
            "Java 21 was not found. Singleplayer worlds run the official vanilla 1.21.1 server locally and need Java 21. \
             Install RustCraft with RustCraft-Setup (which bundles a Java 21 runtime when no Java 21 is installed) or \
             install Java 21 (for example https://adoptium.net)."
        )
    })?;
    log::info!(
        "local world: using Java {} ({}) at {}",
        java.version,
        if java.bundled { "bundled" } else { "system" },
        java.path.display()
    );
    let jar = ensure_server_jar(data_dir, &progress)?;
    let dir = world.dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    reap_stale_server(&dir);
    // Pick a free local port.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").context("could not reserve a local port")?;
        l.local_addr()?.port()
    };
    std::fs::write(dir.join("eula.txt"), "eula=true\n")?;
    let seed_line = if world.seed.is_empty() {
        String::new()
    } else {
        format!("level-seed={}\n", world.seed)
    };
    let gamemode = if world.gamemode == "creative" { "creative" } else { "survival" };
    let view_distance = view_distance.clamp(3, 12);
    let simulation_distance = simulation_distance.clamp(2, view_distance);
    let props = format!(
        "online-mode=false\nserver-ip=127.0.0.1\nserver-port={port}\nmax-players=4\nview-distance={view_distance}\nsimulation-distance={simulation_distance}\ngamemode={gamemode}\nforce-gamemode=true\ndifficulty=normal\nlevel-name=world\n{seed_line}allow-nether=true\nspawn-protection=0\nenable-rcon=false\nmotd=RustCraft Singleplayer\nenable-status=true\nsync-chunk-writes=false\nspawn-animals=true\nspawn-monsters=true\nspawn-npcs=true\n"
    );
    std::fs::write(dir.join("server.properties"), props)?;
    progress("Starting the local vanilla server (the first start generates the world)...");
    let stdout = std::fs::File::create(dir.join("server-console.log")).ok();
    let stderr = std::fs::File::create(dir.join("server-error.log")).ok();
    let mut cmd = Command::new(&java.path);
    cmd.current_dir(&dir)
        .args([
            "-Xms512M",
            "-Xmx2G",
            // G1GC tuning for smoother 20 TPS ticks (fewer long GC pauses while the world runs).
            "-XX:+UseG1GC",
            "-XX:+ParallelRefProcEnabled",
            "-XX:MaxGCPauseMillis=50",
            "-XX:+DisableExplicitGC",
            "-XX:+UnlockExperimentalVMOptions",
            "-XX:G1NewSizePercent=20",
            "-XX:G1ReservePercent=20",
            "-XX:InitiatingHeapOccupancyPercent=15",
            "-XX:+PerfDisableSharedMem",
            "-jar",
        ])
        .arg(&jar)
        .arg("nogui");
    if let Some(o) = stdout {
        cmd.stdout(Stdio::from(o));
    } else {
        cmd.stdout(Stdio::null());
    }
    if let Some(e) = stderr {
        cmd.stderr(Stdio::from(e));
    } else {
        cmd.stderr(Stdio::null());
    }
    cmd.stdin(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = cmd.spawn().context("failed to start the Java 21 local server")?;
    // Let the local server keep ticking ahead of the rendering client when CPU is tight
    // (low-end laptops): mobs, animals and hit registration stay responsive.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        extern "system" {
            fn SetPriorityClass(hProcess: *mut std::ffi::c_void, dwPriorityClass: u32) -> i32;
        }
        const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
        unsafe {
            SetPriorityClass(child.as_raw_handle() as *mut std::ffi::c_void, ABOVE_NORMAL_PRIORITY_CLASS);
        }
    }
    let pid_file = dir.join("server.pid");
    let _ = std::fs::write(&pid_file, child.id().to_string());
    *slot.lock().unwrap() = Some(LocalServer { child, port, world_dir: dir.clone(), pid_file });

    let addr = format!("127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(150);
    let mut polls = 0u32;
    while Instant::now() < deadline {
        {
            let mut guard = slot.lock().unwrap();
            let Some(srv) = guard.as_mut() else {
                bail!("launch cancelled");
            };
            if let Ok(Some(status)) = srv.child.try_wait() {
                drop(guard);
                *slot.lock().unwrap() = None;
                let tail = std::fs::read_to_string(dir.join("server-console.log")).unwrap_or_default();
                let hint: String = tail
                    .lines()
                    .rev()
                    .filter(|l| !l.trim().is_empty())
                    .take(3)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join(" | ");
                bail!("the local server exited during startup ({status}). {hint}");
            }
        }
        if crate::mc::status::ping_server_timeout(&addr, Duration::from_millis(500)).is_ok() {
            world.last_played_unix = now_unix();
            let _ = save_world_meta(&dir, &world);
            let _ = tx.send(LocalEvent::Ready { port });
            return Ok(());
        }
        polls += 1;
        if polls % 8 == 0 {
            progress("Waiting for the local server to finish loading the world...");
        }
        std::thread::sleep(Duration::from_millis(350));
    }
    *slot.lock().unwrap() = None;
    bail!("the local server did not become ready in time");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_java_version_output() {
        let out = "openjdk version \"21.0.13.1\" 2026-11-17 LTS\nOpenJDK Runtime Environment Microsoft-16142612 (build 21.0.13.1+2-LTS)\n";
        assert_eq!(parse_java_version(out), Some(("21.0.13.1".to_string(), 21)));
        assert_eq!(parse_java_version("java version \"1.8.0_401\"\n"), Some(("1.8.0_401".to_string(), 8)));
        assert_eq!(parse_java_version("java version \"17.0.9\" 2023-10-17 LTS\n"), Some(("17.0.9".to_string(), 17)));
        assert_eq!(parse_java_version("no version here"), None);
    }

    #[test]
    fn local_server_profile_limits_low_end_machines() {
        assert_eq!(local_server_profile(10, true), (8, 4));
        assert_eq!(local_server_profile(12, true), (8, 4));
        assert_eq!(local_server_profile(5, true), (5, 4));
        let low_cores = std::thread::available_parallelism().map(|n| n.get() <= 4).unwrap_or(false);
        let (v, s) = local_server_profile(10, false);
        if low_cores {
            assert_eq!((v, s), (8, 4));
        } else {
            assert_eq!((v, s), (10, 5));
            assert_eq!(local_server_profile(6, false), (6, 3));
        }
    }

    #[test]
    fn delete_world_removes_files_and_rejects_unsafe_slugs() {
        let root = std::env::temp_dir().join(format!("rustcraft-delete-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let w = create_world(&root, "Delete Me", "", "survival").unwrap();
        let dir = w.dir(&root);
        std::fs::create_dir_all(dir.join("world")).unwrap();
        let ro = dir.join("world").join("readonly.lock");
        std::fs::write(&ro, b"x").unwrap();
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro, perms).unwrap();
        assert!(dir.exists());
        delete_world(&root, &w).unwrap();
        assert!(!dir.exists());
        // Unsafe slugs must never escape saves/.
        let outside = root.join("keep.txt");
        std::fs::write(&outside, b"keep").unwrap();
        let bad = WorldEntry {
            slug: "../keep.txt".into(),
            name: "bad".into(),
            seed: String::new(),
            gamemode: "survival".into(),
            created_unix: 0,
            last_played_unix: 0,
        };
        assert!(delete_world(&root, &bad).is_err());
        assert!(outside.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
