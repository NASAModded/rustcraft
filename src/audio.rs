//! Sound-effect engine.
//!
//! Vanilla sound definitions and OGG clips are not shipped in the client jar; they live in the
//! public 1.21.1 asset index / CDN. They are resolved on demand: first `sounds.json` is fetched and
//! cached, then each played event picks a weighted sound file, downloads it (cached under the
//! user's data directory), is decoded with pure-Rust Vorbis (`lewton`) and mixed by `cpal` on a
//! dedicated audio thread.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
struct SoundDef {
    name: String,
    volume: f32,
    pitch: f32,
    weight: f32,
    is_event: bool,
}

#[derive(Clone, Default)]
struct SoundEventDef {
    sounds: Vec<SoundDef>,
}

struct PlayRequest {
    event: String,
    volume: f32,
    pitch: f32,
}

struct MixCmd {
    samples: Arc<Vec<f32>>,
    volume: f32,
    pitch: f32,
}

struct ActiveSound {
    samples: Arc<Vec<f32>>,
    pos: usize,
    /// Fractional position inside the current source frame (0..1).
    frac: f32,
    /// Source frames advanced per output frame (playback pitch).
    step: f32,
    volume: f32,
    done: bool,
}

#[derive(Default)]
struct Mixer {
    active: Vec<ActiveSound>,
}

impl Mixer {
    fn render(&mut self, out: &mut [f32], rx: &Receiver<MixCmd>) {
        while let Ok(cmd) = rx.try_recv() {
            if self.active.len() < 24 && !cmd.samples.is_empty() {
                self.active.push(ActiveSound {
                    samples: cmd.samples,
                    pos: 0,
                    frac: 0.0,
                    step: cmd.pitch.clamp(0.5, 2.0),
                    volume: cmd.volume,
                    done: false,
                });
            }
        }
        out.fill(0.0);
        for a in self.active.iter_mut() {
            let n = a.samples.len();
            let mut i = 0usize;
            while i < out.len() {
                if a.pos + 1 >= n {
                    a.done = true;
                    break;
                }
                let s0 = a.samples[a.pos];
                let s1 = a.samples[a.pos + 1];
                out[i] += (s0 + (s1 - s0) * a.frac) * a.volume;
                a.frac += a.step;
                while a.frac >= 1.0 {
                    a.frac -= 1.0;
                    a.pos += 1;
                }
                i += 1;
            }
        }
        self.active.retain(|a| !a.done);
        for v in out.iter_mut() {
            *v = (*v * 0.9).clamp(-1.0, 1.0);
        }
    }
}

pub struct AudioEngine {
    tx: Option<Sender<PlayRequest>>,
    pub master: f32,
    pub available: bool,
}

impl AudioEngine {
    /// Starts the audio threads. Safe on headless machines: with no output device audio stays
    /// disabled and `play` becomes a no-op.
    pub fn new(data_dir: PathBuf) -> Self {
        let (req_tx, req_rx) = channel::<PlayRequest>();
        let (mix_tx, mix_rx) = channel::<MixCmd>();
        let mixer = Arc::new(Mutex::new(Mixer::default()));
        let (rate_tx, rate_rx) = channel::<u32>();

        // Mixer thread: owns the cpal output stream and drains decoded sounds from `mix_rx`.
        let mixer_for_thread = mixer.clone();
        let mixer_started = std::thread::Builder::new()
            .name("rustcraft-audio-out".into())
            .spawn(move || {
                let Some(rate) = start_output_stream(mixer_for_thread, mix_rx) else {
                    return;
                };
                let _ = rate_tx.send(rate);
                // The stream lives for the process lifetime; park the thread so it is never dropped.
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            })
            .is_ok();
        let target_rate = if mixer_started {
            rate_rx.recv_timeout(Duration::from_secs(3)).ok()
        } else {
            None
        };
        let Some(target_rate) = target_rate else {
            log::warn!("audio: no output device available, sound disabled");
            return Self { tx: None, master: 1.0, available: false };
        };

        // Loader thread: resolves events, downloads + decodes OGG files, feeds the mixer.
        let cache_dir = data_dir.join("audio");
        std::thread::Builder::new()
            .name("rustcraft-audio-load".into())
            .spawn(move || {
                loader_loop(req_rx, mix_tx, cache_dir, target_rate);
            })
            .ok();
        log::info!("audio: output stream ready at {target_rate} Hz");
        Self { tx: Some(req_tx), master: 1.0, available: true }
    }

