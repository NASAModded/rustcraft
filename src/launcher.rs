//! Built-in launcher / first-run setup.
//!
//! RustCraft bundles no Mojang assets. When no Minecraft: Java Edition 1.21.1 client jar is
//! installed, the app opens a launcher-style setup screen that downloads the official client
//! jar from Mojang's public version manifest (the same file the official launcher fetches),
//! verifies its SHA-1 and caches it as `<data_dir>/assets/minecraft-client.jar`.

use crate::local::{self, WorldEntry};
use anyhow::{anyhow, bail, Context, Result};
use egui::{Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use sha1::{Digest, Sha1};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

pub const VERSION: &str = "1.21.1";
pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
const MIN_JAR_BYTES: u64 = 1_000_000;

const COL_BG: Color32 = Color32::from_rgb(11, 13, 18);
const COL_PANEL_2: Color32 = Color32::from_rgb(26, 30, 40);
const COL_BORDER: Color32 = Color32::from_rgb(43, 49, 63);
const COL_ORANGE: Color32 = Color32::from_rgb(255, 122, 46);
const COL_LIME: Color32 = Color32::from_rgb(155, 232, 108);
const COL_TEXT: Color32 = Color32::from_rgb(237, 240, 246);
const COL_MUTED: Color32 = Color32::from_rgb(146, 157, 174);
const COL_DIM: Color32 = Color32::from_rgb(96, 106, 122);
const COL_DANGER: Color32 = Color32::from_rgb(255, 95, 95);
const COL_AMBER: Color32 = Color32::from_rgb(250, 190, 80);

/// Minecraft versions the launcher knows about (shown in the version dropdown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionInfo {
    pub id: &'static str,
    pub protocol: u32,
    pub label: &'static str,
}

pub const VERSIONS: [VersionInfo; 1] = [VersionInfo { id: VERSION, protocol: 767, label: "Minecraft 1.21.1" }];

/// Where the launcher caches the downloaded official 1.21.1 client jar.
pub fn client_jar_path(data_dir: &Path) -> PathBuf {
    data_dir.join("assets").join("minecraft-client.jar")
}

/// Client jar path for a supported version (1.21.1 keeps the historical path).
pub fn client_jar_path_for(data_dir: &Path, version: &str) -> PathBuf {
    if version == VERSION {
        client_jar_path(data_dir)
    } else {
        data_dir.join("assets").join(version).join("minecraft-client.jar")
    }
}

