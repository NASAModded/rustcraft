//! Built-in launcher / first-run setup.
//!
//! RustCraft bundles no Mojang assets. When no Minecraft: Java Edition 1.21.1 client jar is
//! installed, the app opens a launcher-style setup screen that downloads the official client
//! jar from Mojang's public version manifest (the same file the official launcher fetches),
//! verifies its SHA-1 and caches it as `<data_dir>/assets/minecraft-client.jar`.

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
const COL_BORDER: Color32 = Color32::from_rgb(43, 49, 63);
const COL_ORANGE: Color32 = Color32::from_rgb(255, 122, 46);
const COL_LIME: Color32 = Color32::from_rgb(155, 232, 108);
const COL_TEXT: Color32 = Color32::from_rgb(237, 240, 246);
const COL_MUTED: Color32 = Color32::from_rgb(146, 157, 174);
const COL_DIM: Color32 = Color32::from_rgb(96, 106, 122);
const COL_DANGER: Color32 = Color32::from_rgb(255, 95, 95);
const COL_AMBER: Color32 = Color32::from_rgb(250, 190, 80);

/// Where the launcher caches the downloaded official 1.21.1 client jar.
pub fn client_jar_path(data_dir: &Path) -> PathBuf {
    data_dir.join("assets").join("minecraft-client.jar")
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

#[derive(Debug, Clone, PartialEq)]
pub enum SetupPhase {
    Welcome,
    Downloading { status: String, done: u64, total: u64 },
    Loading { status: String },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupAction {
    None,
    Download,
    Quit,
}

/// UI state for the first-run setup / launcher screen.
pub struct SetupState {
    pub phase: SetupPhase,
    pub rx: Option<Receiver<LauncherEvent>>,
    pub pending_jar: Option<PathBuf>,
    pub jar_path: PathBuf,
    pub data_dir: PathBuf,
}

impl SetupState {
    pub fn new(data_dir: &Path, initial_error: Option<String>) -> Self {
        let phase = match initial_error {
            Some(e) => SetupPhase::Failed(e),
            None => SetupPhase::Welcome,
        };
        Self {
            phase,
            rx: None,
            pending_jar: None,
            jar_path: client_jar_path(data_dir),
            data_dir: data_dir.to_path_buf(),
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.phase, SetupPhase::Downloading { .. } | SetupPhase::Loading { .. })
    }

    /// Starts the background download worker.
    pub fn start_download(&mut self) {
        if self.is_busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.pending_jar = None;
        self.phase = SetupPhase::Downloading {
            status: "Contacting Mojang's version manifest...".into(),
            done: 0,
            total: 0,
        };
        let data_dir = self.data_dir.clone();
        std::thread::spawn(move || {
            let tx_events = tx.clone();
            let res = download_client_jar(&data_dir, &|ev| {
                // Progress/status events only; the terminal Done/Failed event is sent below.
                if matches!(ev, LauncherEvent::Status(_) | LauncherEvent::Progress { .. }) {
                    let _ = tx_events.send(ev);
                }
            });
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

    /// Drains events from the download worker (call once per frame).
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
                    if let SetupPhase::Downloading { status, .. } = &mut self.phase {
                        *status = s;
                    }
                }
                LauncherEvent::Progress { done, total } => {
                    if let SetupPhase::Downloading { done: d, total: t, .. } = &mut self.phase {
                        *d = done;
                        *t = total;
                    }
                }
                LauncherEvent::Done(p) => {
                    self.rx = None;
                    self.pending_jar = Some(p);
                    self.phase = SetupPhase::Loading {
                        status: "Download complete. Loading vanilla textures, models and language files...".into(),
                    };
                }
                LauncherEvent::Failed(e) => {
                    self.rx = None;
                    self.phase = SetupPhase::Failed(e);
                }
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

fn info_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::NONE
        .fill(Color32::from_rgb(11, 13, 18))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(14))
        .stroke(Stroke::new(1.0, COL_BORDER))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn info_row(ui: &mut egui::Ui, key: &str, value: &str, mono: bool) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(92.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
            ui.label(RichText::new(key).size(11.0).strong().color(COL_DIM));
        });
        let mut text = RichText::new(value).size(13.0).color(COL_TEXT);
        if mono {
            text = RichText::new(value).size(12.0).color(COL_AMBER).monospace();
        }
        let avail = ui.available_width();
        ui.allocate_ui_with_layout(Vec2::new(avail, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.add(egui::Label::new(text).wrap());
        });
    });
    ui.add_space(3.0);
}