    pub fn play(&self, event: &str, volume: f32, pitch: f32) {
        if !self.available {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(PlayRequest {
                event: event.to_string(),
                volume: (volume * self.master).clamp(0.0, 4.0),
                pitch,
            });
        }
    }
}

fn start_output_stream(mixer: Arc<Mutex<Mixer>>, rx: Receiver<MixCmd>) -> Option<u32> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let rate = supported.sample_rate();
    let config: cpal::StreamConfig = supported.config();
    let channels = config.channels as usize;
    let rx = Arc::new(Mutex::new(rx));
    let build = |format: cpal::SampleFormat| -> Result<cpal::Stream, cpal::Error> {
        macro_rules! run {
            ($t:ty) => {{
                let mixer = mixer.clone();
                let rx = rx.clone();
                let mut scratch: Vec<f32> = Vec::new();
                device.build_output_stream(
                    config.clone(),
                    move |data: &mut [$t], _: &cpal::OutputCallbackInfo| {
                        let frames = data.len() / channels.max(1);
                        if scratch.len() != frames {
                            scratch.resize(frames, 0.0);
                        }
                        if let (Ok(mut m), Ok(rx)) = (mixer.lock(), rx.lock()) {
                            m.render(&mut scratch, &rx);
                        } else {
                            scratch.fill(0.0);
                        }
                        for (i, frame) in data.chunks_mut(channels.max(1)).enumerate() {
                            let v = scratch.get(i).copied().unwrap_or(0.0);
                            let s = <$t as cpal::Sample>::from_sample(v);
                            for out in frame.iter_mut() {
                                *out = s;
                            }
                        }
                    },
                    |err| log::warn!("audio stream error: {err}"),
                    None,
                )
            }};
        }
        match format {
            cpal::SampleFormat::F32 => run!(f32),
            cpal::SampleFormat::I16 => run!(i16),
            cpal::SampleFormat::U16 => run!(u16),
            other => {
                log::warn!("audio: unsupported output sample format {other:?}, trying F32");
                run!(f32)
            }
        }
    };
    let stream = build(supported.sample_format()).ok()?;
    stream.play().ok()?;
    std::mem::forget(stream);
    Some(rate)
}

fn parse_sounds_json(bytes: &[u8]) -> HashMap<String, SoundEventDef> {
    let mut out: HashMap<String, SoundEventDef> = HashMap::new();
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return out;
    };
    let Some(obj) = root.as_object() else { return out };
    for (key, ev) in obj {
        let Some(sounds) = ev.get("sounds").and_then(|s| s.as_array()) else { continue };
        let mut def = SoundEventDef::default();
        for s in sounds {
            match s {
                serde_json::Value::String(name) => def.sounds.push(SoundDef {
                    name: name.clone(),
                    volume: 1.0,
                    pitch: 1.0,
                    weight: 1.0,
                    is_event: false,
                }),
                serde_json::Value::Object(o) => {
                    let name = o.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if name.is_empty() {
                        continue;
                    }
                    def.sounds.push(SoundDef {
                        volume: o.get("volume").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        pitch: o.get("pitch").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        weight: o.get("weight").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                        is_event: o.get("type").and_then(|v| v.as_str()) == Some("event"),
                        name,
                    });
                }
                _ => {}
            }
        }
        out.insert(key.clone(), def);
    }
    out
}

