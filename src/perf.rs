//! Settings, frame-time telemetry and the built-in adaptive optimizer.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Vanilla Minecraft username limit (characters, not bytes).
pub const MAX_USERNAME_LEN: usize = 16;

/// Normalises a username: drops control characters, trims surrounding whitespace and enforces the
/// 16-character limit. Used for the settings UI, `settings.json`, CLI/env overrides and connections.
pub fn sanitize_username(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
    cleaned.trim().chars().take(MAX_USERNAME_LEN).collect()
}

/// Enforces the username length limit without trimming (used while the user is still typing).
pub fn clamp_username(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_USERNAME_LEN).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OptimizerMode {
    Quality,
    Balanced,
    Performance,
}

impl OptimizerMode {
    pub fn label(self) -> &'static str {
        match self {
            OptimizerMode::Quality => "Quality",
            OptimizerMode::Balanced => "Balanced",
            OptimizerMode::Performance => "Performance",
        }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            OptimizerMode::Quality => "Native resolution, full render distance.",
            OptimizerMode::Balanced => "Dynamic resolution keeps frames smooth at 60+ FPS.",
            OptimizerMode::Performance => "Dynamic resolution + adaptive render distance.",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub username: String,
    pub base_render_distance: i32,
    pub fov: f32,
    pub mode: OptimizerMode,
    pub dynamic_resolution: bool,
    pub adaptive_render_distance: bool,
    pub vsync: bool,
    pub max_fps: u32,
    pub clouds: bool,
    /// Expensive volumetric/raymarched clouds (off by default for performance).
    pub hd_clouds: bool,
    /// Optional HDR pipeline: colored sky/block lighting, soft sun shadows, emissive bloom and
    /// filmic tonemapping.
    pub advanced_lighting: bool,
    pub fog: bool,
    pub water_effects: bool,
    pub smooth_lighting: bool,
    pub show_fps: bool,
    pub gui_scale: f32,
    pub target_fps: f32,
    pub view_bob: bool,
    /// Master volume for sound effects (0.0 - 1.0).
    pub sound_volume: f32,
    /// Volume for background music and music discs (0.0 - 1.0).
    pub music_volume: f32,
    /// Enabled client resource packs (folder/file names under `<data dir>/resourcepacks`), in
    /// application order (later entries override earlier ones).
    #[serde(default)]
    pub client_resource_packs: Vec<String>,
    /// Check GitHub Releases for a newer RustCraft build on startup.
    pub auto_update: bool,
    /// Rebindable keyboard controls (Settings -> Controls).
    pub keybindings: crate::keys::KeyBindings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            username: "RustCraft".into(),
            base_render_distance: 10,
            fov: 75.0,
            mode: OptimizerMode::Balanced,
            dynamic_resolution: true,
            adaptive_render_distance: false,
            vsync: true,
            max_fps: 0,
            clouds: true,
            hd_clouds: false,
            advanced_lighting: false,
            fog: true,
            water_effects: true,
            smooth_lighting: true,
            show_fps: true,
            gui_scale: 1.0,
            target_fps: 60.0,
            view_bob: true,
            sound_volume: 0.75,
            music_volume: 0.6,
            client_resource_packs: Vec::new(),
            auto_update: true,
            keybindings: crate::keys::KeyBindings::default(),
        }
    }
}

impl Settings {
    pub fn apply_mode(&mut self, mode: OptimizerMode) {
        self.mode = mode;
        match mode {
            OptimizerMode::Quality => {
                self.dynamic_resolution = false;
                self.adaptive_render_distance = false;
            }
            OptimizerMode::Balanced => {
                self.dynamic_resolution = true;
                self.adaptive_render_distance = false;
            }
            OptimizerMode::Performance => {
                self.dynamic_resolution = true;
                self.adaptive_render_distance = true;
            }
        }
    }
    pub fn min_scale(&self) -> f32 {
        match self.mode {
            OptimizerMode::Quality => 1.0,
            OptimizerMode::Balanced => 0.65,
            OptimizerMode::Performance => 0.5,
        }
    }
    pub fn max_scale(&self) -> f32 {
        match self.mode {
            OptimizerMode::Quality => 1.0,
            OptimizerMode::Balanced => 1.0,
            OptimizerMode::Performance => 0.9,
        }
    }
    /// Clamps stored values with hard limits (the 16-character username, valid keybindings).
    pub fn sanitize(&mut self) {
        self.username = sanitize_username(&self.username);
        self.keybindings.sanitize();
    }
}

