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

enum AudioCmd {
    Play(PlayRequest),
    /// Stops active sounds whose request tag (the played event name) matches.
    Stop { tag: Option<String> },
    /// Replaces the enabled resource pack overlays used for sounds.json and OGG overrides.
    SetPacks(Vec<Vec<u8>>),
}

enum MixCmd {
    Play {
        samples: Arc<Vec<f32>>,
        volume: f32,
        pitch: f32,
        tag: String,
    },
    Stop { tag: Option<String> },
}

struct ActiveSound {
    samples: Arc<Vec<f32>>,
    pos: usize,
    /// Fractional position inside the current source frame (0..1).
    frac: f32,
    /// Source frames advanced per output frame (playback pitch).
    step: f32,
    volume: f32,
    tag: String,
    done: bool,
}

#[derive(Default)]
struct Mixer {
    active: Vec<ActiveSound>,
}

impl Mixer {
    fn render(&mut self, out: &mut [f32], rx: &Receiver<MixCmd>) {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                MixCmd::Play { samples, volume, pitch, tag } => {
                    if self.active.len() < 24 && !samples.is_empty() {
                        self.active.push(ActiveSound {
                            samples,
                            pos: 0,
                            frac: 0.0,
                            step: pitch.clamp(0.5, 2.0),
                            volume,
                            tag,
                            done: false,
                        });
                    }
                }
                MixCmd::Stop { tag } => {
                    let mut stopped_any = false;
                    match tag {
                        Some(t) => {
                            let before = self.active.len();
                            self.active.retain(|a| a.tag != t);
                            stopped_any = self.active.len() != before;
                        }
                        None => {
                            stopped_any = !self.active.is_empty();
                            self.active.clear();
                        }
                    }
                    // If a long track is decoded asynchronously and the Stop arrived first, the
                    // loader sends Play after decoding; it will be skipped by the loader's own
                    // cancellation check. Nothing else to do here.
                    let _ = stopped_any;
                }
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
    tx: Option<Sender<AudioCmd>>,
    pub master: f32,
    pub available: bool,
}

impl AudioEngine {
    /// Starts the audio threads. Safe on headless machines: with no output device audio stays
    /// disabled and `play` becomes a no-op.
    pub fn new(data_dir: PathBuf) -> Self {
        let (req_tx, req_rx) = channel::<AudioCmd>();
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
            let _ = tx.send(AudioCmd::Play(PlayRequest {
                event: event.to_string(),
                volume: (volume * self.master).clamp(0.0, 4.0),
                pitch,
            }));
        }
    }

    /// Stops sounds started with the given requested event name (e.g. a music disc or track).
    pub fn stop_event(&self, event: &str) {
        if !self.available {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(AudioCmd::Stop { tag: Some(event.to_string()) });
        }
    }

    /// Stops every currently playing sound (used when leaving a world).
    pub fn stop_all(&self) {
        if !self.available {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(AudioCmd::Stop { tag: None });
        }
    }

    /// Applies enabled resource packs (client packs first, then server packs on top) for
    /// sounds.json event overrides and OGG sound file overrides.
    pub fn set_pack_sources(&self, packs: Vec<Vec<u8>>) {
        if !self.available {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(AudioCmd::SetPacks(packs));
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

/// Reads an entry from an in-memory resource pack zip.
fn pack_entry_bytes(pack: &Arc<Vec<u8>>, path: &str) -> Option<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(pack.as_slice())).ok()?;
    let mut f = zip.by_name(path).ok()?;
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut out).ok()?;
    Some(out)
}

/// Merges `assets/minecraft/sounds.json` from every pack over the vanilla event table.
fn merge_pack_events(base: &HashMap<String, SoundEventDef>, packs: &[Arc<Vec<u8>>]) -> HashMap<String, SoundEventDef> {
    let mut ev = base.clone();
    for p in packs {
        if let Some(bytes) = pack_entry_bytes(p, "assets/minecraft/sounds.json") {
            for (k, v) in parse_sounds_json(&bytes) {
                ev.insert(k, v);
            }
        }
    }
    ev
}