fn rand_u64() -> u64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let mut x = t ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Resolves an event name to a concrete sound file, following `type: event` redirects.
fn resolve_event(
    events: &HashMap<String, SoundEventDef>,
    event: &str,
    depth: usize,
    mult_volume: f32,
    mult_pitch: f32,
) -> Option<(String, f32, f32)> {
    if depth > 6 {
        return None;
    }
    let def = events.get(event)?;
    if def.sounds.is_empty() {
        return None;
    }
    let total: f32 = def.sounds.iter().map(|s| s.weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut pick = (rand_u64() % 10_000) as f32 / 10_000.0 * total;
    let mut chosen = def.sounds.last().unwrap();
    for s in &def.sounds {
        pick -= s.weight.max(0.0);
        if pick <= 0.0 {
            chosen = s;
            break;
        }
    }
    let volume = mult_volume * chosen.volume;
    let pitch = mult_pitch * chosen.pitch;
    if chosen.is_event {
        resolve_event(events, &chosen.name, depth + 1, volume, pitch)
    } else {
        Some((chosen.name.clone(), volume, pitch))
    }
}

fn loader_loop(rx: Receiver<PlayRequest>, tx: Sender<MixCmd>, cache_dir: PathBuf, target_rate: u32) {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    let mut index: Option<HashMap<String, String>> = None;
    let mut events: Option<HashMap<String, SoundEventDef>> = None;
    let mut init_failed = false;
    let mut decoded: HashMap<String, Arc<Vec<f32>>> = HashMap::new();
    while let Ok(req) = rx.recv() {
        if events.is_none() && !init_failed {
            index = load_asset_index(&agent, &cache_dir);
            events = index.as_ref().and_then(|idx| load_sounds_json(&agent, idx, &cache_dir));
            if let Some(ev) = &events {
                log::info!("audio: loaded {} sound events from the 1.21.1 asset index", ev.len());
            } else {
                init_failed = true;
                log::warn!(
                    "audio: vanilla sound files are unavailable from Mojang's asset CDN; using synthesized fallback effects"
                );
            }
        }
        if events.is_none() {
            // Offline / CDN-unavailable fallback: synthesize a short effect derived from the event name.
            if let Some(samples) = synth_event(&req.event, target_rate) {
                let _ = tx.send(MixCmd { samples: Arc::new(samples), volume: req.volume, pitch: req.pitch });
            }
            continue;
        }
        let (Some(idx), Some(ev)) = (&index, &events) else { continue };
        let Some((file, def_volume, def_pitch)) = resolve_event(ev, &req.event, 0, 1.0, 1.0) else {
            log::debug!("audio: unknown sound event '{}'", req.event);
            continue;
        };
        let volume = req.volume * def_volume;
        let pitch = req.pitch * def_pitch;
        if volume <= 0.001 {
            continue;
        }
        if let Some(samples) = decoded.get(&file) {
            let _ = tx.send(MixCmd { samples: samples.clone(), volume, pitch });
            continue;
        }
        let Some(samples) = load_sound(&agent, idx, &cache_dir, &file, target_rate) else {
            log::debug!("audio: failed to fetch/decode sound file '{file}'");
            continue;
        };
        log::debug!("audio: decoded {file} -> {} samples ({:.2}s)", samples.len(), samples.len() as f32 / target_rate as f32);
        let samples = Arc::new(samples);
        if decoded.len() > 64 {
            decoded.clear();
        }
        decoded.insert(file, samples.clone());
        let _ = tx.send(MixCmd { samples, volume, pitch });
    }
}

fn load_sounds_json(agent: &ureq::Agent, index: &HashMap<String, String>, cache_dir: &PathBuf) -> Option<HashMap<String, SoundEventDef>> {
    let hash = index.get("minecraft/sounds.json")?;
    let bytes = fetch_object(agent, cache_dir, hash)?;
    let map = parse_sounds_json(&bytes);
    if map.is_empty() {
        None
    } else {
        Some(map)
    }
}

fn fetch_object(agent: &ureq::Agent, cache_dir: &PathBuf, hash: &str) -> Option<Vec<u8>> {
    if hash.len() < 3 {
        return None;
    }
    let (a, b) = hash.split_at(2);
    let obj_path = cache_dir.join("objects").join(a).join(b);
    if let Ok(bytes) = std::fs::read(&obj_path) {
        return Some(bytes);
    }
    let url = format!("https://resources.download.minecraft.net/{a}/{b}");
    let resp = agent.get(&url).call().ok()?;
    if resp.status().as_u16() >= 400 {
        return None;
    }
    let bytes = resp.into_body().read_to_vec().ok()?;
    if let Some(dir) = obj_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&obj_path, &bytes);
    Some(bytes)
}