#[derive(Debug, Clone)]
pub struct FrameSample {
    pub ms: f32,
}

pub struct PerfTracker {
    pub history: VecDeque<f32>, // frame times in ms, newest at back
    pub max_len: usize,
    /// Responsive FPS reading: frame rate over the last ~0.35 s, so the HUD counter reacts
    /// immediately to changes instead of lagging behind the long averaging window.
    pub fps: f32,
    /// Long-window average frame rate (used for diagnostics; adaptive logic uses `avg_ms`).
    pub avg_fps: f32,
    /// Average frame time over the same short window as `fps` (for the HUD pill).
    pub recent_ms: f32,
    pub avg_ms: f32,
    pub p99_ms: f32,
    pub worst_ms: f32,
    pub render_scale: f32,
    pub effective_render_distance: i32,
    pub target_ms: f32,
    slow_time: f32,
    fast_time: f32,
    cooldown: f32,
    rd_slow_time: f32,
    rd_fast_time: f32,
    pub optimizer_events: VecDeque<(f32, String)>, // (age s, message)
    sample_timer: f32,
    pub cpu_ms: f32,
    pub last_scale_change: f32,
    pub auto_scale_limited: bool,
    /// Running sum of `history` (kept incrementally so the average is O(1)).
    sum_ms: f64,
    /// Reusable sort buffer for the p99 percentile (no per-frame allocation).
    sorted: Vec<f32>,
}

impl PerfTracker {
    pub fn new(settings: &Settings) -> Self {
        let mut t = Self {
            history: VecDeque::with_capacity(240),
            max_len: 240,
            fps: 0.0,
            avg_fps: 0.0,
            recent_ms: 16.67,
            avg_ms: 16.67,
            p99_ms: 16.67,
            worst_ms: 16.67,
            render_scale: 1.0,
            effective_render_distance: settings.base_render_distance,
            target_ms: 1000.0 / settings.target_fps.max(30.0),
            slow_time: 0.0,
            fast_time: 0.0,
            cooldown: 0.0,
            rd_slow_time: 0.0,
            rd_fast_time: 0.0,
            optimizer_events: VecDeque::new(),
            sample_timer: 0.0,
            cpu_ms: 0.0,
            last_scale_change: 0.0,
            auto_scale_limited: false,
            sum_ms: 0.0,
            sorted: Vec::with_capacity(240),
        };
        t.sync_settings(settings);
        t
    }

    pub fn reset_stats(&mut self) {
        self.history.clear();
        self.sum_ms = 0.0;
    }

    pub fn sync_settings(&mut self, settings: &Settings) {
        self.target_ms = 1000.0 / settings.target_fps.max(30.0);
        if !settings.dynamic_resolution {
            self.render_scale = 1.0;
        } else {
            self.render_scale = self.render_scale.clamp(settings.min_scale(), settings.max_scale());
        }
        self.effective_render_distance = settings.base_render_distance;
        self.slow_time = 0.0;
        self.fast_time = 0.0;
        self.rd_slow_time = 0.0;
        self.rd_fast_time = 0.0;
    }

    fn log_event(&mut self, msg: String) {
        self.optimizer_events.push_front((0.0, msg));
        while self.optimizer_events.len() > 8 {
            self.optimizer_events.pop_back();
        }
    }