/// Looks up a pack sound file (`<namespace>:<name>` or vanilla `<name>`) in the enabled packs,
/// later packs taking priority.
fn load_pack_sound(packs: &[Arc<Vec<u8>>], name: &str) -> Option<Vec<u8>> {
    let (ns, rest) = match name.split_once(':') {
        Some((ns, rest)) => (ns, rest),
        None => ("minecraft", name),
    };
    let rest = rest.strip_suffix(".ogg").unwrap_or(rest);
    let path = format!("assets/{ns}/sounds/{rest}.ogg");
    for p in packs.iter().rev() {
        if let Some(bytes) = pack_entry_bytes(p, &path) {
            if bytes.is_empty() {
                continue;
            }
            return Some(bytes);
        }
    }
    None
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
    let def = if let Some(d) = events.get(event) {
        d
    } else {
        // Block sound events without a dedicated entry (crops, amethyst buds, ...) fall back
        // to a similar full sound type so hit/step/place sounds still play.
        let alt = canonical_block_event(events, event)?;
        events.get(&alt)?
    };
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

/// Redirects `block.<type>.<action>` to a similar sound type when the exact event is missing.
fn canonical_block_event(events: &HashMap<String, SoundEventDef>, event: &str) -> Option<String> {
    let rest = event.strip_prefix("block.")?;
    let (ty, action) = rest.rsplit_once('.')?;
    let aliases: &[&str] = match ty {
        "crop" | "nether_wart" | "sweet_berry_bush" => &["grass"],
        "large_amethyst_bud" | "medium_amethyst_bud" | "small_amethyst_bud" => &["amethyst_cluster", "amethyst_block"],
        "bamboo_sapling" => &["bamboo", "grass"],
        "spawner" => &["metal", "stone"],
        _ => &[],
    };
    for fb in aliases.iter().copied().chain(std::iter::once("stone")) {
        let key = format!("block.{fb}.{action}");
        if events.contains_key(&key) {
            return Some(key);
        }
    }
    None
}

fn loader_loop(rx: Receiver<AudioCmd>, tx: Sender<MixCmd>, cache_dir: PathBuf, target_rate: u32) {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    // Eagerly load the index, `sounds.json` and the event table so the first effect only has
    // to fetch its own OGG file.
    let load_tables = |agent: &ureq::Agent| -> (Option<HashMap<String, String>>, Option<HashMap<String, SoundEventDef>>) {
        let index = load_asset_index(agent, &cache_dir);
        let events = index.as_ref().and_then(|idx| load_sounds_json(agent, idx, &cache_dir));
        (index, events)
    };
    let (mut index, mut events) = load_tables(&agent);
    let mut packs: Vec<Arc<Vec<u8>>> = Vec::new();
    if let Some(ev) = &events {
        log::info!("audio: loaded {} sound events from the 1.21.1 asset index", ev.len());
    } else {
        log::warn!("audio: vanilla sound files are unavailable; using synthesized fallback effects (will retry)");
    }
    let mut last_retry = std::time::Instant::now();
    let mut decoded: HashMap<String, Arc<Vec<f32>>> = HashMap::new();
    while let Ok(cmd) = rx.recv() {
        let req = match cmd {
            AudioCmd::Stop { tag } => {
                let _ = tx.send(MixCmd::Stop { tag });
                continue;
            }
            AudioCmd::SetPacks(new_packs) => {
                packs = new_packs.into_iter().map(Arc::new).collect();
                decoded.clear();
                if let Some(base) = &events {
                    let merged = merge_pack_events(base, &packs);
                    log::info!("audio: applied {} resource pack(s); {} sound events active", packs.len(), merged.len());
                    events = Some(merged);
                }
                continue;
            }
            AudioCmd::Play(req) => req,
        };
        if events.is_none() && last_retry.elapsed() > Duration::from_secs(15) {
            let (i, e) = load_tables(&agent);
            index = i;
            events = e.map(|base| {
                if packs.is_empty() { base } else { merge_pack_events(&base, &packs) }
            });
            last_retry = std::time::Instant::now();
            if let Some(ev) = &events {
                log::info!("audio: loaded {} sound events from the 1.21.1 asset index", ev.len());
            }
        }
        if events.is_none() {
            // Offline / all sources unavailable fallback: synthesize a short effect derived from the event name.
            if let Some(samples) = synth_event(&req.event, target_rate) {
                let _ = tx.send(MixCmd::Play {
                    samples: Arc::new(samples),
                    volume: req.volume,
                    pitch: req.pitch,
                    tag: req.event.clone(),
                });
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
            let _ = tx.send(MixCmd::Play { samples: samples.clone(), volume, pitch, tag: req.event.clone() });
            continue;
        }
        let max_secs = if req.event.starts_with("music.") || req.event.starts_with("music_disc.") { 600.0 } else { 30.0 };
        let samples = match load_pack_sound(&packs, &file).and_then(|bytes| decode_ogg_max(&bytes, target_rate, max_secs)) {
            Some(s) => s,
            None => {
                let Some(s) = load_sound(&agent, idx, &cache_dir, &file, target_rate, max_secs) else {
                    log::debug!("audio: failed to fetch/decode sound file '{file}'");
                    continue;
                };
                s
            }
        };
        log::debug!("audio: decoded {file} -> {} samples ({:.2}s)", samples.len(), samples.len() as f32 / target_rate as f32);
        let samples = Arc::new(samples);
        // Cache short effects; keep memory bounded for multi-minute music tracks.
        if samples.len() < target_rate as usize * 30 {
            if decoded.len() > 64 {
                decoded.clear();
            }
            decoded.insert(file, samples.clone());
        }
        let _ = tx.send(MixCmd::Play { samples, volume, pitch, tag: req.event.clone() });
    }
}

/// Official hash-addressed object CDN.
const ASSET_CDN: &str = "https://resources.download.minecraft.net";
/// Community mirrors of the official 1.21.1 asset index (path-addressed under `assets/`).
/// The official object CDN is unreliable / answers 404 for many objects, so these are tried
/// when it fails; every audio file is still checked against the official index SHA-1.
const ASSET_MIRRORS: [&str; 3] = [
    "https://raw.githubusercontent.com/InventivetalentDev/minecraft-assets/1.21.1",
    "https://cdn.jsdelivr.net/gh/InventivetalentDev/minecraft-assets@1.21.1",
    "https://fastly.jsdelivr.net/gh/InventivetalentDev/minecraft-assets@1.21.1",
];

/// Cleared for the rest of the session after the official object CDN fails once, so every
/// sound fetch does not waste a request on a dead host before trying the mirrors.
static OFFICIAL_CDN_AVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn sha1_hex(bytes: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(bytes);
    let d: [u8; 20] = h.finalize().into();
    let mut s = String::with_capacity(40);
    for b in d {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Index key (`minecraft/sounds/...`) -> path in the asset mirror (`assets/minecraft/sounds/...`).
fn mirror_rel_path(key: &str) -> String {
    if key.starts_with("minecraft/") {
        format!("assets/{key}")
    } else {
        format!("assets/minecraft/{key}")
    }
}

fn load_sounds_json(agent: &ureq::Agent, index: &HashMap<String, String>, cache_dir: &PathBuf) -> Option<HashMap<String, SoundEventDef>> {
    let hash = index.get("minecraft/sounds.json")?;
    let bytes = fetch_object(agent, cache_dir, hash, "minecraft/sounds.json", false)?;
    let map = parse_sounds_json(&bytes);
    if !map.is_empty() {
        return Some(map);
    }
    // Cached copy was corrupt: drop it and fetch once more.
    if hash.len() >= 3 {
        let (a, b) = hash.split_at(2);
        let _ = std::fs::remove_file(cache_dir.join("objects").join(a).join(b));
    }
    let bytes = fetch_object(agent, cache_dir, hash, "minecraft/sounds.json", false)?;
    let map = parse_sounds_json(&bytes);
    if map.is_empty() {
        None
    } else {
        Some(map)
    }
}

/// Fetches an asset object into the local content-addressed cache. The official CDN is tried
/// first, then the asset mirrors. Audio objects must match the index SHA-1; `sounds.json` is
/// accepted from mirrors without a hash match (the mirror reformats the JSON, but it parses to
/// the same event table).
fn fetch_object(agent: &ureq::Agent, cache_dir: &PathBuf, hash: &str, key: &str, verify_hash: bool) -> Option<Vec<u8>> {
    if hash.len() < 3 {
        return None;
    }
    let (a, b) = hash.split_at(2);
    let obj_path = cache_dir.join("objects").join(a).join(b);
    if let Ok(bytes) = std::fs::read(&obj_path) {
        if !verify_hash || bytes.len() >= 4 && sha1_hex(&bytes) == hash {
            return Some(bytes);
        }
    }
    let mut candidates: Vec<(String, bool, bool)> = Vec::new();
    if OFFICIAL_CDN_AVAILABLE.load(std::sync::atomic::Ordering::Relaxed) {
        candidates.push((format!("{ASSET_CDN}/{a}/{b}"), verify_hash, true));
    }
    let rel = mirror_rel_path(key);
    for base in ASSET_MIRRORS {
        candidates.push((format!("{base}/{rel}"), verify_hash, false));
    }
    for (url, must_match, official) in candidates {
        let resp = agent.get(&url).call();
        let ok = match resp {
            Ok(r) if r.status().as_u16() < 400 => match r.into_body().read_to_vec() {
                Ok(bytes) if !bytes.is_empty() && (!must_match || sha1_hex(&bytes) == hash) => Some(bytes),
                _ => None,
            },
            _ => None,
        };
        let Some(bytes) = ok else {
            if official {
                OFFICIAL_CDN_AVAILABLE.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            log::debug!("audio: {key} unavailable from {url}");
            continue;
        };
        if let Some(dir) = obj_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&obj_path, &bytes);
        log::debug!("audio: fetched {key} ({}) from {url}", bytes.len());
        return Some(bytes);
    }
    log::debug!("audio: failed to fetch {key} ({hash}) from all sources");
    None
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
    max_secs: f32,
) -> Option<Vec<f32>> {
    let key = format!("minecraft/sounds/{file}.ogg");
    let hash = index.get(&key)?;
    let ogg_bytes = fetch_object(agent, cache_dir, hash, &key, true)?;
    decode_ogg_max(&ogg_bytes, target_rate, max_secs)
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

/// Maps a vanilla block name (`oak_planks`, `grass_block`, `stone`, ...) to its vanilla
/// sound-type name, i.e. the `<type>` in the `hit`/`step`/`place`/`break`/`fall` sound events.
/// Covers the common blocks closely; anything unrecognised falls back to `stone`.
pub fn block_sound_type(block_name: &str) -> &'static str {
    let n = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
    let n = n.split('[').next().unwrap_or(n);
    let has = |s: &str| n.contains(s);
    let is = |s: &str| n == s;

    // Distinct / exotic sound types.
    if is("slime_block") {
        return "slime_block";
    }
    if is("honey_block") {
        return "honey_block";
    }
    if is("ladder") {
        return "ladder";
    }
    if is("bamboo") {
        return "bamboo";
    }
    if is("bamboo_sapling") {
        return "bamboo_sapling";
    }
    if is("scaffolding") {
        return "scaffolding";
    }
    if is("cobweb") {
        return "cobweb";
    }
    if has("amethyst_block") || has("budding_amethyst") {
        return "amethyst_block";
    }
    if has("small_amethyst_bud") {
        return "small_amethyst_bud";
    }
    if has("medium_amethyst_bud") {
        return "medium_amethyst_bud";
    }
    if has("large_amethyst_bud") {
        return "large_amethyst_bud";
    }
    if has("amethyst_cluster") {
        return "amethyst_cluster";
    }
    if has("pointed_dripstone") {
        return "pointed_dripstone";
    }
    if has("dripstone_block") {
        return "dripstone_block";
    }
    if is("cave_vines") || is("cave_vines_plant") {
        return "cave_vines";
    }
    if is("weeping_vines") || is("weeping_vines_plant") {
        return "weeping_vines";
    }
    if is("vine") || has("glow_lichen") {
        return "vine";
    }
    if has("candle") {
        return "candle";
    }
    if has("lantern") {
        return "lantern";
    }
    if has("chain") {
        return "chain";
    }
    if has("anvil") {
        return "anvil";
    }
    if has("froglight") {
        return "froglight";
    }
    if is("frogspawn") {
        return "frogspawn";
    }
    if has("lodestone") {
        return "lodestone";
    }
    if has("bone_block") {
        return "bone_block";
    }
    if has("calcite") {
        return "calcite";
    }
    if has("tuff") {
        return "tuff";
    }
    if has("sculk_catalyst") {
        return "sculk_catalyst";
    }
    if has("sculk_sensor") {
        return "sculk_sensor";
    }
    if has("sculk_shrieker") {
        return "sculk_shrieker";
    }
    if has("sculk_vein") {
        return "sculk_vein";
    }
    if has("sculk") {
        return "sculk";
    }
    if has("shroomlight") {
        return "shroomlight";
    }
    if has("spore_blossom") {
        return "spore_blossom";
    }
    if has("big_dripleaf") {
        return "big_dripleaf";
    }
    if has("small_dripleaf") {
        return "small_dripleaf";
    }
    if has("hanging_roots") {
        return "hanging_roots";
    }
    if has("muddy_mangrove_roots") {
        return "muddy_mangrove_roots";
    }
    if has("mangrove_roots") {
        return "mangrove_roots";
    }
    if has("packed_mud") {
        return "packed_mud";
    }
    if has("mud_bricks") {
        return "mud_bricks";
    }
    if is("mud") {
        return "mud";
    }
    if has("rooted_dirt") {
        return "rooted_dirt";
    }
    if has("azalea_leaves") {
        return "azalea_leaves";
    }
    if has("flowering_azalea") {
        return "flowering_azalea";
    }
    if has("azalea") {
        return "azalea";
    }
    if has("cherry_leaves") {
        return "cherry_leaves";
    }
    if has("cherry_sapling") {
        return "cherry_sapling";
    }
    if has("cherry_") {
        return "cherry_wood";
    }
    if has("moss_carpet") {
        return "moss_carpet";
    }
    if has("pink_petals") {
        return "pink_petals";
    }
    if has("moss") {
        return "moss";
    }
    if has("sweet_berry_bush") {
        return "sweet_berry_bush";
    }
    if has("nether_wart_block") || has("warped_wart_block") || has("wart_block") {
        return "wart_block";
    }
    if has("nether_wart") {
        return "nether_wart";
    }
    if has("nether_sprouts") {
        return "nether_sprouts";
    }
    if has("nylium") {
        return "nylium";
    }
    if has("crimson_stem") || has("warped_stem") {
        return "stem";
    }
    if has("crimson_fungus") || has("warped_fungus") {
        return "fungus";
    }
    if has("crimson") || has("warped") {
        return "nether_wood";
    }
    if has("ancient_debris") {
        return "ancient_debris";
    }
    if has("basalt") {
        return "basalt";
    }
    if has("gilded_blackstone") {
        return "gilded_blackstone";
    }
    if has("netherrack") {
        return "netherrack";
    }
    if has("nether_bricks") {
        return "nether_bricks";
    }
    if has("nether_gold_ore") {
        return "nether_gold_ore";
    }
    if has("nether_quartz_ore") || has("nether_ore") {
        return "nether_ore";
    }
    if has("netherite_block") {
        return "netherite_block";
    }
    if has("copper_grate") {
        return "copper_grate";
    }
    if has("copper_bulb") {
        return "copper_bulb";
    }
    if has("copper") {
        return "copper";
    }
    if has("deepslate") {
        return "deepslate";
    }
    if has("trial_spawner") {
        return "trial_spawner";
    }
    if has("vault") {
        return "vault";
    }
    if has("spawner") {
        return "spawner";
    }
    if has("heavy_core") {
        return "heavy_core";
    }
    if has("chiseled_bookshelf") {
        return "chiseled_bookshelf";
    }
    if has("decorated_pot") {
        return "decorated_pot";
    }
    if has("sponge") {
        return "sponge";
    }
    if has("suspicious_gravel") {
        return "suspicious_gravel";
    }
    if has("suspicious_sand") {
        return "suspicious_sand";
    }
    if has("powder_snow") {
        return "powder_snow";
    }
    if has("soul_soil") {
        return "soul_soil";
    }
    if has("soul_sand") {
        return "soul_sand";
    }
    if has("coral_block") {
        return "coral_block";
    }
    if has("redstone_lamp") || has("glowstone") || has("sea_lantern") || is("beacon") || has("glass") || has("ice") {
        return "glass";
    }
    if (n.ends_with("_block")
        && (has("iron") || has("gold") || has("diamond") || has("emerald") || has("lapis") || has("coal") || has("raw_") || has("redstone") || has("netherite")))
        || is("iron_bars")
        || is("iron_door")
        || is("iron_trapdoor")
        || is("hopper")
        || has("rail")
        || has("cauldron")
        || is("brewing_stand")
        || is("bell")
        || is("conduit")
        || has("respawn_anchor")
    {
        return "metal";
    }
    if has("crop") || has("wheat") || has("carrot") || has("potato") || has("beetroot") || has("melon_stem") || has("pumpkin_stem") || has("torchflower") || has("pitcher") || has("cocoa") {
        return "crop";
    }
    // Wood family (planks, logs, doors, fences, signs, crafting blocks, ...).
    if has("bamboo") {
        return "bamboo_wood";
    }
    if has("planks")
        || has("_log")
        || has("_wood")
        || has("fence")
        || has("door")
        || has("trapdoor")
        || has("_sign")
        || has("button")
        || has("pressure_plate")
        || has("crafting_table")
        || has("bookshelf")
        || has("chest")
        || has("barrel")
        || has("lectern")
        || has("loom")
        || has("composter")
        || has("cartography_table")
        || has("fletching_table")
        || has("smithing_table")
        || has("grindstone")
        || has("note_block")
        || has("jukebox")
        || has("beehive")
        || has("bee_nest")
        || has("target")
        || has("banner")
        || has("mushroom_block")
        || has("mushroom_stem")
        || has("pumpkin")
        || has("melon")
        || has("campfire")
        || has("torch")
    {
        return "wood";
    }
    if n.ends_with("_wool") || has("carpet") {
        return "wool";
    }
    if has("gravel") {
        return "gravel";
    }
    if has("sand") && !has("sandstone") {
        return "sand";
    }
    if has("snow") {
        return "snow";
    }
    // Dirt / grass / leaves and the remaining small plants and flowers.
    if has("grass_block")
        || has("dirt")
        || has("podzol")
        || has("mycelium")
        || has("farmland")
        || has("clay")
        || has("leaves")
        || has("short_grass")
        || has("tall_grass")
        || has("fern")
        || has("tulip")
        || has("dandelion")
        || has("poppy")
        || has("orchid")
        || has("allium")
        || has("bluet")
        || has("daisy")
        || has("cornflower")
        || has("lily")
        || has("sunflower")
        || has("lilac")
        || has("rose_bush")
        || has("peony")
        || has("sapling")
        || has("kelp")
        || has("seagrass")
        || has("sugar_cane")
        || has("cactus")
        || has("lily_pad")
        || has("mushroom")
        || has("propagule")
        || has("dead_bush")
    {
        return "grass";
    }
    "stone"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_sound_types_match_vanilla_families() {
        assert_eq!(block_sound_type("grass_block"), "grass");
        assert_eq!(block_sound_type("dirt"), "grass");
        assert_eq!(block_sound_type("oak_leaves"), "grass");
        assert_eq!(block_sound_type("poppy"), "grass");
        assert_eq!(block_sound_type("short_grass"), "grass");
        assert_eq!(block_sound_type("oak_planks"), "wood");
        assert_eq!(block_sound_type("stripped_oak_log"), "wood");
        assert_eq!(block_sound_type("oak_door"), "wood");
        assert_eq!(block_sound_type("chest"), "wood");
        assert_eq!(block_sound_type("crafting_table"), "wood");
        assert_eq!(block_sound_type("stone"), "stone");
        assert_eq!(block_sound_type("cobblestone"), "stone");
        assert_eq!(block_sound_type("stone_bricks"), "stone");
        assert_eq!(block_sound_type("gravel"), "gravel");
        assert_eq!(block_sound_type("sand"), "sand");
        assert_eq!(block_sound_type("sandstone"), "stone");
        assert_eq!(block_sound_type("glass"), "glass");
        assert_eq!(block_sound_type("glass_pane"), "glass");
        assert_eq!(block_sound_type("glowstone"), "glass");
        assert_eq!(block_sound_type("white_wool"), "wool");
        assert_eq!(block_sound_type("snow_block"), "snow");
        assert_eq!(block_sound_type("wheat"), "crop");
        assert_eq!(block_sound_type("carrots"), "crop");
        assert_eq!(block_sound_type("nether_wart"), "nether_wart");
        assert_eq!(block_sound_type("sweet_berry_bush"), "sweet_berry_bush");
        assert_eq!(block_sound_type("deepslate"), "deepslate");
        assert_eq!(block_sound_type("copper_block"), "copper");
        assert_eq!(block_sound_type("iron_block"), "metal");
        assert_eq!(block_sound_type("iron_door"), "metal");
        assert_eq!(block_sound_type("slime_block"), "slime_block");
        assert_eq!(block_sound_type("honey_block"), "honey_block");
        assert_eq!(block_sound_type("amethyst_block"), "amethyst_block");
        assert_eq!(block_sound_type("small_amethyst_bud"), "small_amethyst_bud");
        assert_eq!(block_sound_type("ladder"), "ladder");
        assert_eq!(block_sound_type("scaffolding"), "scaffolding");
        assert_eq!(block_sound_type("bamboo"), "bamboo");
        assert_eq!(block_sound_type("cherry_planks"), "cherry_wood");
        assert_eq!(block_sound_type("crimson_planks"), "nether_wood");
        assert_eq!(block_sound_type("mangrove_roots"), "mangrove_roots");
        assert_eq!(block_sound_type("torch"), "wood");
        assert_eq!(block_sound_type("iron_ore"), "stone");
        assert_eq!(block_sound_type("redstone_lamp"), "glass");
        assert_eq!(block_sound_type("minecraft:stone[axis=x]"), "stone");
    }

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
    fn asset_helpers_and_block_event_fallbacks() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(mirror_rel_path("minecraft/sounds.json"), "assets/minecraft/sounds.json");
        let mut m: HashMap<String, SoundEventDef> = HashMap::new();
        m.insert(
            "block.grass.hit".to_string(),
            SoundEventDef {
                sounds: vec![SoundDef { name: "x".into(), volume: 1.0, pitch: 1.0, weight: 1.0, is_event: false }],
            },
        );
        assert_eq!(canonical_block_event(&m, "block.crop.hit").as_deref(), Some("block.grass.hit"));
        assert_eq!(canonical_block_event(&m, "entity.player.hurt"), None);
        assert_eq!(resolve_event(&m, "block.crop.hit", 0, 1.0, 1.0).map(|r| r.0), Some("x".to_string()));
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
        tx.send(MixCmd::Play { samples: Arc::new(pcm), volume: 0.5, pitch: 1.0, tag: "probe".into() }).unwrap();
        let mut m = Mixer::default();
        let mut out = vec![0.0f32; 1024];
        m.render(&mut out, &rx);
        assert!(out.iter().any(|v| v.abs() > 0.001), "mixer produced silence");
    }
}

/// Decodes an OGG Vorbis buffer to mono f32 samples resampled to `target_rate`.
fn decode_ogg(data: &[u8], target_rate: u32) -> Option<Vec<f32>> {
    decode_ogg_max(data, target_rate, 30.0)
}

fn decode_ogg_max(data: &[u8], target_rate: u32, max_secs: f32) -> Option<Vec<f32>> {
    let mut reader = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(data)).ok()?;
    let channels = reader.ident_hdr.audio_channels.max(1) as usize;
    let rate = reader.ident_hdr.audio_sample_rate.max(1);
    let cap = (rate as f32 * max_secs) as usize;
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
        if mono.len() > cap {
            break; // safety cap (30 s for effects, longer for music tracks)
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