fn load_asset_index(agent: &ureq::Agent, cache_dir: &PathBuf) -> Option<HashMap<String, String>> {
    let cache_file = cache_dir.join("asset_index_1.21.1.json");
    if let Ok(text) = std::fs::read_to_string(&cache_file) {
        if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&text) {
            if !map.is_empty() {
                return Some(map);
            }
        }
    }
    // Version manifest -> 1.21.1 version json -> asset index url.
    let manifest: serde_json::Value = agent
        .get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
        .call()
        .ok()?
        .into_body()
        .read_json()
        .ok()?;
    let version_url = manifest
        .get("versions")?
        .as_array()?
        .iter()
        .find(|v| v.get("id").and_then(|i| i.as_str()) == Some("1.21.1"))?
        .get("url")?
        .as_str()?
        .to_string();
    let version: serde_json::Value = agent.get(&version_url).call().ok()?.into_body().read_json().ok()?;
    let index_url = version.get("assetIndex")?.get("url")?.as_str()?.to_string();
    let index_json: serde_json::Value = agent.get(&index_url).call().ok()?.into_body().read_json().ok()?;
    let mut map = HashMap::new();
    if let Some(objects) = index_json.get("objects").and_then(|o| o.as_object()) {
        for (name, obj) in objects {
            if name == "minecraft/sounds.json" || (name.starts_with("minecraft/sounds/") && name.ends_with(".ogg")) {
                if let Some(hash) = obj.get("hash").and_then(|h| h.as_str()) {
                    map.insert(name.clone(), hash.to_string());
                }
            }
        }
    }
    if map.is_empty() {
        return None;
    }
    let _ = std::fs::create_dir_all(cache_dir);
    if let Ok(text) = serde_json::to_string(&map) {
        let _ = std::fs::write(&cache_file, text);
    }
    Some(map)
}

fn load_sound(
    agent: &ureq::Agent,
    index: &HashMap<String, String>,
    cache_dir: &PathBuf,
    file: &str,
    target_rate: u32,
) -> Option<Vec<f32>> {
    let key = format!("minecraft/sounds/{file}.ogg");
    let hash = index.get(&key)?;
    let ogg_bytes = fetch_object(agent, cache_dir, hash)?;
    decode_ogg(&ogg_bytes, target_rate)
}

fn name_hash(s: &str) -> u32 {
    // FNV-1a
    let mut h: u32 = 0x811c9dc5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0191);
    }
    h
}