    /// Feed one frame's wall time (ms). Returns true if render scale or render distance changed.
    pub fn on_frame(&mut self, dt_ms: f32, settings: &mut Settings, paused: bool) -> bool {
        let dt = dt_ms.clamp(0.1, 500.0);
        self.history.push_back(dt);
        self.sum_ms += dt as f64;
        if self.history.len() > self.max_len {
            if let Some(old) = self.history.pop_front() {
                self.sum_ms -= old as f64;
            }
        }
        let n = self.history.len();
        if n > 0 {
            self.avg_ms = (self.sum_ms / n as f64) as f32;
            self.avg_fps = 1000.0 / self.avg_ms.max(0.001);
            // Responsive FPS: accumulate newest frames until the window spans ~0.35 s, so a
            // sudden slowdown speeds up the counter within a few frames instead of a full
            // 240-frame (multi-second) average.
            const FPS_WINDOW_MS: f32 = 350.0;
            let mut win_ms = 0.0f32;
            let mut win_frames = 0u32;
            for &dt_old in self.history.iter().rev() {
                win_ms += dt_old;
                win_frames += 1;
                if win_ms >= FPS_WINDOW_MS {
                    break;
                }
            }
            self.recent_ms = win_ms / win_frames.max(1) as f32;
            self.fps = if win_ms > 0.0 { win_frames as f32 * 1000.0 / win_ms } else { 0.0 };
            self.sorted.clear();
            self.sorted.extend(self.history.iter().copied());
            self.sorted.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let idx = ((self.sorted.len() as f32 - 1.0) * 0.99).round() as usize;
            self.p99_ms = self.sorted[idx.min(self.sorted.len() - 1)];
            self.worst_ms = *self.sorted.last().unwrap_or(&dt);
        }
        for (age, _) in self.optimizer_events.iter_mut() {
            *age += dt / 1000.0;
        }
        self.optimizer_events.retain(|(age, _)| *age < 45.0);

        let dt_s = dt / 1000.0;
        self.cooldown = (self.cooldown - dt_s).max(0.0);
        self.sample_timer += dt_s;
        if paused {
            return false;
        }
        // Ignore the very first frames / obvious loading hitches when adapting.
        if n < 20 {
            return false;
        }
        let mut changed = false;
        let avg = self.avg_ms;
        let target = self.target_ms;

        if settings.dynamic_resolution {
            if avg > target * 1.07 {
                self.slow_time += dt_s;
                self.fast_time = 0.0;
            } else if avg < target * 0.80 {
                self.fast_time += dt_s;
                self.slow_time = 0.0;
            } else {
                self.slow_time = (self.slow_time - dt_s * 0.5).max(0.0);
                self.fast_time = (self.fast_time - dt_s * 0.5).max(0.0);
            }
            if self.slow_time > 0.55 && self.cooldown <= 0.0 {
                self.slow_time = 0.0;
                let new_scale = (self.render_scale - 0.05).max(settings.min_scale());
                if new_scale < self.render_scale - 0.001 {
                    self.render_scale = new_scale;
                    self.cooldown = 0.45;
                    self.last_scale_change = 1.0;
                    self.auto_scale_limited = self.render_scale <= settings.min_scale() + 0.001;
                    self.log_event(format!("Resolution scale lowered to {:.2}x to hold {:.0} FPS", self.render_scale, settings.target_fps));
                    changed = true;
                }
            } else if self.fast_time > 2.2 && self.cooldown <= 0.0 {
                self.fast_time = 0.0;
                let new_scale = (self.render_scale + 0.05).min(settings.max_scale());
                if new_scale > self.render_scale + 0.001 {
                    self.render_scale = new_scale;
                    self.cooldown = 0.8;
                    self.last_scale_change = 1.0;
                    self.auto_scale_limited = false;
                    self.log_event(format!("Resolution scale raised to {:.2}x (GPU headroom)", self.render_scale));
                    changed = true;
                }
            }
        }

        if settings.adaptive_render_distance {
            if avg > target * 1.18 {
                self.rd_slow_time += dt_s;
                self.rd_fast_time = 0.0;
            } else if avg < target * 0.72 {
                self.rd_fast_time += dt_s;
                self.rd_slow_time = 0.0;
            } else {
                self.rd_slow_time = (self.rd_slow_time - dt_s * 0.4).max(0.0);
                self.rd_fast_time = (self.rd_fast_time - dt_s * 0.4).max(0.0);
            }
            let min_rd = 3.max(settings.base_render_distance - 5);
            if self.rd_slow_time > 2.5 && self.effective_render_distance > min_rd {
                self.rd_slow_time = 0.0;
                self.effective_render_distance -= 1;
                self.log_event(format!("Render distance reduced to {} chunks (adaptive)", self.effective_render_distance));
                changed = true;
            } else if self.rd_fast_time > 6.0 && self.effective_render_distance < settings.base_render_distance {
                self.rd_fast_time = 0.0;
                self.effective_render_distance += 1;
                self.log_event(format!("Render distance restored to {} chunks", self.effective_render_distance));
                changed = true;
            }
        } else if self.effective_render_distance != settings.base_render_distance {
            self.effective_render_distance = settings.base_render_distance;
            changed = true;
        }

        if changed {
            self.sample_timer = 0.0;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_is_limited_to_16_characters() {
        assert_eq!(sanitize_username("  RustCraft  "), "RustCraft");
        assert_eq!(sanitize_username("abcdefghijklmnopqrstuvwxyz"), "abcdefghijklmnop");
        assert_eq!(sanitize_username("abcdefghijklmnopq").chars().count(), 16);
        // 16 multi-byte characters are allowed; the limit counts characters, not bytes.
        let wide = "あいうえおかきくけこさしすせそた";
        let out = sanitize_username(&format!("{wide}ちつ"));
        assert_eq!(out.chars().count(), 16);
        assert!(out.starts_with("あいう"));
        // Control characters (pasted newlines/tabs) are stripped.
        assert_eq!(sanitize_username("Bob\n\tSmith"), "BobSmith");
        assert_eq!(clamp_username("12345678901234567890"), "1234567890123456");
    }

    #[test]
    fn settings_sanitize_clamps_username() {
        let mut s = Settings::default();
        s.username = "  averyveryverylongusername  ".into();
        s.sanitize();
        assert_eq!(s.username, "averyveryverylon");
        assert_eq!(s.username.chars().count(), 16);
    }

    #[test]
    fn fps_reading_is_responsive_while_long_average_stays_smooth() {
        let mut s = Settings::default();
        s.dynamic_resolution = false;
        s.adaptive_render_distance = false;
        let mut t = PerfTracker::new(&s);
        // Two seconds at 60 fps.
        for _ in 0..120 {
            t.on_frame(1000.0 / 60.0, &mut s, true);
        }
        assert!((t.fps - 60.0).abs() < 1.0, "steady fps {}", t.fps);
        assert!((t.avg_fps - 60.0).abs() < 1.0, "steady avg fps {}", t.avg_fps);
        // Drop to 20 fps for 0.6 s: the HUD reading must already be ~20 fps while the
        // long-window average is still catching up (it behaves like an average, not a speedometer).
        for _ in 0..12 {
            t.on_frame(50.0, &mut s, true);
        }
        assert!((t.fps - 20.0).abs() < 3.0, "fps should react right away, got {}", t.fps);
        assert!(t.avg_fps > 35.0, "long average should still lag, got {}", t.avg_fps);
        assert!((t.recent_ms - 50.0).abs() < 6.0, "recent ms {}", t.recent_ms);
        // A single slow frame moves the reading noticeably right away.
        let mut t2 = PerfTracker::new(&s);
        for _ in 0..120 {
            t2.on_frame(1000.0 / 60.0, &mut s, true);
        }
        let before = t2.fps;
        t2.on_frame(150.0, &mut s, true);
        assert!(t2.fps < before * 0.8, "one long frame should register immediately: {} -> {}", before, t2.fps);
    }
}