fn file_size_at_least(path: &Path, min: u64) -> bool {
    std::fs::metadata(path).map(|m| m.is_file() && m.len() >= min).unwrap_or(false)
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Downloads the official vanilla 1.21.1 client jar from Mojang's public version manifest,
/// verifies its SHA-1 and stores it at [`client_jar_path`]. Emits status/progress events while
/// running; the final `Done`/`Failed` events are sent by the caller's wrapper.
pub fn download_client_jar(data_dir: &Path, emit: &dyn Fn(LauncherEvent)) -> Result<PathBuf> {
    let dest = client_jar_path(data_dir);
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_per_call(Some(Duration::from_secs(60)))
        .timeout_global(Some(Duration::from_secs(900)))
        .build()
        .new_agent();
    emit(LauncherEvent::Status("Contacting Mojang's version manifest...".into()));
    let manifest: serde_json::Value = agent
        .get(MANIFEST_URL)
        .call()
        .context("version manifest request failed")?
        .into_body()
        .read_json()
        .context("bad version manifest")?;
    let version_url = manifest
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|v| v.get("id").and_then(|i| i.as_str()) == Some(VERSION)))
        .and_then(|v| v.get("url"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow!("Minecraft {VERSION} was not found in Mojang's version manifest"))?
        .to_string();
    emit(LauncherEvent::Status(format!("Reading the Minecraft {VERSION} version file...")));
    let version: serde_json::Value = agent
        .get(&version_url)
        .call()
        .context("version file request failed")?
        .into_body()
        .read_json()
        .context("bad version file")?;
    let client = version
        .get("downloads")
        .and_then(|d| d.get("client"))
        .ok_or_else(|| anyhow!("no client download listed for Minecraft {VERSION}"))?;
    let url = client
        .get("url")
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow!("missing client download url"))?
        .to_string();
    let expected_sha1 = client.get("sha1").and_then(|s| s.as_str()).unwrap_or("").to_ascii_lowercase();
    let expected_size = client.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
    emit(LauncherEvent::Status(format!("Downloading the Minecraft {VERSION} client jar from Mojang...")));
    let mut resp = agent.get(&url).call().context("client jar download failed")?;
    let status = resp.status().as_u16();
    if status >= 400 {
        bail!("client jar download failed (HTTP {status})");
    }
    let mut total = resp.body().content_length().unwrap_or(0);
    if total == 0 {
        total = expected_size;
    }
    if total > MAX_DOWNLOAD_BYTES {
        bail!("client jar download is unexpectedly large ({total} bytes)");
    }
    emit(LauncherEvent::Progress { done: 0, total });
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let tmp = dest.with_extension("jar.part");
    let result = (|| -> Result<()> {
        let mut file = std::io::BufWriter::new(std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?);
        let mut reader = resp.body_mut().as_reader();
        let mut hasher = Sha1::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut done: u64 = 0;
        let mut last_emit = Instant::now();
        loop {
            let n = reader.read(&mut buf).context("reading client jar download")?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > MAX_DOWNLOAD_BYTES {
                bail!("client jar download exceeded the size limit");
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).context("writing temporary client jar")?;
            if last_emit.elapsed() >= Duration::from_millis(60) {
                emit(LauncherEvent::Progress { done, total: total.max(done) });
                last_emit = Instant::now();
            }
        }
        file.flush().context("flushing temporary client jar")?;
        drop(file);
        emit(LauncherEvent::Progress { done, total: total.max(done) });
        let digest: [u8; 20] = hasher.finalize().into();
        let actual = hex(&digest);
        if !expected_sha1.is_empty() && actual != expected_sha1 {
            bail!("SHA-1 verification failed for the downloaded client jar (expected {expected_sha1}, got {actual})");
        }
        if done < MIN_JAR_BYTES {
            bail!("the downloaded client jar is unexpectedly small ({done} bytes)");
        }
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(&tmp, &dest).with_context(|| format!("moving the client jar into {}", dest.display()))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    emit(LauncherEvent::Done(dest.clone()));
    Ok(dest)
}

/// Deletes the cached Minecraft 1.21.1 client + singleplayer server jars and downloads fresh,
/// SHA-1-verified copies. Used by the launcher's "Reinstall 1.21.1" action.
pub fn reinstall_client(data_dir: &Path, emit: &dyn Fn(LauncherEvent)) -> Result<()> {
    let jar = client_jar_path(data_dir);
    let _ = std::fs::remove_file(&jar);
    let _ = std::fs::remove_file(jar.with_extension("jar.part"));
    let server = local::server_jar_path(data_dir);
    let _ = std::fs::remove_file(&server);
    let _ = std::fs::remove_file(server.with_extension("jar.part"));
    download_client_jar(data_dir, &|ev| {
        if matches!(ev, LauncherEvent::Status(_) | LauncherEvent::Progress { .. }) {
            emit(ev);
        }
    })?;
    emit(LauncherEvent::Status("Downloading the Minecraft 1.21.1 server jar...".into()));
    if let Err(e) = local::ensure_server_jar(data_dir, &|s| emit(LauncherEvent::Status(s.to_string()))) {
        // The client jar is already repaired; singleplayer re-downloads the server jar on demand.
        log::warn!("reinstall: server jar download failed (will retry on first singleplayer launch): {e:#}");
    }
    Ok(())
}

/// Headless `--download-assets` entry point: downloads the client jar and prints progress.
pub fn cli_download(data_dir: &Path) -> i32 {
    println!("RustCraft setup: fetching the Minecraft {VERSION} client jar into {}", client_jar_path(data_dir).display());
    let last_pct = std::cell::Cell::new(-1i32);
    let res = download_client_jar(data_dir, &|ev| match ev {
        LauncherEvent::Status(s) => println!("  {s}"),
        LauncherEvent::Progress { done, total } => {
            let pct = if total > 0 { ((done as f64 / total as f64) * 100.0).floor() as i32 } else { 0 };
            if pct != last_pct.get() {
                last_pct.set(pct);
                println!("  {pct:3}%  {:5.1} / {:5.1} MB", done as f64 / 1_048_576.0, total.max(done) as f64 / 1_048_576.0);
            }
        }
        _ => {}
    });
    match res {
        Ok(p) => {
            println!("Saved {} (SHA-1 verified)", p.display());
            0
        }
        Err(e) => {
            eprintln!("Download failed: {e:#}");
            1
        }
    }
}

#[derive(Debug)]
pub enum LauncherEvent {
    Status(String),
    Progress { done: u64, total: u64 },
    Done(PathBuf),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherJobKind {
    Install,
    Reinstall,
}

#[derive(Debug, Clone)]
pub enum LauncherPhase {
    Idle,
    Working { kind: LauncherJobKind, status: String, done: u64, total: u64 },
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum LauncherAction {
    None,
    /// Start installing (or reinstalling) the selected Minecraft version.
    Install { reinstall: bool },
    /// Enter the game (or install first / load the assets if needed); App decides.
    Launch,
    DeleteWorld(WorldEntry),
    PlayWorld(WorldEntry),
    Quit,
}

/// Persistent launcher state: used for first-run setup, the startup screen and the in-app
/// "Launcher" page. Always keeps the selected version, install status, Java runtime status and
/// the singleplayer world list up to date.
pub struct LauncherState {
    pub phase: LauncherPhase,
    rx: Option<Receiver<LauncherEvent>>,
    pending_jar: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub selected_version: usize,
    pub worlds: Vec<WorldEntry>,
    pub delete_confirm: Option<String>,
    pub world_error: Option<String>,
    pub java: local::JavaStatus,
    pub error: Option<String>,
    pub last_message: Option<String>,
    /// When set, App enters the game as soon as the running install job completes.
    pub launch_on_done: bool,
}

impl LauncherState {
    pub fn new(data_dir: &Path, initial_error: Option<String>) -> Self {
        let mut s = Self {
            phase: LauncherPhase::Idle,
            rx: None,
            pending_jar: None,
            data_dir: data_dir.to_path_buf(),
            selected_version: 0,
            worlds: Vec::new(),
            delete_confirm: None,
            world_error: None,
            java: local::JavaStatus { found: false, bundled: false, version: String::new(), path: String::new() },
            error: initial_error,
            last_message: None,
            launch_on_done: false,
        };
        s.refresh();
        s
    }

    pub fn selected(&self) -> VersionInfo {
        VERSIONS[self.selected_version.min(VERSIONS.len() - 1)]
    }

    pub fn jar_path(&self) -> PathBuf {
        client_jar_path_for(&self.data_dir, self.selected().id)
    }

    pub fn client_installed(&self) -> bool {
        file_size_at_least(&self.jar_path(), MIN_JAR_BYTES)
    }

    pub fn server_installed(&self) -> bool {
        file_size_at_least(&local::server_jar_path(&self.data_dir), MIN_JAR_BYTES)
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.phase, LauncherPhase::Working { .. })
    }

    /// Re-reads the world list and Java runtime status.
    pub fn refresh(&mut self) {
        self.worlds = local::list_worlds(&self.data_dir);
        self.java = local::java_status(&self.data_dir);
    }

    pub fn refresh_worlds(&mut self) {
        self.worlds = local::list_worlds(&self.data_dir);
    }

    /// Refreshes while (re)opening the launcher.
    pub fn open(&mut self) {
        self.refresh();
        self.delete_confirm = None;
        self.world_error = None;
    }

    /// Starts the background install / reinstall worker.
    pub fn start_job(&mut self, kind: LauncherJobKind) {
        if self.is_busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.pending_jar = None;
        self.error = None;
        self.last_message = None;
        self.phase = LauncherPhase::Working {
            kind,
            status: "Contacting Mojang's version manifest...".into(),
            done: 0,
            total: 0,
        };
        let data_dir = self.data_dir.clone();
        std::thread::spawn(move || {
            let tx_events = tx.clone();
            let emit = |ev: LauncherEvent| {
                if matches!(ev, LauncherEvent::Status(_) | LauncherEvent::Progress { .. }) {
                    let _ = tx_events.send(ev);
                }
            };
            let res: Result<PathBuf> = match kind {
                LauncherJobKind::Install => download_client_jar(&data_dir, &emit),
                LauncherJobKind::Reinstall => reinstall_client(&data_dir, &emit).map(|_| client_jar_path(&data_dir)),
            };
            match res {
                Ok(p) => {
                    let _ = tx.send(LauncherEvent::Done(p));
                }
                Err(e) => {
                    let _ = tx.send(LauncherEvent::Failed(format!("{e:#}")));
                }
            }
        });
    }

    /// Drains events from the background worker (call once per frame).
    pub fn poll(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                LauncherEvent::Status(s) => {
                    if let LauncherPhase::Working { status, .. } = &mut self.phase {
                        *status = s;
                    }
                }
                LauncherEvent::Progress { done, total } => {
                    if let LauncherPhase::Working { done: d, total: t, .. } = &mut self.phase {
                        *d = done;
                        *t = total;
                    }
                }
                LauncherEvent::Done(p) => {
                    let kind = if let LauncherPhase::Working { kind, .. } = &self.phase { *kind } else { LauncherJobKind::Install };
                    self.rx = None;
                    self.pending_jar = Some(p);
                    self.phase = LauncherPhase::Idle;
                    self.error = None;
                    self.last_message = Some(match kind {
                        LauncherJobKind::Install => "Minecraft 1.21.1 client assets installed and verified (SHA-1).".into(),
                        LauncherJobKind::Reinstall => "Minecraft 1.21.1 reinstalled: client assets and singleplayer server jar re-downloaded and verified.".into(),
                    });
                    self.refresh();
                }
                LauncherEvent::Failed(e) => {
                    self.rx = None;
                    self.phase = LauncherPhase::Failed(e);
                    self.refresh();
                }
            }
        }
    }

    pub fn take_pending_jar(&mut self) -> Option<PathBuf> {
        self.pending_jar.take()
    }

    pub fn delete_world(&mut self, entry: &WorldEntry) {
        self.delete_confirm = None;
        match local::delete_world(&self.data_dir, entry) {
            Ok(()) => {
                self.world_error = None;
                self.last_message = Some(format!("Deleted world '{}'.", entry.name));
                self.refresh_worlds();
            }
            Err(e) => {
                self.world_error = Some(format!("Could not delete '{}': {e:#}", entry.name));
            }
        }
    }
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(19, 22, 29, 220))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 4))
        .stroke(Stroke::new(1.0, COL_BORDER))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(color));
        });
}