/// Tiny procedural sound-effect synthesizer used only when the vanilla sound files cannot be
/// fetched (offline use or an unavailable CDN). Deterministic per event name.
fn synth_event(event: &str, rate: u32) -> Option<Vec<f32>> {
    let e = event.to_ascii_lowercase();
    if e.is_empty() {
        return None;
    }
    let h = name_hash(&e);
    let mut rng = h | 1;
    let mut noise = move || -> f32 {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    let jitter = ((h >> 8) & 0xff) as f32 / 255.0; // 0..1
    let mut out: Vec<f32> = Vec::new();
    let has = |words: &[&str]| words.iter().any(|w| e.contains(w));

    if has(&["explode", "explosion", "thunder", "lightning", "tnt"]) {
        // Low rumbling burst with a bright transient.
        let dur = 0.9 + jitter * 0.4;
        let n = (rate as f32 * dur) as usize;
        let mut lp = 0.0f32;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (-t * 3.2).exp();
            let w = noise();
            lp += (w - lp) * 0.045;
            let body = (t * 48.0 * std::f32::consts::TAU).sin() * (-t * 5.0).exp() * 0.6;
            out.push((lp * 2.2 * env + body + w * (-t * 60.0).exp() * 0.5) * 0.7);
        }
    } else if has(&["levelup", "level_up", "totem", "orb", "experience", "enchant", "bell", "portal"]) {
        // Rising bell-like arpeggio.
        let base = 520.0 + jitter * 160.0;
        let notes = [1.0f32, 1.25, 1.5, 2.0];
        let note_len = 0.09f32;
        let n = (rate as f32 * note_len * notes.len() as f32 * 2.0) as usize;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let idx = ((t / note_len) as usize).min(notes.len() - 1);
            let lt = t - idx as f32 * note_len;
            let f = base * notes[idx];
            let env = (-lt * 7.0).exp() * (0.4 + 0.6 * (1.0 - (t * 1.2).min(1.0)));
            let s = (lt * f * std::f32::consts::TAU).sin() + 0.35 * (lt * f * 2.0 * std::f32::consts::TAU).sin();
            out.push(s * env * 0.42);
        }
    } else if has(&["click", "ui.", "button", "lever", "button", "tick", "note"]) {
        // Short crisp click / blip.
        let f = 900.0 + jitter * 900.0;
        let dur = 0.045;
        let n = (rate as f32 * dur) as usize;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (-t * 70.0).exp();
            out.push(((t * f * std::f32::consts::TAU).sin() * 0.7 + noise() * 0.15) * env * 0.8);
        }
    } else if has(&["hurt", "death", "attack", "hit", "strong", "crit"]) {
        // Buzzy low thump.
        let dur = 0.16;
        let n = (rate as f32 * dur) as usize;
        let f0 = 150.0 + jitter * 60.0;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let f = f0 * (1.0 - t * 2.2).max(0.45);
            let saw = ((t * f).fract() * 2.0 - 1.0) * 0.6;
            let env = (-t * 16.0).exp();
            out.push((saw + noise() * 0.25) * env * 0.8);
        }
    } else if has(&["place", "fall", "land", "step", "footstep", "gravel", "sand", "grass", "cloth"]) {
        // Soft thump (steps) or placing thud.
        let soft = has(&["step", "footstep", "cloth"]);
        let dur = if soft { 0.09 } else { 0.16 };
        let n = (rate as f32 * dur) as usize;
        let f0 = if soft { 130.0 + jitter * 70.0 } else { 170.0 + jitter * 50.0 };
        let mut lp = 0.0f32;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (-t * (if soft { 42.0 } else { 24.0 })).exp();
            lp += (noise() - lp) * 0.25;
            let thump = (t * f0 * std::f32::consts::TAU).sin() * (-t * 30.0).exp();
            out.push((thump * 0.8 + lp * 0.5) * env * if soft { 0.5 } else { 0.85 });
        }
    } else if has(&["splash", "swim", "water", "bubble", "fish", "boat"]) {
        let dur = 0.35;
        let n = (rate as f32 * dur) as usize;
        let mut lp = 0.0f32;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (t / dur * std::f32::consts::PI).sin();
            lp += (noise() - lp) * (0.08 + 0.25 * (t * 9.0).sin().abs());
            out.push(lp * env * 1.1);
        }
    } else if has(&["shoot", "bow", "arrow", "sweep", "whoosh", "wind"]) {
        // Rising noise swoosh.
        let dur = 0.2;
        let n = (rate as f32 * dur) as usize;
        let mut lp = 0.0f32;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (t / dur * std::f32::consts::PI).sin();
            lp += (noise() - lp) * (0.05 + 0.3 * (t / dur));
            out.push(lp * env * 1.2);
        }
    } else if has(&["break", "dig", "hit", "mine", "crack"]) {
        // Crunchy noise burst with a small pitch thud.
        let dur = 0.2;
        let n = (rate as f32 * dur) as usize;
        let mut lp = 0.0f32;
        let f0 = 110.0 + jitter * 80.0;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (-t * 22.0).exp();
            let w = noise();
            lp += (w - lp) * 0.35;
            let thud = (t * f0 * std::f32::consts::TAU).sin() * (-t * 34.0).exp();
            out.push(((w - lp) * 0.65 + lp * 0.5 + thud * 0.55) * env * 0.9);
        }
    } else if has(&["eat", "drink", "burp", "swallow"]) {
        // Two short noise nibbles.
        let dur = 0.3;
        let n = (rate as f32 * dur) as usize;
        let mut lp = 0.0f32;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let gate = if (t * 14.0 * std::f32::consts::TAU).sin() > 0.0 { 1.0 } else { 0.0 };
            let env = (-t * 6.0).exp() * gate;
            lp += (noise() - lp) * 0.35;
            out.push((lp * 0.9 + (t * 180.0 * std::f32::consts::TAU).sin() * 0.2) * env);
        }
    } else {
        // Generic soft blip.
        let f = 320.0 + jitter * 360.0;
        let dur = 0.09;
        let n = (rate as f32 * dur) as usize;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let env = (-t * 34.0).exp();
            out.push((t * f * std::f32::consts::TAU).sin() * env * 0.6);
        }
    }
    // Normalize peaks a little so events are audible but not clipping.
    let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    if peak > 0.001 {
        let gain = (0.8 / peak).min(1.6);
        for v in out.iter_mut() {
            *v *= gain;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synth_events_produce_audio() {
        for ev in ["block.stone.break", "block.stone.place", "ui.button.click", "entity.player.hurt", "entity.player.levelup", "mystery.event"] {
            let s = synth_event(ev, 48000).expect("synth");
            assert!(s.len() > 500, "{ev} too short");
            let peak = s.iter().fold(0.0f32, |a, b| a.max(b.abs()));
            assert!(peak > 0.05 && peak <= 1.0, "{ev} peak {peak}");
        }
    }

    #[test]
    fn probe_sounds_json_parse() {
        let json = br#"{
            "block.stone.break": { "category": "block", "sounds": [
                { "name": "block/stone/break1", "volume": 0.8, "pitch": 0.9, "weight": 3 },
                "block/stone/break2"
            ]},
            "entity.player.hurt": { "sounds": [ { "name": "block.stone.break", "type": "event" } ] }
        }"#;
        let map = parse_sounds_json(json);
        assert_eq!(map.len(), 2);
        assert_eq!(map["block.stone.break"].sounds.len(), 2);
        assert!(map["entity.player.hurt"].sounds[0].is_event);
    }

    #[test]
    fn decode_probe_ogg() {
        // Optional local probe file (not shipped); skipped when absent.
        let Ok(data) = std::fs::read(".cache/probe8d88.bin") else { return; };
        let pcm = decode_ogg(&data, 48000).expect("decode ogg");
        assert!(pcm.len() > 24000, "decoded {} samples", pcm.len());
        let peak = pcm.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak > 0.01, "peak {peak}");
        let (tx, rx) = channel();
        tx.send(MixCmd { samples: Arc::new(pcm), volume: 0.5, pitch: 1.0 }).unwrap();
        let mut m = Mixer::default();
        let mut out = vec![0.0f32; 1024];
        m.render(&mut out, &rx);
        assert!(out.iter().any(|v| v.abs() > 0.001), "mixer produced silence");
    }
}