fn draw_welcome(ui: &mut egui::Ui, setup: &SetupState, error: Option<&str>, action: &mut SetupAction) {
    ui.label(RichText::new("FIRST-TIME SETUP").size(12.0).strong().color(COL_ORANGE));
    ui.add_space(2.0);
    ui.label(RichText::new("Download Minecraft 1.21.1").size(30.0).strong().color(COL_TEXT));
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(
            RichText::new(
                "RustCraft is a native client and bundles no Mojang assets. It reads the official textures, block models, \
                 language files and item icons from the Minecraft: Java Edition 1.21.1 client jar - the same file the \
                 official launcher downloads for you.",
            )
            .size(14.5)
            .color(COL_MUTED),
        )
        .wrap(),
    );
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            RichText::new(
                "Let RustCraft fetch it directly from Mojang's public download servers. This is a one-time download; the \
                 jar is checked against Mojang's SHA-1 and cached for future launches.",
            )
            .size(14.5)
            .color(COL_MUTED),
        )
        .wrap(),
    );
    ui.add_space(12.0);
    if let Some(err) = error {
        Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(255, 95, 95, 22))
            .corner_radius(CornerRadius::same(9))
            .inner_margin(Margin::same(12))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 95, 95, 130)))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("SETUP COULD NOT FINISH").size(11.0).strong().color(COL_DANGER));
                ui.add(egui::Label::new(RichText::new(err).size(13.0).color(COL_TEXT)).wrap());
            });
        ui.add_space(10.0);
    }
    info_card(ui, |ui| {
        info_row(ui, "SOURCE", "piston-meta.mojang.com - Mojang AB's public version manifest and download servers", false);
        info_row(ui, "DOWNLOAD", "Minecraft: Java Edition 1.21.1 client jar  -  about 26 MB", false);
        info_row(ui, "VERIFIED", "SHA-1 checksum from Mojang's version file", false);
        info_row(ui, "SAVED TO", &setup.jar_path.display().to_string(), true);
    });
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        let label = if error.is_some() { "  Retry download  " } else { "  Download Minecraft 1.21.1  " };
        let btn = egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::from_rgb(20, 13, 8)))
            .fill(COL_ORANGE)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(9))
            .min_size(Vec2::new(300.0, 44.0));
        if ui.add(btn).clicked() {
            *action = SetupAction::Download;
        }
        ui.add_space(8.0);
        let quit = egui::Button::new(RichText::new("Quit").size(15.0).color(COL_TEXT))
            .min_size(Vec2::new(110.0, 44.0))
            .corner_radius(CornerRadius::same(9));
        if ui.add(quit).clicked() {
            *action = SetupAction::Quit;
        }
    });
    ui.add_space(12.0);
    ui.add(
        egui::Label::new(
            RichText::new(
                "Already have the jar? Launch RustCraft with --client-jar <path>, or place it at assets\\minecraft-client.jar \
                 next to RustCraft.exe. A Java installation in %APPDATA%\\.minecraft\\versions\\1.21.1 is detected automatically.",
            )
            .size(12.0)
            .color(COL_DIM),
        )
        .wrap(),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_progress(
    ui: &mut egui::Ui,
    tag: &str,
    heading: &str,
    status: &str,
    bytes: Option<(u64, u64)>,
    scroll: bool,
) {
    ui.label(RichText::new(tag).size(12.0).strong().color(COL_ORANGE));
    ui.add_space(2.0);
    ui.label(RichText::new(heading).size(30.0).strong().color(COL_TEXT));
    ui.add_space(10.0);
    ui.label(RichText::new(status).size(14.5).color(COL_TEXT));
    ui.add_space(10.0);
    let time = ui.input(|i| i.time) as f32;
    let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    ui.painter().rect_filled(bar_rect, CornerRadius::same(8), Color32::from_rgb(10, 12, 17));
    ui.painter().rect_stroke(bar_rect, CornerRadius::same(8), Stroke::new(1.0, COL_BORDER), StrokeKind::Inside);
    let inner = bar_rect.shrink(2.0);
    match bytes {
        Some((done, total)) if total > 0 => {
            let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
            if frac > 0.0005 {
                let w = (inner.width() * frac).max(6.0).min(inner.width());
                let fill = Rect::from_min_size(inner.min, Vec2::new(w, inner.height()));
                ui.painter().rect_filled(fill, CornerRadius::same(6), COL_ORANGE);
            }
        }
        _ => {
            // Indeterminate sliding segment while resolving or loading.
            if scroll {
                let seg = (inner.width() * 0.3).min(210.0);
                let t = (time * 0.75).fract();
                let x0 = inner.left() + (inner.width() + seg) * t - seg;
                let left = x0.max(inner.left());
                let right = (x0 + seg).min(inner.right());
                if right - left > 1.0 {
                    let seg_rect = Rect::from_min_max(Pos2::new(left, inner.top()), Pos2::new(right, inner.bottom()));
                    ui.painter().rect_filled(seg_rect, CornerRadius::same(6), Color32::from_rgb(255, 150, 80));
                }
            }
        }
    }
    ui.add_space(6.0);
    if let Some((done, total)) = bytes {
        ui.horizontal(|ui| {
            let txt = if total > 0 {
                format!("{:.1} MB / {:.1} MB", done as f64 / 1_048_576.0, total as f64 / 1_048_576.0)
            } else {
                format!("{:.1} MB", done as f64 / 1_048_576.0)
            };
            ui.label(RichText::new(txt).size(12.5).color(COL_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if total > 0 {
                    ui.label(
                        RichText::new(format!("{:.0}%", (done as f64 / total as f64 * 100.0).clamp(0.0, 100.0)))
                            .size(12.5)
                            .strong()
                            .color(COL_ORANGE),
                    );
                }
            });
        });
    } else {
        ui.label(RichText::new("This only takes a few seconds...").size(12.5).color(COL_MUTED));
    }
    ui.add_space(12.0);
    ui.add(
        egui::Label::new(
            RichText::new(
                "Downloaded straight from Mojang's public servers and verified with SHA-1. Leave this window open; \
                 this setup only runs once.",
            )
            .size(12.0)
            .color(COL_DIM),
        )
        .wrap(),
    );
}

/// Draws the full-window first-run setup screen and returns the action requested this frame.
pub fn draw_setup(ctx: &egui::Context, setup: &SetupState, _data_dir: &Path) -> SetupAction {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("setup_bg")));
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

    egui::Area::new(egui::Id::new("setup_brand"))
        .anchor(Align2::LEFT_TOP, Vec2::new(26.0, 20.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(5), COL_ORANGE);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "R", FontId::new(18.0, egui::FontFamily::Proportional), COL_BG);
                ui.add_space(2.0);
                ui.label(RichText::new("RUSTCRAFT").size(20.0).strong().color(COL_TEXT));
                ui.label(RichText::new("MINECRAFT JAVA CLIENT").size(11.0).strong().color(COL_DIM));
            });
        });
    egui::Area::new(egui::Id::new("setup_topright"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(-26.0, 22.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                pill(ui, "1.21.1  -  PROTOCOL 767", COL_LIME);
                pill(ui, &format!("v{}", env!("CARGO_PKG_VERSION")), COL_MUTED);
            });
        });

    let mut action = SetupAction::None;
    egui::Area::new(egui::Id::new("setup_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, 8.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(17, 20, 27, 244))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(26))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(640.0);
                    match &setup.phase {
                        SetupPhase::Welcome => draw_welcome(ui, setup, None, &mut action),
                        SetupPhase::Failed(err) => draw_welcome(ui, setup, Some(err), &mut action),
                        SetupPhase::Downloading { status, done, total } => {
                            draw_progress(ui, "DOWNLOADING", "Preparing Minecraft 1.21.1", status, Some((*done, *total)), true);
                        }
                        SetupPhase::Loading { status } => {
                            draw_progress(ui, "SETUP", "Finishing setup", status, None, true);
                        }
                    }
                });
        });

    egui::Area::new(egui::Id::new("setup_footer"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -16.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!(
                    "RustCraft {}  -  github.com/NASAModded/rustcraft  -  Mojang assets are downloaded, never bundled.",
                    env!("CARGO_PKG_VERSION")
                ))
                .size(11.5)
                .color(COL_DIM),
            );
        });

    if setup.is_busy() {
        ctx.request_repaint_after(Duration::from_millis(30));
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_jar_path_is_inside_data_dir() {
        let p = client_jar_path(Path::new("C:/data"));
        assert!(p.ends_with("assets/minecraft-client.jar") || p.ends_with("assets\\minecraft-client.jar"));
    }

    #[test]
    fn sha1_hex_of_abc() {
        let mut h = Sha1::new();
        h.update(b"abc");
        let d: [u8; 20] = h.finalize().into();
        assert_eq!(hex(&d), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn setup_state_starts_in_welcome_or_failed() {
        let s = SetupState::new(Path::new("C:/data"), None);
        assert_eq!(s.phase, SetupPhase::Welcome);
        assert!(!s.is_busy());
        let f = SetupState::new(Path::new("C:/data"), Some("boom".into()));
        assert_eq!(f.phase, SetupPhase::Failed("boom".into()));
    }
}