fn launcher_panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::NONE
        .fill(Color32::from_rgb(12, 15, 21))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(12, 9))
        .stroke(Stroke::new(1.0, COL_BORDER))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn progress_bar(ui: &mut egui::Ui, done: u64, total: u64, scroll: bool) {
    let time = ui.input(|i| i.time) as f32;
    let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 12.0), Sense::hover());
    ui.painter().rect_filled(bar_rect, CornerRadius::same(6), Color32::from_rgb(10, 12, 17));
    ui.painter().rect_stroke(bar_rect, CornerRadius::same(6), Stroke::new(1.0, COL_BORDER), StrokeKind::Inside);
    let inner = bar_rect.shrink(2.0);
    if total > 0 {
        let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
        if frac > 0.0005 {
            let w = (inner.width() * frac).max(6.0).min(inner.width());
            let fill = Rect::from_min_size(inner.min, Vec2::new(w, inner.height()));
            ui.painter().rect_filled(fill, CornerRadius::same(5), COL_ORANGE);
        }
    } else if scroll {
        let seg = (inner.width() * 0.3).min(180.0);
        let t = (time * 0.75).fract();
        let x0 = inner.left() + (inner.width() + seg) * t - seg;
        let left = x0.max(inner.left());
        let right = (x0 + seg).min(inner.right());
        if right - left > 1.0 {
            let seg_rect = Rect::from_min_max(Pos2::new(left, inner.top()), Pos2::new(right, inner.bottom()));
            ui.painter().rect_filled(seg_rect, CornerRadius::same(5), Color32::from_rgb(255, 150, 80));
        }
    }
}