/// Decodes an OGG Vorbis buffer to mono f32 samples resampled to `target_rate`.
fn decode_ogg(data: &[u8], target_rate: u32) -> Option<Vec<f32>> {
    let mut reader = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(data)).ok()?;
    let channels = reader.ident_hdr.audio_channels.max(1) as usize;
    let rate = reader.ident_hdr.audio_sample_rate.max(1);
    let mut mono: Vec<f32> = Vec::new();
    while let Ok(Some(packet)) = reader.read_dec_packet_itl() {
        let frames = packet.len() / channels;
        mono.reserve(frames);
        for f in 0..frames {
            let mut acc = 0.0f32;
            for c in 0..channels {
                acc += packet[f * channels + c] as f32 / 32768.0;
            }
            mono.push(acc / channels as f32);
        }
        if mono.len() > rate as usize * 30 {
            break; // safety cap: 30 s per effect
        }
    }
    if mono.is_empty() {
        return None;
    }
    if rate == target_rate {
        return Some(mono);
    }
    let out_len = ((mono.len() as u64 * target_rate as u64) / rate as u64).max(1) as usize;
    let mut out = Vec::with_capacity(out_len);
    let step = rate as f64 / target_rate as f64;
    for i in 0..out_len {
        let src = (i as f64 * step) as usize;
        out.push(mono.get(src).copied().unwrap_or(0.0));
    }
    Some(out)
}
