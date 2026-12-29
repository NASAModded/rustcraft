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
    let dir = entry.dir(data_dir);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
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
    let jar = data_dir.join("versions").join("1.21.1").join("server.jar");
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
pub fn launch_world_async(data_dir: PathBuf, world: WorldEntry) -> (Receiver<LocalEvent>, LocalServerSlot) {
    let slot: LocalServerSlot = Arc::new(Mutex::new(None));
    let slot_thread = slot.clone();
    let (tx, rx) = mpsc::channel();
    log::info!("local world: launching '{}' from {}", world.name, data_dir.display());
    let _ = std::thread::Builder::new()
        .name("rustcraft-local-world".into())
        .spawn(move || {
            if let Err(e) = launch_world(&data_dir, world, &slot_thread, &tx) {
                let _ = tx.send(LocalEvent::Failed(format!("{e:#}")));
            }
        });
    (rx, slot)
}

fn launch_world(data_dir: &Path, mut world: WorldEntry, slot: &LocalServerSlot, tx: &Sender<LocalEvent>) -> Result<()> {
    let progress = |s: &str| {
        log::info!("local world: {s}");
        let _ = tx.send(LocalEvent::Progress(s.to_string()));
    };
    progress("Checking the Java runtime...");
    let java_ok = Command::new("java")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !java_ok {
        bail!("Java 21 was not found on PATH. Singleplayer worlds run the official vanilla 1.21.1 server locally and need a Java runtime (for example https://adoptium.net).");
    }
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
    let props = format!(
        "online-mode=false\nserver-ip=127.0.0.1\nserver-port={port}\nmax-players=4\nview-distance=10\nsimulation-distance=8\ngamemode={gamemode}\nforce-gamemode=true\ndifficulty=normal\nlevel-name=world\n{seed_line}allow-nether=true\nspawn-protection=0\nenable-rcon=false\nmotd=RustCraft Singleplayer\nenable-status=true\nsync-chunk-writes=false\nspawn-animals=true\nspawn-monsters=true\nspawn-npcs=true\n"
    );
    std::fs::write(dir.join("server.properties"), props)?;
    progress("Starting the local vanilla server (the first start generates the world)...");
    let stdout = std::fs::File::create(dir.join("server-console.log")).ok();
    let stderr = std::fs::File::create(dir.join("server-error.log")).ok();
    let mut cmd = Command::new("java");
    cmd.current_dir(&dir)
        .args(["-Xms512M", "-Xmx2G", "-jar"])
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
    let child = cmd.spawn().context("failed to start Java (is Java 21 installed?)")?;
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