/// Draws the permanent launcher screen (full-window) and returns the action requested this frame.
/// `assets_loaded` is true once the live game/scene exists, which enables "Play" on worlds and
/// turns the primary button into "Launch RustCraft".
pub fn draw_launcher(ctx: &egui::Context, state: &mut LauncherState, assets_loaded: bool) -> LauncherAction {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("launcher_bg")));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(screen.left_top(), Color32::from_rgb(17, 22, 34));
    mesh.colored_vertex(screen.right_top(), Color32::from_rgb(12, 16, 26));
    mesh.colored_vertex(screen.right_bottom(), Color32::from_rgb(7, 9, 14));
    mesh.colored_vertex(screen.left_bottom(), Color32::from_rgb(9, 11, 17));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    bg.add(egui::Shape::mesh(mesh));
    for i in 0..16 {
        let r = 620.0 - i as f32 * 36.0;
        bg.circle_filled(
            Pos2::new(screen.center().x, screen.top() + 10.0),
            r,
            Color32::from_rgba_unmultiplied(255, 122, 46, 2),
        );
    }

    let v = state.selected();
    egui::Area::new(egui::Id::new("launcher_brand"))
        .anchor(Align2::LEFT_TOP, Vec2::new(26.0, 20.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(5), COL_ORANGE);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "R", FontId::new(18.0, egui::FontFamily::Proportional), COL_BG);
                ui.add_space(2.0);
                ui.label(RichText::new("RUSTCRAFT").size(20.0).strong().color(COL_TEXT));
                ui.label(RichText::new("LAUNCHER").size(11.0).strong().color(COL_DIM));
            });
        });
    egui::Area::new(egui::Id::new("launcher_topright"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(-26.0, 22.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                pill(ui, &format!("{}  -  PROTOCOL {}", v.id, v.protocol), COL_LIME);
                pill(ui, &format!("v{}", env!("CARGO_PKG_VERSION")), COL_MUTED);
            });
        });

    let mut action = LauncherAction::None;
    egui::Area::new(egui::Id::new("launcher_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, 8.0))
        .default_size(Vec2::new(804.0, 720.0))
        // Middle (not Foreground) so the version dropdown popup, which egui draws in the
        // Foreground order, appears above the card instead of underneath it.
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(17, 20, 27, 244))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(22))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(760.0);
                    ui.label(RichText::new("RUSTCRAFT LAUNCHER").size(12.0).strong().color(COL_ORANGE));
                    ui.add_space(1.0);
                    ui.label(RichText::new("Launch RustCraft").size(28.0).strong().color(COL_TEXT));
                    ui.add_space(8.0);

                    // ---- version dropdown ----
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(Vec2::new(92.0, 24.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.label(RichText::new("VERSION").size(11.0).strong().color(COL_DIM));
                        });
                        let prev = state.selected_version;
                        egui::ComboBox::from_id_salt("launcher_version")
                            .width(290.0)
                            .selected_text(
                                RichText::new(format!("{}  (protocol {})", v.label, v.protocol))
                                    .size(13.5)
                                    .strong()
                                    .color(COL_TEXT),
                            )
                            .show_ui(ui, |ui| {
                                for (i, ver) in VERSIONS.iter().enumerate() {
                                    ui.selectable_value(&mut state.selected_version, i, format!("{}  -  protocol {}", ver.label, ver.protocol));
                                }
                            });
                        if state.selected_version != prev {
                            state.delete_confirm = None;
                            state.last_message = None;
                            state.error = None;
                        }
                        ui.label(RichText::new("only 1.21.1 is supported right now").size(11.0).color(COL_DIM));
                    });
                    ui.add_space(8.0);

                    // ---- error banner ----
                    let banner = state
                        .error
                        .clone()
                        .or_else(|| if let LauncherPhase::Failed(e) = &state.phase { Some(e.clone()) } else { None });
                    if let Some(err) = banner {
                        Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(255, 95, 95, 22))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::same(10))
                            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 95, 95, 130)))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("THAT DID NOT WORK").size(11.0).strong().color(COL_DANGER));
                                        ui.add(egui::Label::new(RichText::new(&err).size(12.0).color(COL_TEXT)).wrap());
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            state.error = None;
                                            if matches!(state.phase, LauncherPhase::Failed(_)) {
                                                state.phase = LauncherPhase::Idle;
                                            }
                                        }
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }

                    // ---- game files ----
                    // `data_jar` is the copy cached in RustCraft's own data folder; `assets_loaded`
                    // means the app is already running from some 1.21.1 jar (possibly one found
                    // elsewhere on the PC, e.g. %APPDATA%\.minecraft or a Gradle cache).
                    let data_jar = state.client_installed();
                    let server_installed = state.server_installed();
                    let busy = state.is_busy();
                    launcher_panel(ui, |ui| {
                        ui.label(RichText::new(format!("{} FILES", v.label.to_uppercase())).size(11.0).strong().color(COL_DIM));
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                if data_jar {
                                    ui.label(RichText::new("Client assets installed").size(13.5).strong().color(COL_LIME));
                                } else if assets_loaded {
                                    ui.label(RichText::new("Using an existing 1.21.1 client jar found on this PC").size(13.5).strong().color(COL_LIME));
                                } else {
                                    ui.label(RichText::new("Client assets not installed (about 26 MB download)").size(13.5).strong().color(COL_AMBER));
                                }
                                let jar_line = if data_jar || !assets_loaded {
                                    format!("Client jar: {}", state.jar_path().display())
                                } else {
                                    format!("RustCraft cache (optional): {}", state.jar_path().display())
                                };
                                ui.label(RichText::new(jar_line).size(11.0).color(COL_DIM));
                                let server_line = if server_installed {
                                    "Singleplayer server jar: installed".to_string()
                                } else {
                                    "Singleplayer server jar: fetched on first world launch (about 50 MB)".to_string()
                                };
                                ui.label(RichText::new(server_line).size(11.0).color(COL_DIM));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_enabled_ui(!busy, |ui| {
                                    if data_jar {
                                        if ui
                                            .add(
                                                egui::Button::new(RichText::new("  Reinstall 1.21.1  ").size(12.0).strong().color(COL_TEXT))
                                                    .fill(COL_PANEL_2)
                                                    .stroke(Stroke::new(1.0, COL_BORDER))
                                                    .corner_radius(CornerRadius::same(8))
                                                    .min_size(Vec2::new(0.0, 30.0)),
                                            )
                                            .on_hover_text("Delete the cached 1.21.1 files and download fresh, SHA-1-verified copies from Mojang")
                                            .clicked()
                                        {
                                            action = LauncherAction::Install { reinstall: true };
                                        }
                                    } else if ui
                                        .add(
                                            egui::Button::new(RichText::new("  Install 1.21.1  ").size(12.0).strong().color(COL_TEXT))
                                                .fill(COL_PANEL_2)
                                                .stroke(Stroke::new(1.0, COL_BORDER))
                                                .corner_radius(CornerRadius::same(8))
                                                .min_size(Vec2::new(0.0, 30.0)),
                                        )
                                        .on_hover_text("Download the official 1.21.1 client jar into RustCraft's data folder (SHA-1 verified)")
                                        .clicked()
                                    {
                                        action = LauncherAction::Install { reinstall: false };
                                    }
                                });
                            });
                        });
                        if let LauncherPhase::Working { kind, status, done, total } = &state.phase {
                            ui.add_space(6.0);
                            let tag = match kind {
                                LauncherJobKind::Install => "INSTALLING",
                                LauncherJobKind::Reinstall => "REINSTALLING",
                            };
                            ui.label(RichText::new(format!("{tag} MINECRAFT 1.21.1...")).size(11.0).strong().color(COL_ORANGE));
                            ui.add_space(2.0);
                            progress_bar(ui, *done, *total, true);
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(status).size(12.0).color(COL_TEXT));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if *total > 0 {
                                        ui.label(
                                            RichText::new(format!(
                                                "{:.1} / {:.1} MB  ({:.0}%)",
                                                *done as f64 / 1_048_576.0,
                                                *total as f64 / 1_048_576.0,
                                                (*done as f64 / *total as f64 * 100.0).clamp(0.0, 100.0)
                                            ))
                                            .size(11.5)
                                            .color(COL_MUTED),
                                        );
                                    }
                                });
                            });
                        }
                        if !busy {
                            if let Some(msg) = &state.last_message {
                                ui.add_space(4.0);
                                ui.label(RichText::new(msg).size(12.0).color(COL_LIME));
                            }
                        }
                    });
                    ui.add_space(6.0);

                    // ---- Java runtime ----
                    launcher_panel(ui, |ui| {
                        ui.label(RichText::new("JAVA 21 RUNTIME (SINGLEPLAYER)").size(11.0).strong().color(COL_DIM));
                        ui.add_space(2.0);
                        if state.java.found {
                            let kind = if state.java.bundled { "Bundled Java" } else { "System Java" };
                            ui.label(RichText::new(format!("{kind} {} - ready", state.java.version)).size(13.0).strong().color(COL_LIME));
                            ui.label(RichText::new(state.java.path.clone()).size(11.0).color(COL_DIM).monospace());
                        } else {
                            ui.label(RichText::new("Java 21 not found").size(13.0).strong().color(COL_AMBER));
                            ui.label(
                                RichText::new(
                                    "Install RustCraft with RustCraft-Setup (it bundles a Java 21 runtime when no Java 21 is installed) \
                                     or install Java 21 from adoptium.net. Multiplayer still works without it.",
                                )
                                .size(11.5)
                                .color(COL_MUTED),
                            );
                        }
                    });
                    ui.add_space(10.0);

                    // ---- primary launch row ----
                    ui.horizontal(|ui| {
                        let label = if assets_loaded {
                            "  LAUNCH RUSTCRAFT  "
                        } else if data_jar {
                            "  LOAD & LAUNCH RUSTCRAFT  "
                        } else {
                            "  INSTALL 1.21.1 & LAUNCH  "
                        };
                        let btn = egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::from_rgb(20, 13, 8)))
                            .fill(if busy { Color32::from_rgb(120, 74, 42) } else { COL_ORANGE })
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(9))
                            .min_size(Vec2::new(330.0, 44.0));
                        if ui.add_enabled(!busy, btn).clicked() {
                            action = LauncherAction::Launch;
                        }
                        ui.add_space(8.0);
                        let quit = egui::Button::new(RichText::new("Quit").size(14.0).color(COL_TEXT))
                            .min_size(Vec2::new(92.0, 44.0))
                            .corner_radius(CornerRadius::same(9));
                        if ui.add(quit).clicked() {
                            action = LauncherAction::Quit;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let note = if busy {
                                "Downloading official Mojang files..."
                            } else if assets_loaded {
                                "Opens RustCraft: server list and singleplayer worlds."
                            } else if data_jar {
                                "Loads the installed 1.21.1 assets and opens the game."
                            } else {
                                "Fetches and verifies the 1.21.1 client jar, then opens the game."
                            };
                            ui.label(RichText::new(note).size(11.0).color(COL_DIM));
                        });
                    });
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(2.0);

                    // ---- worlds (delete / play) ----
                    let worlds = state.worlds.clone();
                    ui.label(RichText::new(format!("YOUR WORLDS ({})", worlds.len())).size(11.0).strong().color(COL_DIM));
                    ui.add_space(3.0);
                    if worlds.is_empty() {
                        ui.label(RichText::new("No worlds yet. Launch RustCraft, open Singleplayer and create one.").size(12.0).color(COL_DIM));
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("launcher_worlds")
                            .max_height(148.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for w in &worlds {
                                    let confirming = state.delete_confirm.as_deref() == Some(w.slug.as_str());
                                    Frame::NONE
                                        .fill(Color32::from_rgb(21, 24, 32))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(10, 5))
                                        .stroke(Stroke::new(1.0, COL_BORDER))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 0.0;
                                                    ui.label(RichText::new(&w.name).size(13.5).strong().color(COL_TEXT));
                                                    let seed = if w.seed.is_empty() {
                                                        "random seed".to_string()
                                                    } else {
                                                        format!("seed {}", w.seed)
                                                    };
                                                    ui.label(RichText::new(format!("{} - {seed}", w.gamemode_label())).size(11.5).color(COL_MUTED));
                                                });
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if confirming {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(RichText::new("Confirm delete").size(12.0).color(COL_BG))
                                                                    .fill(COL_DANGER)
                                                                    .stroke(Stroke::NONE)
                                                                    .corner_radius(CornerRadius::same(6)),
                                                            )
                                                            .clicked()
                                                        {
                                                            action = LauncherAction::DeleteWorld(w.clone());
                                                        }
                                                        if ui.small_button("Cancel").clicked() {
                                                            state.delete_confirm = None;
                                                        }
                                                    } else {
                                                        if ui.small_button("Delete").clicked() {
                                                            state.delete_confirm = Some(w.slug.clone());
                                                        }
                                                        let play = egui::Button::new(RichText::new("  Play  ").strong().color(COL_BG))
                                                            .fill(COL_ORANGE)
                                                            .stroke(Stroke::NONE)
                                                            .corner_radius(CornerRadius::same(6))
                                                            .min_size(Vec2::new(74.0, 26.0));
                                                        let can_play = assets_loaded && !busy && state.java.found;
                                                        let resp = ui.add_enabled(can_play, play);
                                                        if resp.clicked() {
                                                            action = LauncherAction::PlayWorld(w.clone());
                                                        }
                                                        if !can_play {
                                                            resp.on_disabled_hover_text("Click Launch RustCraft first (loads the 1.21.1 assets); singleplayer also needs Java 21");
                                                        }
                                                    }
                                                });
                                            });
                                        });
                                    ui.add_space(3.0);
                                }
                            });
                    }
                    if let Some(err) = &state.world_error {
                        ui.add_space(2.0);
                        ui.label(RichText::new(err).size(11.5).color(COL_DANGER));
                    }
                });
        });

    egui::Area::new(egui::Id::new("launcher_footer"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -14.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!(
                    "RustCraft {}  -  github.com/NASAModded/rustcraft  -  Mojang game assets are downloaded on demand, never bundled (bundled Java 21 runtime for singleplayer).",
                    env!("CARGO_PKG_VERSION")
                ))
                .size(11.0)
                .color(COL_DIM),
            );
        });

    if state.is_busy() {
        ctx.request_repaint_after(Duration::from_millis(30));
    }
    action
}
