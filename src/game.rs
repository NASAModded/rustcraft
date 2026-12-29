//! Core game session: real server connection, world chunk storage, player physics,
//! raycasting, block interaction, chat and the chunk streaming / meshing scheduler.

use crate::math::{aabb_in_frustum, camera_basis, frustum_planes, v3, Mat4, Vec3};
use crate::mc::client::{ConnectOptions, JoinInfo, NetCommand, NetEvent, NetHandle};
use crate::mc::ids::*;
use crate::mc::proto::{f32_from_angle, read_uuid_string, Reader, Writer};
use crate::nbt::{component_text_lang, parse_network_nbt, skip_network_nbt};
use crate::perf::{PerfTracker, Settings};
use crate::render::{sky_env, FrameData, GpuMeshOp, PlayerRender, RenderBridge};
use crate::world::assets::Assets;
use crate::world::chunk::{decode_chunk_packet, decode_section_blocks_update, Chunk};
use crate::world::mesh::ChunkMesh;
use crate::world::mesher::{ChunkPos, MeshJob, MeshPool, MeshResult};
use crate::world::registry::Registry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TICK_RATE: f32 = 20.0;
pub const TICK_DT: f32 = 1.0 / TICK_RATE;
pub const PLAYER_WIDTH: f32 = 0.6;
pub const PLAYER_HEIGHT: f32 = 1.8;
pub const PLAYER_EYE: f32 = 1.62;
pub const REACH: f32 = 5.0;

#[derive(Debug, Clone)]
pub struct ItemStack {
    pub item: String,
    pub item_id: i32,
    pub count: u8,
    pub extras: crate::mc::slot::SlotExtras,
}

#[derive(Debug, Clone, Default)]
pub struct InputState {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub primary_down: bool,
    pub secondary_down: bool,
    pub primary_pressed: bool,
    pub secondary_pressed: bool,
    pub primary_released: bool,
    pub secondary_released: bool,
    pub pointer_active: bool,
    pub last_space_press: f32,
}

#[derive(Debug, Clone)]
pub struct Player {
    pub pos: Vec3, // feet centre (current tick)
    /// Position at the start of the current tick (render interpolation start).
    pub prev_pos: Vec3,
    pub vel: Vec3,
    /// Vanilla movement accumulators for view/arm bobbing (Entity.horizontalSpeed,
    /// PlayerEntity.strideDistance and their previous-tick values).
    pub prev_horizontal_speed: f32,
    pub horizontal_speed: f32,
    pub prev_stride_distance: f32,
    pub stride_distance: f32,
    pub yaw: f32,   // degrees, 0 = -Z, positive = right
    pub pitch: f32, // degrees, positive = up? (camera looks down for positive pitch)
    pub on_ground: bool,
    pub flying: bool,
    pub can_fly: bool,
    pub in_water: bool,
    pub spawned: bool,
    pub sprinting: bool,
    pub sneaking: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            pos: v3(0.5, 80.0, 0.5),
            prev_pos: v3(0.5, 80.0, 0.5),
            vel: v3(0.0, 0.0, 0.0),
            prev_horizontal_speed: 0.0,
            horizontal_speed: 0.0,
            prev_stride_distance: 0.0,
            stride_distance: 0.0,
            yaw: 0.0,
            pitch: 10.0,
            on_ground: false,
            flying: false,
            can_fly: false,
            in_water: false,
            spawned: false,
            sprinting: false,
            sneaking: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BlockTarget {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub face: u8, // FACE_* direction of the face that was hit
    pub dist: f32,
    pub hit: Vec3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatKind {
    Chat,
    System,
    Action,
}

#[derive(Debug, Clone)]
pub struct ChatLine {
    pub kind: ChatKind,
    pub text: String,
    pub age: f32,
}

/// A non-player entity tracked from spawn/move/metadata packets (dropped items today; the same
/// record carries mobs so they can be rendered as models are added).
#[derive(Debug, Clone, Default)]
pub struct WorldEntity {
    pub id: i32,
    /// Protocol id into `entity_types`.
    pub type_id: i32,
    pub uuid: u128,
    /// Current-tick position (advanced toward the server target a few steps per tick, like
    /// vanilla living-entity tracking interpolation).
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// Position at the start of the current tick (render interpolation start).
    pub prev_x: f64,
    pub prev_y: f64,
    pub prev_z: f64,
    /// Latest server-authoritative position (accumulated from relative move packets).
    pub target_x: f64,
    pub target_y: f64,
    pub target_z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub prev_yaw: f32,
    pub prev_pitch: f32,
    pub prev_head_yaw: f32,
    /// Server-authoritative rotation targets.
    pub target_yaw: f32,
    pub target_pitch: f32,
    pub target_head_yaw: f32,
    /// Remaining tracking-interpolation steps (vanilla bodyTrackingIncrements/headTrackingIncrements).
    pub body_steps: u8,
    pub head_steps: u8,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    /// Item stack carried by `minecraft:item` entities (from entity metadata).
    pub item: Option<crate::mc::slot::SlotItem>,
    /// Full data components for the carried item (item entities, item frames, ...).
    pub item_extras: crate::mc::slot::SlotExtras,
    pub age: f32,
    pub walk_phase: f32,
    pub walk_amp: f32,
    /// Slime / magma cube size (metadata index 16); 0 is treated as 1.
    pub variant: f32,
    /// Equipment by protocol slot: 0 main hand, 1 off hand, 2 feet, 3 legs, 4 chest, 5 head.
    pub equip: [Option<(i32, i32)>; 6],
    /// Damage-flash timer and arm-swing timer (seconds remaining).
    pub hurt: f32,
    pub swing: f32,
    /// Death animation state (set by entity event 3, advanced in `animate_entities`).
    pub dying: bool,
    pub death_t: f32,
    /// True for `add_experience_orb` entities (no entity-type id in the registry).
    pub orb: bool,
    /// Villager data: biome type id and profession id (from metadata).
    pub vtype: i32,
    pub vprof: i32,
    /// Raw captured entity metadata entries (index, value) used to resolve visual variants/poses.
    pub mbytes: Vec<(u8, u8)>,
    pub mints: Vec<(u8, i32)>,
    pub mstrs: Vec<(u8, String)>,
    pub mfloats: Vec<(u8, [f32; 3])>,
    /// Entity-specific spawn data from add_entity (block state for falling blocks, boat type, ...).
    pub data: i32,
    /// True when the entity is standing on the ground (from movement packets).
    pub on_ground: bool,
    /// Raw captured LONG tracked-data values (e.g. camel LAST_POSE_TICK).
    pub mlongs: Vec<(u8, i64)>,
    /// Per-entity animation state (client-side timers and derived render state).
    pub anim: EntityAnim,
    /// Living health (metadata index 13 FLOAT) used by crack / overlay thresholds.
    pub health: f32,
    /// Passenger entity ids (from SET_PASSENGERS); non-empty enables reins / saddle straps.
    pub passengers: Vec<i32>,
}

/// Per-entity client-side animation state, advanced every frame in `animate_entities`.
#[derive(Debug, Clone)]
pub struct EntityAnim {
    /// Renderer-facing animation snapshot (animation timers persist here).
    pub mob: crate::render::MobAnim,
    pub prev_pose: i32,
    pub prev_state: i32,
    pub arm_ticks: f32,
    pub arm_peeking: bool,
    pub camel_idle_cooldown: f32,
    pub fuse_ticks: f32,
    pub tendril_units: f32,
    pub panda_playing_f: f32,
    pub allay_dance_ticks: f32,
    pub allay_spin_u: f32,
    pub allay_raise_u: f32,
    pub parrot_flap_progress: f32,
    pub parrot_flap_speed: f32,
    pub parrot_max_wing: f32,
    pub wolf_beg: f32,
    pub squid_thrust_timer: f32,
    pub squid_thrust_speed: f32,
    pub squid_turning_speed: f32,
    pub squid_swim_vel: f32,
    pub squid_tilt: f32,
    pub squid_roll: f32,
    pub events: Vec<u8>,
    // Ravager / iron golem timers (ticks remaining).
    pub ravager_attack: f32,
    pub ravager_stun: f32,
    pub ravager_roar: f32,
    pub golem_attack: f32,
    pub golem_look_villager: f32,
    // Sheep grazing timer (ticks remaining).
    pub sheep_timer: f32,
    // Horse family animation progresses.
    pub horse_eat_grass: f32,
    pub horse_angry: f32,
    pub horse_eating: f32,
    pub horse_tail_wag: f32,
    // Armor stand hit shake timer (ticks since hit, 5 = idle).
    pub stand_hit: f32,
    // Camel dash cooldown tracking.
    pub camel_dash_prev: bool,
    pub camel_jump_cd: f32,
    camel_jump_init: bool,
    // Dragon tick sampling.
    pub dragon_acc: f32,
    // Boat paddle phases (radians).
    pub boat_phase: [f32; 2],
    // Horse random tail-wag timer.
    pub horse_wag_cd: f32,
    // Wither side head smoothed angles.
    pub wither_yaw: [f32; 2],
    pub wither_pitch: [f32; 2],
    // Parrot party tracking.
    pub song_playing: bool,
    pub prev_pitch: f32,
    pub prev_yaw: f32,
}

impl Default for EntityAnim {
    fn default() -> Self {
        Self {
            mob: crate::render::MobAnim::default(),
            prev_pose: 0,
            prev_state: 0,
            arm_ticks: 0.0,
            arm_peeking: false,
            camel_idle_cooldown: 0.0,
            fuse_ticks: 0.0,
            tendril_units: 0.0,
            panda_playing_f: 0.0,
            allay_dance_ticks: 0.0,
            allay_spin_u: 0.0,
            allay_raise_u: 0.0,
            parrot_flap_progress: 0.0,
            parrot_flap_speed: 1.0,
            parrot_max_wing: 0.0,
            wolf_beg: 0.0,
            squid_thrust_timer: 0.0,
            squid_thrust_speed: 0.14,
            squid_turning_speed: 0.0,
            squid_swim_vel: 0.0,
            squid_tilt: 0.0,
            squid_roll: 0.0,
            events: Vec::new(),
            ravager_attack: 0.0,
            ravager_stun: 0.0,
            ravager_roar: 0.0,
            golem_attack: 0.0,
            golem_look_villager: 0.0,
            sheep_timer: 0.0,
            horse_eat_grass: 0.0,
            horse_angry: 0.0,
            horse_eating: 0.0,
            horse_tail_wag: 0.0,
            stand_hit: 5.0,
            camel_dash_prev: false,
            camel_jump_cd: 0.0,
            camel_jump_init: false,
            dragon_acc: 0.0,
            boat_phase: [0.0; 2],
            horse_wag_cd: 60.0,
            wither_yaw: [0.0; 2],
            wither_pitch: [0.0; 2],
            song_playing: false,
            prev_pitch: 0.0,
            prev_yaw: 0.0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RemotePlayer {
    pub uuid: u128,
    pub name: String,
    /// Current-tick position (interpolated toward the server target like vanilla).
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// Position at the start of the current tick (render interpolation start).
    pub prev_x: f64,
    pub prev_y: f64,
    pub prev_z: f64,
    /// Latest server-authoritative position.
    pub target_x: f64,
    pub target_y: f64,
    pub target_z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    pub prev_yaw: f32,
    pub prev_pitch: f32,
    pub prev_head_yaw: f32,
    pub target_yaw: f32,
    pub target_pitch: f32,
    pub target_head_yaw: f32,
    pub body_steps: u8,
    pub head_steps: u8,
    pub sneaking: bool,
    pub slim: bool,
    /// Walk-cycle phase and blend amplitude (0..1) driven by movement packets.
    pub walk_phase: f32,
    pub walk_amp: f32,
    /// Last movement target used to detect whether the player is walking.
    pub moving: f32,
    /// Equipment by protocol slot (same layout as `WorldEntity::equip`).
    pub equip: [Option<(i32, i32)>; 6],
    pub hurt: f32,
    pub swing: f32,
    pub passengers: Vec<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct PlayerInfo {
    pub uuid: u128,
    pub name: String,
    pub listed: bool,
    pub game_mode: i32,
    pub latency: i32,
    /// Mojang "textures" property (decoded): skin URL and slim-arm flag.
    pub skin_url: Option<String>,
    pub slim: bool,
}

#[derive(Debug, Clone, Default)]
pub struct BossBar {
    pub title: String,
    pub health: f32,
    pub color: i32,
    pub overlay: i32,
    pub flags: u8,
}

#[derive(Debug, Clone, Default)]
pub struct Objective {
    pub display_name: String,
}

#[derive(Debug, Clone, Default)]
pub struct Team {
    pub display_name: String,
    pub prefix: String,
    pub suffix: String,
    pub color: i32,
    pub members: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TitleState {
    pub text: String,
    pub subtitle: String,
    pub text_age: Option<f32>,
    pub subtitle_age: Option<f32>,
    /// Fade in / stay / fade out, in seconds.
    pub fade_in: f32,
    pub stay: f32,
    pub fade_out: f32,
}

impl Default for TitleState {
    fn default() -> Self {
        Self {
            text: String::new(),
            subtitle: String::new(),
            text_age: None,
            subtitle_age: None,
            // Vanilla defaults: 10 / 70 / 20 ticks.
            fade_in: 0.5,
            stay: 3.5,
            fade_out: 1.0,
        }
    }
}

impl TitleState {
    pub fn clear(&mut self, reset_times: bool) {
        self.text.clear();
        self.subtitle.clear();
        self.text_age = None;
        self.subtitle_age = None;
        if reset_times {
            self.fade_in = 0.5;
            self.stay = 3.5;
            self.fade_out = 1.0;
        }
    }
    /// Alpha multiplier (0..1) for an element first shown at `age` seconds ago.
    pub fn alpha(&self, age: f32) -> f32 {
        let total = self.fade_in + self.stay + self.fade_out;
        if age < 0.0 || age >= total || total <= 0.0 {
            return 0.0;
        }
        if age < self.fade_in {
            age / self.fade_in.max(0.001)
        } else if age < self.fade_in + self.stay {
            1.0
        } else {
            1.0 - (age - self.fade_in - self.stay) / self.fade_out.max(0.001)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionState {
    Disconnected,
    Connecting { address: String, progress: String, log: Vec<String> },
    InGame,
}

pub struct BreakState {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub face: u8,
    pub elapsed: f32,
    pub total: f32,
    pub sent_stop: bool,
    pub abort_sent: bool,
    pub repeat_wait: f32,
    /// Time until the next block hit sound while mining.
    pub hit_timer: f32,
}

/// Optimistically placed block awaiting the server's block update (cleared on confirm or TTL).
#[derive(Debug, Clone, Copy)]
pub struct PendingPlace {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub from: u16,
    pub to: u16,
    pub ttl: f32,
}

/// Synthetic container type used for 'open_horse_screen' (the menu registry only has ids 0..24).
pub const CONTAINER_HORSE: i32 = 100;

#[derive(Debug, Clone, Default)]
pub struct TradeItem {
    pub item_id: i32,
    pub count: i32,
}

/// One villager trade offer ('TradeOffer' wire layout, 1.21.1).
#[derive(Debug, Clone, Default)]
pub struct TradeOffer {
    pub first: TradeItem,
    pub second: Option<TradeItem>,
    pub result: crate::mc::slot::SlotData,
    pub disabled: bool,
    pub uses: i32,
    pub max_uses: i32,
    pub merchant_xp: i32,
    pub special_price: i32,
    pub price_multiplier: f32,
    pub demand_bonus: i32,
}

impl TradeOffer {
    pub fn sold_out(&self) -> bool {
        self.disabled || self.uses >= self.max_uses
    }
    /// Display price of the first ingredient (vanilla 'getAdjustedCostA').
    pub fn adjusted_first(&self) -> i32 {
        if self.special_price > 0 {
            self.special_price.clamp(1, 64)
        } else {
            let raw = self.first.count + (self.demand_bonus as f32 * self.price_multiplier).floor() as i32;
            raw.clamp(1, 64)
        }
    }
    /// Display price of the second ingredient (vanilla 'getAdjustedCostB').
    pub fn adjusted_second(&self) -> Option<i32> {
        let s = self.second.as_ref()?;
        let raw = s.count + (self.demand_bonus as f32 * self.price_multiplier).floor() as i32;
        Some(raw.clamp(1, 64))
    }
}

#[derive(Debug, Clone, Default)]
pub struct MerchantData {
    pub offers: Vec<TradeOffer>,
    pub level_progress: i32,
    pub experience: i32,
    pub leveled: bool,
    pub refreshable: bool,
}

/// Decoded block entities kept on the client (currently signs / hanging signs).
#[derive(Debug, Clone)]
pub enum BlockEntity {
    Sign(crate::world::signs::SignEntity),
}

/// Synchronized inventory / open-container state.
#[derive(Debug, Clone, Default)]
pub struct Inventory {
    /// Active window: 0 = player inventory, non-zero = server-opened container.
    pub window_id: u8,
    pub title: String,
    pub container_type: i32,
    pub slots: Vec<crate::mc::slot::SlotData>,
    pub carried: crate::mc::slot::SlotData,
    pub state_id: i32,
    /// Last known player inventory (window 0), kept while a container window is open.
    pub player_slots: Vec<crate::mc::slot::SlotData>,
    pub player_state_id: i32,
    /// True while a server-opened container screen should be shown.
    pub server_opened: bool,
    /// Container property values from `container_set_data` (progress bars, enchant powers, ...).
    pub props: Vec<i16>,
    /// Villager trade data from `merchant_offers`.
    pub merchant: Option<MerchantData>,
    /// Horse/llama/chest-boat inventory width from `horse_screen_open`.
    pub horse_columns: i32,
    pub horse_entity: i32,
}

impl Inventory {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn player_start(&self) -> usize {
        if self.window_id == 0 {
            9
        } else {
            self.slots.len().saturating_sub(36)
        }
    }
    pub fn hotbar_start(&self) -> usize {
        if self.window_id == 0 {
            36
        } else {
            self.slots.len().saturating_sub(9)
        }
    }
    pub fn main_inventory_start(&self) -> usize {
        if self.window_id == 0 {
            9
        } else {
            self.slots.len().saturating_sub(36)
        }
    }
    pub fn container_slot_count(&self) -> usize {
        if self.window_id == 0 {
            0
        } else {
            self.slots.len().saturating_sub(36)
        }
    }
    pub fn slot(&self, i: usize) -> Option<&crate::mc::slot::SlotData> {
        self.slots.get(i)
    }
    pub fn prop(&self, i: usize) -> i16 {
        self.props.get(i).copied().unwrap_or(0)
    }
}

fn read_traded_item(r: &mut Reader) -> anyhow::Result<TradeItem> {
    let item_id = r.varint()?;
    let count = r.varint()?;
    let components = r.varint()?;
    if !(0..=256).contains(&components) {
        anyhow::bail!("bad traded-item component count {components}");
    }
    for _ in 0..components {
        crate::mc::slot::skip_component_payload(r, 0)?;
    }
    Ok(TradeItem { item_id, count })
}

fn read_trade_offers(r: &mut Reader) -> anyhow::Result<Vec<TradeOffer>> {
    let n = r.varint()?;
    if !(0..=2000).contains(&n) {
        anyhow::bail!("bad trade offer count {n}");
    }
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let first = read_traded_item(r)?;
        let result = crate::mc::slot::read_slot_raw(r)?;
        let second = if r.bool()? { Some(read_traded_item(r)?) } else { None };
        let disabled = r.bool()?;
        let uses = r.i32()?;
        let max_uses = r.i32()?;
        let merchant_xp = r.i32()?;
        let special_price = r.i32()?;
        let price_multiplier = r.f32()?;
        let demand_bonus = r.i32()?;
        out.push(TradeOffer { first, second, result, disabled, uses, max_uses, merchant_xp, special_price, price_multiplier, demand_bonus });
    }
    Ok(out)
}

/// Blocks that consume a right-click by opening a UI or toggling state (so item use is not
/// attempted on them). Used for the client-side writable-book shortcut.
pub fn is_interactive_block_name(name: &str) -> bool {
    if name.ends_with("_sign")
        || name.ends_with("_door")
        || name.ends_with("_trapdoor")
        || name.ends_with("_fence_gate")
        || name.ends_with("_button")
        || name.ends_with("_bed")
        || name.ends_with("shulker_box")
    {
        return true;
    }
    matches!(
        name,
        "chest"
            | "trapped_chest"
            | "ender_chest"
            | "barrel"
            | "crafting_table"
            | "furnace"
            | "blast_furnace"
            | "smoker"
            | "brewing_stand"
            | "enchanting_table"
            | "anvil"
            | "chipped_anvil"
            | "damaged_anvil"
            | "beacon"
            | "stonecutter"
            | "loom"
            | "cartography_table"
            | "grindstone"
            | "smithing_table"
            | "crafter"
            | "dispenser"
            | "dropper"
            | "hopper"
            | "lectern"
            | "jukebox"
            | "note_block"
            | "lever"
            | "repeater"
            | "comparator"
            | "daylight_detector"
            | "composter"
            | "cauldron"
            | "water_cauldron"
            | "lava_cauldron"
            | "powder_snow_cauldron"
            | "bell"
            | "campfire"
            | "soul_campfire"
            | "respawn_anchor"
            | "decorated_pot"
            | "chiseled_bookshelf"
            | "flower_pot"
    )
}

/// Lists installable client resource packs (`.zip` files and folders with pack.mcmeta/assets) in
/// `<data dir>/resourcepacks`, sorted by name.
pub fn list_resource_packs(data_dir: &std::path::Path) -> Vec<String> {
    let dir = data_dir.join("resourcepacks");
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
            if name.starts_with('.') {
                continue;
            }
            if p.is_file() && p.extension().map(|x| x.eq_ignore_ascii_case("zip")).unwrap_or(false) {
                out.push(name);
            } else if p.is_dir() && (p.join("pack.mcmeta").exists() || p.join("assets").is_dir()) {
                out.push(name);
            }
        }
    }
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    out
}

fn pack_sha1_hex(bytes: &[u8]) -> String {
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

/// Reads a resource pack file (zip bytes or folder) into zip bytes for overlay loading.
fn read_pack_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    if path.is_file() {
        return std::fs::read(path).ok();
    }
    if !path.is_dir() {
        return None;
    }
    use std::io::Write;
    fn collect(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, std::path::PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect(root, &p, out);
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        }
    }
    let mut files = Vec::new();
    collect(path, path, &mut files);
    if files.is_empty() {
        return None;
    }
    let cursor = std::io::Cursor::new(Vec::new());
    let mut zw = zip::ZipWriter::new(cursor);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (rel, p) in files {
        let bytes = std::fs::read(&p).ok()?;
        zw.start_file(rel, opts).ok()?;
        zw.write_all(&bytes).ok()?;
    }
    let cursor = zw.finish().ok()?;
    Some(cursor.into_inner())
}

#[derive(Debug, Clone, Copy)]
enum PackOrigin {
    Config,
    Push { uuid: u128 },
}

#[derive(Debug, Clone, Copy)]
enum PackCallback {
    None,
    Config { count: usize },
    Push { uuid: u128 },
    Pop,
    Client,
}

pub struct Game {
    pub registry: Arc<Registry>,
    pub assets: Arc<Assets>,
    pub data_dir: Option<std::path::PathBuf>,
    /// Server resource packs currently applied, in push order: (url, sha1, zip bytes).
    pub pack_stack: Vec<(String, String, Vec<u8>)>,
    /// Enabled client resource packs from `<data dir>/resourcepacks` (applied below server packs).
    client_pack_stack: Vec<(String, String, Vec<u8>)>,
    pack_rx: Vec<(PackOrigin, std::sync::mpsc::Receiver<Result<Vec<(String, String, Vec<u8>)>, String>>)>,
    assets_reload_rx: Option<std::sync::mpsc::Receiver<Result<Assets, String>>>,
    reload_callbacks: Vec<PackCallback>,
    active_reload_callbacks: Vec<PackCallback>,
    reload_dirty: bool,
    pub pool: MeshPool,
    pub bridge: Arc<Mutex<RenderBridge>>,
    pub settings: Settings,
    pub perf: PerfTracker,
    pub net: Option<NetHandle>,
    pub state: SessionState,
    pub last_error: Option<String>,
    pub disconnected_reason: Option<String>,

    pub join: Option<JoinInfo>,
    pub world_min_y: i32,
    pub world_height: i32,
    pub chunks: HashMap<ChunkPos, Arc<Chunk>>,
    pub versions: HashMap<ChunkPos, u64>,
    version_counter: u64,
    pub gpu_versions: HashMap<ChunkPos, u64>,
    dirty: HashSet<ChunkPos>,
    in_flight: HashSet<ChunkPos>,
    pub ready_uploads: VecDeque<(ChunkPos, u64, Arc<ChunkMesh>, f32)>,
    pub chunks_received: usize,
    pub chunks_meshed: usize,
    pub last_mesh_ms: f32,
    pub avg_mesh_ms: f32,
    pub last_mesh_culled_faces: usize,

    pub player: Player,
    pub input: InputState,
    pub selected_slot: usize,
    pub hotbar: [Option<ItemStack>; 9],
    pub inventory: Inventory,
    /// 1.21.1 stonecutting recipes in server sync order (from `update_recipes`).
    pub stonecutter_recipes: Vec<crate::recipes::StonecuttingRecipe>,
    /// Sign / hanging-sign block entities, keyed by world position.
    pub block_entities: HashMap<(i32, i32, i32), BlockEntity>,
    /// Server sent `open_sign_editor(pos, is_front)`; UI consumes this and opens the editor.
    pub pending_sign_edit: Option<((i32, i32, i32), bool)>,
    /// Server sent `open_book(hand)`; UI consumes this and opens the book reader (0 main, 1 offhand).
    pub pending_book_open: Option<u8>,
    /// The player right-clicked a writable book; UI consumes this and opens the book editor.
    pub pending_book_edit: Option<u8>,
    pub game_mode: u8,
    pub creative: bool,
    pub server_view_distance: i32,
    pub server_center: (i32, i32),
    pub health: f32,
    pub food: i32,
    pub xp_bar: f32,
    pub xp_level: i32,
    pub dead: bool,
    pub abilities_flags: u8,
    pub world_age: i64,
    pub day_time: i64,
    pub day_time_view: f32,
    /// Local animation clock in ticks (advanced by `animate_entities`).
    pub anim_clock: f64,
    /// Offset converting the local animation clock to server world ticks.
    pub time_offset: f64,
    /// Thunder gradient 0..1 from GAME_EVENT (reason 8); > 0 means thundering.
    pub thunder_level: f32,
    /// Jukebox songs currently playing (block positions from LEVEL_EVENT 1010/1011).
    pub jukebox_songs: Vec<(i32, i32, i32)>,
    /// Active jukebox sound event per block position (for stopping on LEVEL_EVENT 1011).
    jukebox_playing: HashMap<(i32, i32, i32), String>,
    /// Seconds until the next background music track starts.
    music_timer: f32,
    /// Currently playing background music event name (for stopping/replacing).
    music_track: Option<String>,
    /// Vehicle entity id the local player is riding (from SET_PASSENGERS), if any.
    pub local_riding: Option<i32>,
    pub time_cycle: bool,
    pub target: Option<BlockTarget>,
    pub breaking: Option<BreakState>,
    /// Client-side predicted block placement (vanilla hides the server round-trip for placing).
    pending_place: Option<PendingPlace>,
    repeat_place_wait: f32,
    sequence: i32,
    pub swing_anim: f32,
    hand_bob_phase: f32,
    hand_bob_amp: f32,
    // Vanilla HeldItemRenderer equip tracking (item dip animation) for the first-person hands.
    hand_main_rendered: Option<ItemStack>,
    hand_off_rendered: Option<ItemStack>,
    hand_main_equip: f32,
    prev_hand_main_equip: f32,
    hand_off_equip: f32,
    prev_hand_off_equip: f32,
    // Vanilla FOV multiplier smoothing (sprinting / flying).
    fov_multiplier: f32,
    prev_fov_multiplier: f32,
    // Client command state packets.
    last_sprinting_sent: bool,
    last_sneaking_sent: bool,
    // Sprint input helpers (double-tap forward window).
    ticks_left_to_double_tap_sprint: i32,
    last_forward_press_tick: i64,
    prev_forward_input: bool,
    tick_counter: i64,

    pub audio: Option<crate::audio::AudioEngine>,
    pub sound_events: Vec<String>,
    /// Signed-in Microsoft account (provides the session token for online-mode servers).
    pub account: Option<crate::mc::auth::Account>,
    pub remote_players: HashMap<i32, RemotePlayer>,
    pub entities: HashMap<i32, WorldEntity>,
    pub entity_types: Vec<String>,
    item_tiles: HashMap<String, u32>,
    next_item_tile: u32,
    item_tile_uploads: Vec<crate::render::ItemTileUpload>,
    mob_skins_uploaded: HashSet<u16>,
    villager_skins_uploaded: HashSet<u64>,
    variant_skins_uploaded: HashSet<u128>,
    armor_skins_uploaded: HashSet<u16>,
    /// Client-side particles (block fragments, smoke, flame, hearts, ...).
    pub particles: Vec<crate::render::particles::Particle>,
    particle_types: Vec<String>,
    /// Camera: 0 = first person, 1 = third person (behind), 2 = third person (front).
    pub camera_mode: u8,
    /// Entity currently under the crosshair (closer than the targeted block).
    pub target_entity: Option<i32>,
    attack_cooldown: f32,
    /// Horizontal distance walked since the last footstep sound.
    step_dist: f32,
    particle_rng: u32,
    pub player_infos: HashMap<u128, PlayerInfo>,
    skin_rx: Vec<std::sync::mpsc::Receiver<(u128, u32, u32, Vec<u8>)>>,
    skin_requested: HashSet<u128>,
    pending_skin_uploads: Vec<crate::render::SkinUpload>,
    pub tab_header: String,
    pub tab_footer: String,
    pub action_bar: String,
    pub action_bar_age: f32,
    pub boss_bars: Vec<(u128, BossBar)>,
    pub sidebar_objective: String,
    pub objectives: HashMap<String, Objective>,
    /// objective name -> (score holder -> score)
    pub scores: HashMap<String, HashMap<String, i32>>,
    pub teams: HashMap<String, Team>,
    pub player_teams: HashMap<String, String>,
    pub title: TitleState,
    pub chat: Vec<ChatLine>,
    pub chat_history: Vec<String>,

    pub tick_accum: f32,
    pub time_seconds: f32,
    pub last_pos_sent: Vec3,
    pub last_yaw_pitch: (f32, f32),
    pub last_on_ground: bool,
    pub move_ticks_since_send: u32,
    pub connect_timer: f32,
    pub fps_time: f32,
    pub last_ping_ms: Option<u32>,

    // Reusable `update_bridge` scratch buffers: these collections are rebuilt every frame, so
    // they are kept on the game and cleared instead of allocating fresh maps/vecs per frame.
    held_scratch: HashMap<i32, crate::render::HeldItemRender>,
    offhand_scratch: HashMap<i32, crate::render::HeldItemRender>,
    remote_held_scratch: HashMap<i32, crate::render::HeldItemRender>,
    remote_offhand_scratch: HashMap<i32, crate::render::HeldItemRender>,
    slots_scratch: Vec<(i32, Option<(i32, i32)>)>,
    armor_scratch: Vec<crate::render::EquipRender>,
}

impl Game {
    pub fn new(registry: Arc<Registry>, assets: Arc<Assets>, settings: Settings, bridge: Arc<Mutex<RenderBridge>>) -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .saturating_sub(1)
            .clamp(2, 6);
        let pool = MeshPool::new(assets.clone(), registry.clone(), threads);
        let perf = PerfTracker::new(&settings);
        Self {
            registry,
            assets,
            data_dir: None,
            pack_stack: Vec::new(),
            client_pack_stack: Vec::new(),
            pack_rx: Vec::new(),
            assets_reload_rx: None,
            reload_callbacks: Vec::new(),
            active_reload_callbacks: Vec::new(),
            reload_dirty: false,
            pool,
            bridge,
            settings,
            perf,
            net: None,
            state: SessionState::Disconnected,
            last_error: None,
            disconnected_reason: None,
            join: None,
            world_min_y: -64,
            world_height: 384,
            chunks: HashMap::new(),
            versions: HashMap::new(),
            version_counter: 1,
            gpu_versions: HashMap::new(),
            dirty: HashSet::new(),
            in_flight: HashSet::new(),
            ready_uploads: VecDeque::new(),
            chunks_received: 0,
            chunks_meshed: 0,
            last_mesh_ms: 0.0,
            avg_mesh_ms: 0.0,
            last_mesh_culled_faces: 0,
            player: Player::default(),
            input: InputState::default(),
            selected_slot: 0,
            hotbar: std::array::from_fn(|_| None),
            inventory: Inventory::default(),
            stonecutter_recipes: Vec::new(),
            block_entities: HashMap::new(),
            pending_sign_edit: None,
            pending_book_open: None,
            pending_book_edit: None,
            game_mode: 0,
            creative: false,
            server_view_distance: 10,
            server_center: (0, 0),
            health: 20.0,
            food: 20,
            xp_bar: 0.0,
            xp_level: 0,
            dead: false,
            abilities_flags: 0,
            world_age: 0,
            day_time: 0,
            day_time_view: 0.0,
            anim_clock: 0.0,
            time_offset: 0.0,
            thunder_level: 0.0,
            jukebox_songs: Vec::new(),
            jukebox_playing: HashMap::new(),
            music_timer: 45.0,
            music_track: None,
            local_riding: None,
            time_cycle: true,
            target: None,
            breaking: None,
            pending_place: None,
            repeat_place_wait: 0.0,
            sequence: 1,
            swing_anim: 0.0,
            hand_bob_phase: 0.0,
            hand_bob_amp: 0.0,
            hand_main_rendered: None,
            hand_off_rendered: None,
            hand_main_equip: 0.0,
            prev_hand_main_equip: 0.0,
            hand_off_equip: 0.0,
            prev_hand_off_equip: 0.0,
            fov_multiplier: 1.0,
            prev_fov_multiplier: 1.0,
            last_sprinting_sent: false,
            last_sneaking_sent: false,
            ticks_left_to_double_tap_sprint: 0,
            last_forward_press_tick: -100,
            prev_forward_input: false,
            tick_counter: 0,
            audio: None,
            sound_events: load_sound_events(),
            account: None,
            remote_players: HashMap::new(),
            entities: HashMap::new(),
            entity_types: load_entity_types(),
            item_tiles: HashMap::new(),
            next_item_tile: 0,
            item_tile_uploads: Vec::new(),
            mob_skins_uploaded: HashSet::new(),
            villager_skins_uploaded: HashSet::new(),
            variant_skins_uploaded: HashSet::new(),
            armor_skins_uploaded: HashSet::new(),
            particles: Vec::new(),
            particle_types: load_particle_types(),
            camera_mode: 0,
            target_entity: None,
            attack_cooldown: 0.0,
            step_dist: 0.0,
            particle_rng: 0x1234_5678,
            player_infos: HashMap::new(),
            skin_rx: Vec::new(),
            skin_requested: HashSet::new(),
            pending_skin_uploads: Vec::new(),
            tab_header: String::new(),
            tab_footer: String::new(),
            action_bar: String::new(),
            action_bar_age: 0.0,
            boss_bars: Vec::new(),
            sidebar_objective: String::new(),
            objectives: HashMap::new(),
            scores: HashMap::new(),
            teams: HashMap::new(),
            player_teams: HashMap::new(),
            title: TitleState::default(),
            chat: Vec::new(),
            chat_history: Vec::new(),
            tick_accum: 0.0,
            time_seconds: 0.0,
            last_pos_sent: v3(0.0, 0.0, 0.0),
            last_yaw_pitch: (0.0, 0.0),
            last_on_ground: false,
            move_ticks_since_send: 0,
            connect_timer: 0.0,
            fps_time: 0.0,
            last_ping_ms: None,
            held_scratch: HashMap::new(),
            offhand_scratch: HashMap::new(),
            remote_held_scratch: HashMap::new(),
            remote_offhand_scratch: HashMap::new(),
            slots_scratch: Vec::new(),
            armor_scratch: Vec::new(),
        }
    }

    pub fn is_in_game(&self) -> bool {
        self.state == SessionState::InGame && self.join.is_some()
    }

    pub fn disconnect_silent(&mut self) {
        if let Some(a) = &self.audio {
            a.stop_all();
        }
        self.pending_place = None;
        self.jukebox_songs.clear();
        self.jukebox_playing.clear();
        self.music_track = None;
        self.music_timer = 45.0;
        if let Some(net) = &self.net {
            let _ = net.cmd_tx.send(NetCommand::Close);
        }
        self.net = None;
        self.state = SessionState::Disconnected;
        self.join = None;
        self.pack_rx.clear();
        if !self.pack_stack.is_empty() {
            // Server resource packs are per-server: drop them and restore the vanilla assets.
            self.pack_stack.clear();
            self.request_assets_reload(PackCallback::None);
        }
        self.chunks.clear();
        self.versions.clear();
        self.gpu_versions.clear();
        self.dirty.clear();
        self.in_flight.clear();
        self.ready_uploads.clear();
        self.remote_players.clear();
        self.entities.clear();
        self.particles.clear();
        self.target_entity = None;
        self.camera_mode = 0;
        self.armor_skins_uploaded.clear();
        self.villager_skins_uploaded.clear();
        self.variant_skins_uploaded.clear();
        self.player_infos.clear();
        self.skin_rx.clear();
        self.skin_requested.clear();
        self.pending_skin_uploads.clear();
        self.player = Player::default();
        self.chat.clear();
        self.action_bar.clear();
        self.tab_header.clear();
        self.tab_footer.clear();
        self.clear_overlays();
        self.breaking = None;
        self.target = None;
        self.hotbar = std::array::from_fn(|_| None);
        self.inventory.reset();
        self.creative = false;
        self.game_mode = 0;
        self.dead = false;
        if let Ok(mut b) = self.bridge.lock() {
            b.mesh_ops.push(GpuMeshOp::Clear);
            b.players.clear();
            b.mobs.clear();
            b.hand = None;
            b.hand_block = None;
            b.world_items = None;
        }
    }

    pub fn connect(&mut self, address: &str) {
        self.disconnect_silent();
        self.last_error = None;
        self.disconnected_reason = None;
        self.connect_timer = 0.0;
        let env_token = crate::env_var("ACCESS_TOKEN").filter(|s| !s.trim().is_empty());
        let env_uuid = crate::env_var("UUID").filter(|s| !s.trim().is_empty());
        // Explicit environment credentials win; otherwise use the signed-in Microsoft account.
        let (access_token, uuid, username) = if env_token.is_some() && env_uuid.is_some() {
            (env_token, env_uuid, self.settings.username.clone())
        } else if let Some(acc) = self.account.as_ref().filter(|a| a.is_fresh()) {
            (Some(acc.access_token.clone()), Some(acc.uuid.clone()), acc.name.clone())
        } else {
            (env_token, env_uuid, self.settings.username.clone())
        };
        let opts = ConnectOptions {
            address: address.to_string(),
            username,
            access_token,
            uuid,
            view_distance: self.settings.base_render_distance.clamp(2, 16) as u8,
            brand: "RustCraft".into(),
        };
        self.state = SessionState::Connecting {
            address: address.to_string(),
            progress: "Starting connection...".into(),
            log: Vec::new(),
        };
        self.net = Some(crate::mc::client::spawn_connect(opts));
    }

    pub fn disconnect_to_menu(&mut self) {
        self.disconnect_silent();
        self.last_error = None;
    }

    fn emit_chat(&mut self, kind: ChatKind, text: String) {
        let clean = crate::mc::status::strip_formatting(&text);
        if !clean.trim().is_empty() {
            self.chat.push(ChatLine { kind, text: clean, age: 0.0 });
            if self.chat.len() > 300 {
                self.chat.remove(0);
            }
        }
    }

    pub fn send_packet(&self, id: i32, payload: Vec<u8>) {
        if let Some(net) = &self.net {
            let _ = net.cmd_tx.send(NetCommand::Packet { id, payload });
        }
    }

    pub fn next_sequence(&mut self) -> i32 {
        let s = self.sequence;
        self.sequence = self.sequence.wrapping_add(1) & 0x7fff;
        s
    }

    // ------------------------------------------------------------------
    // Network event pump
    // ------------------------------------------------------------------
    pub fn pump_network(&mut self) {
        let mut events = Vec::new();
        if let Some(net) = &self.net {
            loop {
                match net.evt_rx.try_recv() {
                    Ok(ev) => events.push(ev),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                }
            }
        }
        for ev in events {
            match ev {
                NetEvent::Progress(p) => {
                    if let SessionState::Connecting { progress, log, .. } = &mut self.state {
                        *progress = p.clone();
                        log.push(p);
                        if log.len() > 12 {
                            log.remove(0);
                        }
                    }
                }
                NetEvent::Joined(j) => self.on_joined(*j),
                NetEvent::PlayPacket { id, data } => {
                    if self.is_in_game() {
                        self.handle_play_packet(id, &data);
                    }
                }
                NetEvent::Disconnected(reason) => {
                    let was_connecting = matches!(self.state, SessionState::Connecting { .. });
                    if was_connecting {
                        self.last_error = Some(reason);
                        self.disconnect_silent();
                    } else if self.is_in_game() {
                        // The play reader reports EOF after a clean disconnect too.
                        if self.disconnected_reason.is_none() {
                            self.disconnected_reason = Some(reason);
                        }
                        self.disconnect_silent();
                    }
                }
            }
        }
    }

    fn on_joined(&mut self, join: JoinInfo) {
        self.world_min_y = join.min_y;
        self.world_height = join.height.max(16);
        self.server_view_distance = join.view_distance;
        self.game_mode = join.game_mode;
        self.creative = join.game_mode == 1;
        self.health = 20.0;
        self.food = 20;
        self.dead = false;
        self.chunks.clear();
        self.versions.clear();
        self.gpu_versions.clear();
        self.dirty.clear();
        self.in_flight.clear();
        self.ready_uploads.clear();
        self.remote_players.clear();
        self.entities.clear();
        self.particles.clear();
        self.target_entity = None;
        self.camera_mode = 0;
        self.hand_main_rendered = None;
        self.hand_off_rendered = None;
        self.hand_main_equip = 0.0;
        self.prev_hand_main_equip = 0.0;
        self.hand_off_equip = 0.0;
        self.prev_hand_off_equip = 0.0;
        self.fov_multiplier = 1.0;
        self.prev_fov_multiplier = 1.0;
        self.last_sprinting_sent = false;
        self.last_sneaking_sent = false;
        self.ticks_left_to_double_tap_sprint = 0;
        self.last_forward_press_tick = -100;
        self.prev_forward_input = false;
        self.tick_counter = 0;
        self.armor_skins_uploaded.clear();
        self.villager_skins_uploaded.clear();
        self.variant_skins_uploaded.clear();
        self.player_infos.clear();
        self.skin_rx.clear();
        self.skin_requested.clear();
        self.pending_skin_uploads.clear();
        self.inventory.reset();
        self.player = Player::default();
        self.player.can_fly = self.creative;
        self.player.spawned = false;
        self.world_min_y = join.min_y;
        self.world_height = join.height;
        if !join.sound_events.is_empty() {
            self.sound_events = join.sound_events.clone();
        }
        if !join.resource_packs.is_empty() {
            let packs = join.resource_packs.clone();
            self.begin_config_pack_fetch(packs);
        }
        self.day_time_view = 2000.0;
        self.state = SessionState::InGame;
        {
            let mut b = self.bridge.lock().unwrap();
            b.mesh_ops.push(GpuMeshOp::Clear);
        }
        self.join = Some(join);
        self.chat.clear();
        self.clear_overlays();
        self.emit_chat(ChatKind::System, format!("Joined the game as {} - {}", self.settings.username, self.dimension_name()));
        // Send play-state client settings and brand.
        self.send_play_settings();
        let mut brand = Writer::new();
        brand.string("minecraft:brand").string("RustCraft");
        self.send_packet(play_c2s::CUSTOM_PAYLOAD, brand.into_inner());
        if self.creative {
            self.stock_default_hotbar();
        }
    }

    pub fn set_account(&mut self, account: Option<crate::mc::auth::Account>) {
        self.account = account;
    }

    /// Initialises the audio output (once). Safe if no output device is present.
    pub fn enable_audio(&mut self, data_dir: &std::path::Path) {
        self.data_dir = Some(data_dir.to_path_buf());
        if self.audio.is_none() {
            self.audio = Some(crate::audio::AudioEngine::new(data_dir.to_path_buf()));
        }
        // Apply any client resource packs enabled in settings before the first frame.
        self.reload_client_packs(false);
    }

    fn sync_audio_packs(&self) {
        let Some(audio) = &self.audio else { return };
        let packs: Vec<Vec<u8>> = self
            .client_pack_stack
            .iter()
            .chain(self.pack_stack.iter())
            .map(|p| p.2.clone())
            .collect();
        audio.set_pack_sources(packs);
    }

    /// Re-reads the enabled client resource packs from `<data dir>/resourcepacks` into
    /// `client_pack_stack`, requesting an asset reload if the set changed.
    pub fn reload_client_packs(&mut self, notify: bool) {
        let Some(dir) = self.data_dir.clone() else { return };
        let root = dir.join("resourcepacks");
        let mut new_stack: Vec<(String, String, Vec<u8>)> = Vec::new();
        for name in self.settings.client_resource_packs.clone() {
            let path = root.join(&name);
            let Some(bytes) = read_pack_bytes(&path) else {
                log::warn!("client resource pack '{name}' is missing or unreadable");
                continue;
            };
            let sha = pack_sha1_hex(&bytes);
            new_stack.push((name, sha, bytes));
        }
        let changed = new_stack.len() != self.client_pack_stack.len()
            || new_stack
                .iter()
                .zip(self.client_pack_stack.iter())
                .any(|(a, b)| a.0 != b.0 || a.1 != b.1);
        self.client_pack_stack = new_stack;
        if changed {
            self.request_assets_reload(if notify { PackCallback::Client } else { PackCallback::None });
        } else {
            self.sync_audio_packs();
        }
    }

    /// Applies the given client resource pack list from the Settings UI.
    pub fn apply_client_resource_packs(&mut self, names: Vec<String>) {
        self.settings.client_resource_packs = names;
        self.reload_client_packs(true);
    }

    // ------------------------------------------------------------------
    // Server resource packs: download + SHA-1 verify + cache + overlay assets
    // ------------------------------------------------------------------
    fn pack_cache_dir(&self) -> Option<std::path::PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("resourcepacks"))
    }

    fn fetch_resource_pack(cache_dir: Option<std::path::PathBuf>, url: &str, hash: &str) -> Result<Vec<u8>, String> {
        let hash_l = hash.trim().to_ascii_lowercase();
        let valid_hash = hash_l.len() == 40 && hash_l.chars().all(|c| c.is_ascii_hexdigit());
        let check = |bytes: &[u8]| -> bool {
            if !valid_hash {
                return true;
            }
            use sha1::{Digest, Sha1};
            let mut h = Sha1::new();
            h.update(bytes);
            let d: [u8; 20] = h.finalize().into();
            let mut s = String::with_capacity(40);
            for b in d {
                s.push_str(&format!("{b:02x}"));
            }
            s == hash_l
        };
        let cache_path = if valid_hash {
            cache_dir.map(|d| d.join(format!("{hash_l}.zip")))
        } else {
            None
        };
        if let Some(p) = &cache_path {
            if let Ok(bytes) = std::fs::read(p) {
                if check(&bytes) {
                    return Ok(bytes);
                }
            }
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build()
            .new_agent();
        let mut resp = agent.get(url).call().map_err(|e| format!("download failed: {e}"))?;
        if resp.status().as_u16() >= 400 {
            return Err(format!("HTTP {}", resp.status()));
        }
        let mut bytes: Vec<u8> = Vec::new();
        {
            use std::io::Read as _;
            resp.body_mut()
                .as_reader()
                .read_to_end(&mut bytes)
                .map_err(|e| format!("download read failed: {e}"))?;
        }
        if !check(&bytes) {
            return Err("SHA-1 hash mismatch".into());
        }
        if bytes.len() < 22 || &bytes[0..2] != b"PK" {
            return Err("download is not a zip archive".into());
        }
        if let Some(p) = &cache_path {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(p, &bytes);
        }
        Ok(bytes)
    }

    fn begin_config_pack_fetch(&mut self, packs: Vec<(String, String)>) {
        if packs.is_empty() {
            return;
        }
        self.emit_chat(ChatKind::System, format!("Downloading {} server resource pack(s)...", packs.len()));
        let (tx, rx) = std::sync::mpsc::channel();
        let cache = self.pack_cache_dir();
        std::thread::Builder::new()
            .name("rustcraft-pack-dl".into())
            .spawn(move || {
                let mut out = Vec::new();
                for (url, hash) in packs.iter() {
                    match Self::fetch_resource_pack(cache.clone(), url, hash) {
                        Ok(bytes) => out.push((url.clone(), hash.clone(), bytes)),
                        Err(e) => {
                            let _ = tx.send(Err(format!("{url}: {e}")));
                            return;
                        }
                    }
                }
                let _ = tx.send(Ok(out));
            })
            .ok();
        self.pack_rx.push((PackOrigin::Config, rx));
    }

    fn request_assets_reload(&mut self, cb: PackCallback) {
        self.reload_callbacks.push(cb);
        if self.assets_reload_rx.is_some() {
            self.reload_dirty = true;
            return;
        }
        self.start_assets_reload();
    }

    fn start_assets_reload(&mut self) {
        let overlays: Vec<Vec<u8>> = self
            .client_pack_stack
            .iter()
            .chain(self.pack_stack.iter())
            .map(|p| p.2.clone())
            .collect();
        self.sync_audio_packs();
        let jar = self.assets.jar_path.clone();
        let registry = self.registry.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.active_reload_callbacks = std::mem::take(&mut self.reload_callbacks);
        let _ = std::thread::Builder::new()
            .name("rustcraft-assets-reload".into())
            .spawn(move || {
                let r = Assets::load_with_overlays(&jar, overlays, &registry).map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            });
        self.assets_reload_rx = Some(rx);
    }

    fn install_reloaded_assets(&mut self, assets: Assets) {
        let new_assets = Arc::new(assets);
        let threads = self.pool.threads.max(1);
        let registry = self.registry.clone();
        self.assets = new_assets.clone();
        // Replacing the pool drops the old job sender, so the old workers exit after their
        // current chunk; new jobs are meshed against the new models/atlas.
        self.pool = MeshPool::new(new_assets.clone(), registry, threads);
        self.item_tiles.clear();
        self.next_item_tile = 0;
        self.item_tile_uploads.clear();
        self.mob_skins_uploaded.clear();
        self.villager_skins_uploaded.clear();
        self.variant_skins_uploaded.clear();
        self.in_flight.clear();
        self.ready_uploads.clear();
        self.dirty.clear();
        self.gpu_versions.clear();
        self.version_counter += 1;
        let v = self.version_counter;
        for pos in self.chunks.keys() {
            self.versions.insert(*pos, v);
            self.dirty.insert(*pos);
        }
        if let Ok(mut b) = self.bridge.lock() {
            b.mesh_ops.push(GpuMeshOp::Clear);
            b.atlas_reload = Some(new_assets.atlas_rgba.clone());
            b.world_items = None;
            b.hand_block = None;
        }
    }

    fn finish_pack_callback(&mut self, cb: PackCallback, ok: bool) {
        match cb {
            PackCallback::None => {}
            PackCallback::Config { count } => {
                if ok {
                    self.emit_chat(
                        ChatKind::System,
                        format!("Applied {count} server resource pack(s): textures, models, language and audio events reloaded."),
                    );
                } else {
                    self.emit_chat(ChatKind::System, "Server resource pack could not be applied (asset reload failed).".into());
                }
            }
            PackCallback::Push { uuid } => {
                let status = if ok { 0i32 } else { 2i32 };
                let mut w = Writer::new();
                w.uuid(uuid).varint(status);
                self.send_packet(play_c2s::RESOURCE_PACK, w.into_inner());
                if ok {
                    self.emit_chat(ChatKind::System, "Server resource pack loaded.".into());
                } else {
                    self.emit_chat(ChatKind::System, "Server resource pack failed to load.".into());
                }
            }
            PackCallback::Pop => {
                if ok {
                    self.emit_chat(ChatKind::System, "Server resource pack removed.".into());
                }
            }
            PackCallback::Client => {
                if ok {
                    let n = self.client_pack_stack.len();
                    self.emit_chat(
                        ChatKind::System,
                        format!("Client resource packs reloaded ({n} enabled): textures, models, language and sounds updated."),
                    );
                } else {
                    self.emit_chat(ChatKind::System, "Client resource packs failed to load.".into());
                }
            }
        }
    }

    fn poll_resource_packs(&mut self) {
        // Finished downloads from the background threads.
        if !self.pack_rx.is_empty() {
            let mut done: Vec<(usize, PackOrigin, Result<Vec<(String, String, Vec<u8>)>, String>)> = Vec::new();
            for (i, (origin, rx)) in self.pack_rx.iter().enumerate() {
                match rx.try_recv() {
                    Ok(res) => done.push((i, *origin, res)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => done.push((i, *origin, Err("download worker stopped".into()))),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
            for (i, origin, res) in done.into_iter().rev() {
                if i >= self.pack_rx.len() {
                    continue;
                }
                self.pack_rx.remove(i);
                match origin {
                    PackOrigin::Config => match res {
                        Ok(packs) => {
                            let count = packs.len();
                            let mut added = 0usize;
                            for p in packs {
                                // Replace an identical pack already in the stack instead of duplicating it.
                                if let Some(existing) = self.pack_stack.iter_mut().find(|e| e.1 == p.1 && !p.1.is_empty()) {
                                    *existing = p;
                                } else {
                                    self.pack_stack.push(p);
                                }
                                added += 1;
                            }
                            if added > 0 {
                                self.request_assets_reload(PackCallback::Config { count });
                            }
                        }
                        Err(e) => {
                            self.emit_chat(ChatKind::System, format!("Server resource pack download failed: {e}"));
                        }
                    },
                    PackOrigin::Push { uuid } => match res {
                        Ok(mut packs) if !packs.is_empty() => {
                            self.pack_stack.extend(packs.drain(..));
                            self.request_assets_reload(PackCallback::Push { uuid });
                        }
                        Ok(_) => {
                            let mut w = Writer::new();
                            w.uuid(uuid).varint(2);
                            self.send_packet(play_c2s::RESOURCE_PACK, w.into_inner());
                        }
                        Err(e) => {
                            self.emit_chat(ChatKind::System, format!("Server resource pack download failed: {e}"));
                            let mut w = Writer::new();
                            w.uuid(uuid).varint(2);
                            self.send_packet(play_c2s::RESOURCE_PACK, w.into_inner());
                        }
                    },
                }
            }
        }
        // Background asset rebuild.
        let mut finished: Option<Result<Assets, String>> = None;
        if let Some(rx) = &self.assets_reload_rx {
            match rx.try_recv() {
                Ok(r) => finished = Some(r),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => finished = Some(Err("asset rebuild worker stopped".into())),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = finished {
            self.assets_reload_rx = None;
            let ok = res.is_ok();
            match res {
                Ok(assets) => {
                    self.install_reloaded_assets(assets);
                    let layers = self.assets.layer_paths.len();
                    log::info!(
                    "assets reloaded with {} resource pack overlay(s) ({} client, {} server): {} atlas tiles",
                    self.client_pack_stack.len() + self.pack_stack.len(),
                    self.client_pack_stack.len(),
                    self.pack_stack.len(),
                    layers
                );
                }
                Err(e) => {
                    log::warn!("asset reload failed: {e}");
                    self.emit_chat(ChatKind::System, format!("Resource pack reload failed: {e}"));
                }
            }
            let cbs = std::mem::take(&mut self.active_reload_callbacks);
            for cb in cbs {
                self.finish_pack_callback(cb, ok);
            }
            if self.reload_dirty || !self.reload_callbacks.is_empty() {
                self.reload_dirty = false;
                self.start_assets_reload();
            }
        }
    }

    /// Reads a `Holder<SoundEvent>` body after its leading varint: 0 = inline sound event
    /// (resource location + optional fixed range), otherwise registry id + 1.
    fn read_sound_holder(&self, r: &mut Reader, holder: i32) -> anyhow::Result<Option<String>> {
        if holder > 0 {
            Ok(self
                .sound_events
                .get((holder - 1) as usize)
                .filter(|s| !s.is_empty())
                .cloned())
        } else {
            let name = r.string()?;
            if r.bool()? {
                let _ = r.f32()?;
            }
            Ok(Some(name))
        }
    }

    fn play_sound_at(&self, name: &str, volume: f32, pitch: f32, pos: Option<[f32; 3]>) {
        let Some(audio) = &self.audio else { return };
        if !audio.available || volume <= 0.0 || name.is_empty() {
            return;
        }
        let mut vol = volume;
        if let Some(p) = pos {
            let dx = p[0] - self.player.pos.x;
            let dy = p[1] - (self.player.pos.y + PLAYER_EYE);
            let dz = p[2] - self.player.pos.z;
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            let att = (1.0 - dist / 16.0).clamp(0.0, 1.0);
            if att <= 0.0 {
                return;
            }
            vol *= att;
        }
        vol *= self.settings.sound_volume.clamp(0.0, 1.0) * 1.6;
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        audio.play(short, vol, pitch);
    }

    /// Plays the vanilla UI button click (used for menu, settings and inventory clicks).
    pub fn play_ui_click(&mut self) {
        let pitch = 0.95 + self.rand_f() * 0.1;
        self.play_sound_at("ui.button.click", 0.25, pitch, None);
    }

    /// Builds the vanilla `block.<type>.<action>` event name for a block state, or None for air
    /// and fluids.
    fn block_sound_event(&self, state: u16, action: &str) -> Option<String> {
        if state == 0 {
            return None;
        }
        let name = self.registry.state_name(state as u32);
        if name.is_empty() || name.contains("air") || name.contains("water") || name.contains("lava") {
            return None;
        }
        Some(format!("block.{}.{action}", crate::audio::block_sound_type(name)))
    }

    fn play_block_sound(&self, state: u16, action: &str, volume: f32, pitch: f32, pos: [f32; 3]) {
        if let Some(ev) = self.block_sound_event(state, action) {
            self.play_sound_at(&ev, volume, pitch, Some(pos));
        }
    }

    fn entity_sound_pos(&self, entity_id: i32) -> Option<[f32; 3]> {
        if let Some(j) = &self.join {
            if j.entity_id == entity_id {
                return Some([self.player.pos.x, self.player.pos.y + PLAYER_EYE, self.player.pos.z]);
            }
        }
        self.remote_players
            .get(&entity_id)
            .map(|p| [(p.x as f32), (p.y as f32 + 1.2), (p.z as f32)])
    }

    fn clear_overlays(&mut self) {
        self.boss_bars.clear();
        self.sidebar_objective.clear();
        self.objectives.clear();
        self.scores.clear();
        self.teams.clear();
        self.player_teams.clear();
        self.title = TitleState::default();
    }

    pub fn dimension_name(&self) -> String {
        self.join.as_ref().map(|j| j.dimension_name.clone()).unwrap_or_else(|| "minecraft:overworld".into())
    }

    fn send_play_settings(&mut self) {
        let mut w = Writer::new();
        w.string("en_us")
            .i8(self.settings.base_render_distance.clamp(2, 16) as i8)
            .varint(0)
            .bool(true)
            .u8(0x7f)
            .varint(1)
            .bool(false)
            .bool(true);
        self.send_packet(play_c2s::CLIENT_INFORMATION, w.into_inner());
    }

    /// Called when the user changes render distance in the options UI.
    pub fn on_render_distance_changed(&mut self) {
        if self.is_in_game() {
            self.send_play_settings();
        }
        self.perf.sync_settings(&self.settings);
    }

    // ------------------------------------------------------------------
    // Clientbound play packets
    // ------------------------------------------------------------------
    fn handle_play_packet(&mut self, id: i32, data: &[u8]) {
        let mut r = Reader::new(data);
        let res: anyhow::Result<()> = (|| {
            match id {
                play_s2c::CHUNK_DATA => {
                    let decoded = decode_chunk_packet(data, self.world_min_y, self.world_height)?;
                    self.chunks_received += 1;
                    let (cx, cz) = (decoded.chunk.cx, decoded.chunk.cz);
                    self.block_entities
                        .retain(|p, _| !(p.0.div_euclid(16) == cx && p.2.div_euclid(16) == cz));
                    self.accept_chunk(decoded.chunk);
                    for (pos, sign) in decoded.signs {
                        self.block_entities.insert(pos, BlockEntity::Sign(sign));
                    }
                }
                play_s2c::UNLOAD_CHUNK => {
                    let cz = r.i32()?;
                    let cx = r.i32()?;
                    self.unload_chunk((cx, cz));
                }
                play_s2c::BLOCK_UPDATE => {
                    let pos = r.position()?;
                    let state = r.varint()?.clamp(0, u16::MAX as i32) as u16;
                    if let Some(p) = self.pending_place {
                        if p.x == pos.0 && p.y == pos.1 && p.z == pos.2 {
                            self.pending_place = None;
                        }
                    }
                    self.set_world_block(pos.0, pos.1, pos.2, state);
                }
                play_s2c::BLOCK_ENTITY_DATA => {
                    let pos = r.position()?;
                    let type_id = r.varint()?;
                    if type_id == 7 || type_id == 8 {
                        if let Ok(nbt) = parse_network_nbt(&mut r) {
                            let sign = crate::world::signs::parse_sign_nbt(&nbt, type_id == 8);
                            self.block_entities.insert(pos, BlockEntity::Sign(sign));
                        }
                    }
                }
                play_s2c::SECTION_BLOCKS_UPDATE => {
                    if let Ok(changes) = decode_section_blocks_update(data) {
                        self.apply_block_changes(changes);
                    }
                }
                play_s2c::PLAYER_POSITION => {
                    let mut x = r.f64()?;
                    let mut y = r.f64()?;
                    let mut z = r.f64()?;
                    let mut yaw = r.f32()? as f64;
                    let mut pitch = r.f32()? as f64;
                    let flags = r.u8()?;
                    let tp_id = r.varint()?;
                    let rel_x = flags & 0x01 != 0;
                    let rel_y = flags & 0x02 != 0;
                    let rel_z = flags & 0x04 != 0;
                    let (dx, dy, dz) = (x, y, z);
                    if rel_x {
                        x += self.player.pos.x as f64;
                    }
                    if rel_y {
                        y += self.player.pos.y as f64;
                    }
                    if rel_z {
                        z += self.player.pos.z as f64;
                    }
                    if flags & 0x08 != 0 {
                        // Relative yaw delta applies directly in either convention.
                        yaw += self.player.yaw as f64;
                    } else {
                        // Server yaw is 0 = +Z (south); this client's camera yaw is 0 = -Z (north).
                        yaw += 180.0;
                    }
                    if flags & 0x10 != 0 {
                        pitch += self.player.pitch as f64;
                    }
                    let new_pos = v3(x as f32, y as f32, z as f32);
                    // Vanilla PlayerPositionLookS2CPacket updates the interpolation start too:
                    // relative offsets shift prev_pos, absolute values snap it (teleport/respawn).
                    let prev = self.player.prev_pos;
                    self.player.pos = new_pos;
                    self.player.prev_pos = v3(
                        if rel_x { prev.x + dx as f32 } else { new_pos.x },
                        if rel_y { prev.y + dy as f32 } else { new_pos.y },
                        if rel_z { prev.z + dz as f32 } else { new_pos.z },
                    );
                    // Relative corrections preserve velocity like vanilla; absolute ones stop it.
                    let vel = self.player.vel;
                    self.player.vel = v3(
                        if rel_x { vel.x } else { 0.0 },
                        if rel_y { vel.y } else { 0.0 },
                        if rel_z { vel.z } else { 0.0 },
                    );
                    self.player.yaw = wrap_yaw(yaw as f32);
                    self.player.pitch = (pitch as f32).clamp(-90.0, 90.0);
                    if !self.player.spawned {
                        self.player.spawned = true;
                        self.player.prev_pos = self.player.pos;
                    }
                    self.last_pos_sent = self.player.pos;
                    self.last_yaw_pitch = (self.player.yaw, self.player.pitch);
                    let mut w = Writer::new();
                    w.varint(tp_id);
                    self.send_packet(play_c2s::TELEPORT_CONFIRM, w.into_inner());
                }
                play_s2c::SET_HEALTH => {
                    let prev = self.health;
                    self.health = r.f32()?;
                    self.food = r.varint()?;
                    let _sat = r.f32()?;
                    self.dead = self.health <= 0.0;
                    if self.health < prev - 0.01 {
                        let pitch = 0.9 + self.rand_f() * 0.2;
                        if self.health <= 0.0 && prev > 0.0 {
                            self.play_sound_at("entity.player.death", 0.8, pitch, None);
                        } else {
                            self.play_sound_at("entity.player.hurt", 0.75, pitch, None);
                        }
                    }
                }
                play_s2c::SET_EXPERIENCE => {
                    self.xp_bar = r.f32()?;
                    self.xp_level = r.varint()?;
                    let _total = r.varint()?;
                }
                play_s2c::SET_CARRIED_ITEM => {
                    let slot = r.i8()?;
                    if (0..9).contains(&slot) {
                        self.selected_slot = slot as usize;
                    }
                }
                play_s2c::PLAYER_ABILITIES => {
                    self.abilities_flags = r.i8()? as u8;
                    let _flying_speed = r.f32()?;
                    let _walking_speed = r.f32()?;
                    self.player.can_fly = self.abilities_flags & 0x04 != 0;
                    self.creative = self.abilities_flags & 0x08 != 0 || self.game_mode == 1;
                    if self.abilities_flags & 0x02 != 0 {
                        self.player.flying = true;
                    }
                    if self.creative && self.hotbar.iter().all(|h| h.is_none()) {
                        self.stock_default_hotbar();
                    }
                }
                play_s2c::GAME_EVENT => {
                    let reason = r.u8()?;
                    let value = r.f32()?;
                    if reason == 8 {
                        self.thunder_level = value.max(0.0);
                    }
                    if reason == 3 {
                        self.game_mode = value as u8;
                        self.creative = self.game_mode == 1;
                        self.player.can_fly = self.creative;
                        if !self.player.can_fly {
                            self.player.flying = false;
                        } else if self.hotbar.iter().all(|h| h.is_none()) {
                            self.stock_default_hotbar();
                        }
                    }
                }
                play_s2c::SET_TIME => {
                    self.world_age = r.i64()?;
                    // When doDaylightCycle is false the server negates timeOfDay to signal a frozen clock.
                    let t = r.i64()?;
                    self.day_time = if t < 0 { (-t).max(0) } else { t };
                    self.time_offset = self.world_age as f64 - self.anim_clock;
                    if self.time_seconds < 0.5 {
                        self.day_time_view = self.day_time as f32;
                    }
                }
                play_s2c::SET_CHUNK_CACHE_CENTER => {
                    let x = r.varint()?;
                    let z = r.varint()?;
                    self.server_center = (x, z);
                }
                play_s2c::SET_CHUNK_CACHE_RADIUS => {
                    let d = r.varint()?;
                    self.server_view_distance = d.clamp(2, 32);
                }
                play_s2c::SYSTEM_CHAT => {
                    let nbt = parse_network_nbt(&mut r)?;
                    let overlay = r.bool().unwrap_or(false);
                    let text = component_text_lang(&nbt, &self.assets.lang);
                    if overlay {
                        self.action_bar = crate::mc::status::strip_formatting(&text);
                        self.action_bar_age = 0.0;
                    } else {
                        self.emit_chat(ChatKind::System, text);
                    }
                }
                play_s2c::RESOURCE_PACK_PUSH => {
                    let uuid = r.uuid()?;
                    let url = r.string()?;
                    let hash = r.string()?;
                    let required = r.bool()?;
                    if r.bool()? {
                        let _ = parse_network_nbt(&mut r);
                    }
                    log::info!(
                        "server resource pack pushed ({}{}); downloading in the background",
                        if required { "required, " } else { "" },
                        url
                    );
                    // Status 3 = accepted; status 0 (loaded) or 2 (failed) follows once the pack
                    // has been downloaded, verified and layered into the asset set.
                    let mut w = Writer::new();
                    w.uuid(uuid).varint(3);
                    self.send_packet(play_c2s::RESOURCE_PACK, w.into_inner());
                    let (tx, rx) = std::sync::mpsc::channel();
                    let cache = self.pack_cache_dir();
                    let url2 = url.clone();
                    let hash2 = hash.clone();
                    let _ = std::thread::Builder::new()
                        .name("rustcraft-pack-dl".into())
                        .spawn(move || {
                            let res = Self::fetch_resource_pack(cache, &url2, &hash2).map(|b| vec![(url2, hash2, b)]);
                            let _ = tx.send(res);
                        });
                    self.pack_rx.push((PackOrigin::Push { uuid }, rx));
                }
                play_s2c::RESOURCE_PACK_POP => {
                    if self.pack_stack.pop().is_some() {
                        log::info!("server resource pack popped; rebuilding assets");
                        self.request_assets_reload(PackCallback::Pop);
                    }
                }
                play_s2c::ACTION_BAR => {
                    let nbt = parse_network_nbt(&mut r)?;
                    self.action_bar = crate::mc::status::strip_formatting(&component_text_lang(&nbt, &self.assets.lang));
                    self.action_bar_age = 0.0;
                }
                play_s2c::TAB_LIST => {
                    let header = parse_network_nbt(&mut r).map(|n| component_text_lang(&n, &self.assets.lang)).unwrap_or_default();
                    let footer = parse_network_nbt(&mut r).map(|n| component_text_lang(&n, &self.assets.lang)).unwrap_or_default();
                    self.tab_header = crate::mc::status::strip_formatting(&header);
                    self.tab_footer = crate::mc::status::strip_formatting(&footer);
                }
                play_s2c::BOSS_BAR => {
                    let uuid = r.uuid()?;
                    let action = r.varint()?;
                    match action {
                        0 => {
                            let title = parse_network_nbt(&mut r)
                                .map(|n| crate::mc::status::strip_formatting(&component_text_lang(&n, &self.assets.lang)))
                                .unwrap_or_default();
                            let health = r.f32()?;
                            let color = r.varint()?;
                            let overlay = r.varint()?;
                            let flags = r.u8()?;
                            let bar = BossBar { title, health, color, overlay, flags };
                            if let Some(e) = self.boss_bars.iter_mut().find(|(k, _)| *k == uuid) {
                                e.1 = bar;
                            } else {
                                self.boss_bars.push((uuid, bar));
                            }
                        }
                        1 => self.boss_bars.retain(|(k, _)| *k != uuid),
                        2 => {
                            let health = r.f32()?;
                            if let Some((_, b)) = self.boss_bars.iter_mut().find(|(k, _)| *k == uuid) {
                                b.health = health;
                            }
                        }
                        3 => {
                            let title = parse_network_nbt(&mut r)
                                .map(|n| crate::mc::status::strip_formatting(&component_text_lang(&n, &self.assets.lang)))
                                .unwrap_or_default();
                            if let Some((_, b)) = self.boss_bars.iter_mut().find(|(k, _)| *k == uuid) {
                                b.title = title;
                            }
                        }
                        4 => {
                            let color = r.varint()?;
                            let overlay = r.varint()?;
                            if let Some((_, b)) = self.boss_bars.iter_mut().find(|(k, _)| *k == uuid) {
                                b.color = color;
                                b.overlay = overlay;
                            }
                        }
                        5 => {
                            let flags = r.u8()?;
                            if let Some((_, b)) = self.boss_bars.iter_mut().find(|(k, _)| *k == uuid) {
                                b.flags = flags;
                            }
                        }
                        _ => {}
                    }
                }
                play_s2c::SCOREBOARD_DISPLAY_OBJECTIVE => {
                    let pos = r.varint()?;
                    let name = r.string()?;
                    if pos == 1 {
                        self.sidebar_objective = name;
                    }
                }
                play_s2c::SCOREBOARD_OBJECTIVE => {
                    let name = r.string()?;
                    let action = r.i8()?;
                    if action == 0 || action == 2 {
                        let display_name = parse_network_nbt(&mut r)
                            .map(|n| crate::mc::status::strip_formatting(&component_text_lang(&n, &self.assets.lang)))
                            .unwrap_or_default();
                        let _render_type = r.varint()?;
                        // Optional number format: bool + varint kind (+ chat style NBT for styled/fixed).
                        if r.bool()? {
                            let kind = r.varint()?;
                            if kind == 1 || kind == 2 {
                                let _ = skip_network_nbt(&mut r);
                            }
                        }
                        self.objectives.insert(name, Objective { display_name });
                    } else if action == 1 {
                        self.objectives.remove(&name);
                        self.scores.remove(&name);
                        if self.sidebar_objective == name {
                            self.sidebar_objective.clear();
                        }
                    }
                }
                play_s2c::SCOREBOARD_SCORE => {
                    let holder = r.string()?;
                    let objective = r.string()?;
                    let value = r.varint()?;
                    // Optional display name override (ignored: holder is shown).
                    if r.bool()? {
                        let _ = skip_network_nbt(&mut r);
                    }
                    // Optional number format.
                    if r.bool()? {
                        let kind = r.varint()?;
                        if kind == 1 || kind == 2 {
                            let _ = skip_network_nbt(&mut r);
                        }
                    }
                    self.scores.entry(objective).or_default().insert(holder, value);
                }
                play_s2c::RESET_SCORE => {
                    let holder = r.string()?;
                    if r.bool()? {
                        let objective = r.string()?;
                        if let Some(m) = self.scores.get_mut(&objective) {
                            m.remove(&holder);
                        }
                    } else {
                        for m in self.scores.values_mut() {
                            m.remove(&holder);
                        }
                    }
                }
                play_s2c::TEAMS => {
                    let team_name = r.string()?;
                    let mode = r.i8()?;
                    match mode {
                        0 | 2 => {
                            let display_name = parse_network_nbt(&mut r)
                                .map(|n| crate::mc::status::strip_formatting(&component_text_lang(&n, &self.assets.lang)))
                                .unwrap_or_default();
                            let _friendly = r.i8()?;
                            let _name_tag_visibility = r.string()?;
                            let _collision = r.string()?;
                            let color = r.varint()?;
                            let prefix = parse_network_nbt(&mut r)
                                .map(|n| crate::mc::status::strip_formatting(&component_text_lang(&n, &self.assets.lang)))
                                .unwrap_or_default();
                            let suffix = parse_network_nbt(&mut r)
                                .map(|n| crate::mc::status::strip_formatting(&component_text_lang(&n, &self.assets.lang)))
                                .unwrap_or_default();
                            let entry = self.teams.entry(team_name).or_default();
                            entry.display_name = display_name;
                            entry.color = color;
                            entry.prefix = prefix;
                            entry.suffix = suffix;
                        }
                        1 => {
                            if let Some(t) = self.teams.remove(&team_name) {
                                for m in t.members {
                                    self.player_teams.remove(&m);
                                }
                            }
                        }
                        3 | 4 => {
                            let count = r.varint()?;
                            for _ in 0..count.max(0) {
                                let p = r.string()?;
                                if mode == 3 {
                                    self.player_teams.insert(p.clone(), team_name.clone());
                                    let t = self.teams.entry(team_name.clone()).or_default();
                                    if !t.members.contains(&p) {
                                        t.members.push(p);
                                    }
                                } else {
                                    self.player_teams.remove(&p);
                                    if let Some(t) = self.teams.get_mut(&team_name) {
                                        t.members.retain(|m| m != &p);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                play_s2c::SET_TITLE_TEXT => {
                    let text = parse_network_nbt(&mut r).map(|n| component_text_lang(&n, &self.assets.lang)).unwrap_or_default();
                    self.title.text = crate::mc::status::strip_formatting(&text);
                    self.title.text_age = Some(self.time_seconds);
                }
                play_s2c::SET_TITLE_SUBTITLE => {
                    let text = parse_network_nbt(&mut r).map(|n| component_text_lang(&n, &self.assets.lang)).unwrap_or_default();
                    self.title.subtitle = crate::mc::status::strip_formatting(&text);
                    self.title.subtitle_age = Some(self.time_seconds);
                }
                play_s2c::SET_TITLE_TIME => {
                    let fade_in = r.i32()?;
                    let stay = r.i32()?;
                    let fade_out = r.i32()?;
                    self.title.fade_in = fade_in.max(0) as f32 / 20.0;
                    self.title.stay = stay.max(0) as f32 / 20.0;
                    self.title.fade_out = fade_out.max(0) as f32 / 20.0;
                }
                play_s2c::CLEAR_TITLES => {
                    let reset = r.bool()?;
                    self.title.clear(reset);
                }
                play_s2c::PLAYER_CHAT => {
                    // Only the prefix is needed for chat display; trailing signature data is ignored.
                    let sender = r.uuid().unwrap_or(0);
                    let _index = r.varint().unwrap_or(0);
                    if r.bool().unwrap_or(false) {
                        let _ = r.bytes(256);
                    }
                    let message = r.string().unwrap_or_default();
                    let name = self
                        .player_infos
                        .get(&sender)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| read_uuid_string(sender));
                    self.emit_chat(ChatKind::Chat, format!("<{name}> {message}"));
                }
                play_s2c::DISCONNECT => {
                    let reason = parse_network_nbt(&mut r)
                        .map(|n| component_text_lang(&n, &self.assets.lang))
                        .unwrap_or_else(|_| "Disconnected by server".into());
                    self.disconnected_reason = Some(crate::mc::status::strip_formatting(&reason));
                    self.disconnect_silent();
                }
                play_s2c::PLAYER_INFO_UPDATE => {
                    let actions = r.u8()?;
                    let n = r.varint()?;
                    for _ in 0..n.max(0) {
                        let uuid = r.uuid()?;
                        let mut fetch_skin = false;
                        let info = self.player_infos.entry(uuid).or_insert_with(|| PlayerInfo {
                            uuid,
                            ..Default::default()
                        });
                        if actions & 0x01 != 0 {
                            info.name = r.string()?;
                            let props = r.varint()?;
                            for _ in 0..props.max(0) {
                                let pname = r.string()?;
                                let pvalue = r.string()?;
                                if r.bool()? {
                                    let _ = r.string()?;
                                }
                                if pname == "textures" {
                                    if let Some((url, slim)) = parse_textures_property(&pvalue) {
                                        if info.skin_url.as_deref() != Some(url.as_str()) {
                                            info.skin_url = Some(url);
                                            self.skin_requested.remove(&uuid);
                                        }
                                        info.slim = slim;
                                    }
                                }
                            }
                            fetch_skin = true;
                        }
                        if actions & 0x02 != 0 {
                            if r.bool()? {
                                let _ = r.uuid()?;
                                let _ = r.i64()?;
                                let _ = r.byte_array()?;
                                let _ = r.byte_array()?;
                            }
                        }
                        if actions & 0x04 != 0 {
                            info.game_mode = r.varint()?;
                        }
                        if actions & 0x08 != 0 {
                            info.listed = r.bool()?;
                        }
                        if actions & 0x10 != 0 {
                            info.latency = r.varint()?;
                        }
                        if actions & 0x20 != 0 {
                            if r.bool()? {
                                let _ = ib_skip_nbt(&mut r);
                            }
                        }
                        if fetch_skin {
                            self.try_fetch_skin(uuid);
                        }
                    }
                }
                play_s2c::PLAYER_INFO_REMOVE => {
                    let n = r.varint()?;
                    for _ in 0..n.max(0) {
                        let uuid = r.uuid()?;
                        self.player_infos.remove(&uuid);
                    }
                }
                play_s2c::ADD_ENTITY => {
                    let eid = r.varint()?;
                    let uuid = r.uuid()?;
                    let etype = r.varint()?;
                    let x = r.f64()?;
                    let y = r.f64()?;
                    let z = r.f64()?;
                    let pitch = f32_from_angle(r.i8()?);
                    let yaw = f32_from_angle(r.i8()?);
                    let head_yaw = f32_from_angle(r.i8()?);
                    let data = r.varint()?;
                    let _vx = r.i16()?;
                    let _vy = r.i16()?;
                    let _vz = r.i16()?;
                    let self_uuid = self.join.as_ref().map(|j| j.uuid).unwrap_or(0);
                    if etype == 128 && uuid != self_uuid {
                        let info = self.player_infos.get(&uuid);
                        let name = info.map(|p| p.name.clone()).unwrap_or_else(|| read_uuid_string(uuid));
                        let slim = info.map(|p| p.slim).unwrap_or(false);
                        self.remote_players.insert(
                            eid,
                            RemotePlayer {
                                uuid,
                                name,
                                x,
                                y,
                                z,
                                prev_x: x,
                                prev_y: y,
                                prev_z: z,
                                target_x: x,
                                target_y: y,
                                target_z: z,
                                yaw,
                                pitch,
                                head_yaw,
                                prev_yaw: yaw,
                                prev_pitch: pitch,
                                prev_head_yaw: head_yaw,
                                target_yaw: yaw,
                                target_pitch: pitch,
                                target_head_yaw: head_yaw,
                                slim,
                                ..Default::default()
                            },
                        );
                        self.try_fetch_skin(uuid);
                    } else {
                        // Non-player entity (dropped items, mobs, projectiles...): tracked so item
                        // stacks can be rendered and future mob models have positions/velocities.
                        self.entities.insert(
                            eid,
                            WorldEntity {
                                id: eid,
                                type_id: etype,
                                uuid,
                                x,
                                y,
                                z,
                                prev_x: x,
                                prev_y: y,
                                prev_z: z,
                                target_x: x,
                                target_y: y,
                                target_z: z,
                                yaw,
                                pitch,
                                head_yaw,
                                prev_yaw: yaw,
                                prev_pitch: pitch,
                                prev_head_yaw: head_yaw,
                                target_yaw: yaw,
                                target_pitch: pitch,
                                target_head_yaw: head_yaw,
                                vx: _vx as f64 / 8000.0,
                                vy: _vy as f64 / 8000.0,
                                vz: _vz as f64 / 8000.0,
                                data,
                                ..Default::default()
                            },
                        );
                    }
                }
                play_s2c::ADD_EXPERIENCE_ORB => {
                    let eid = r.varint()?;
                    let x = r.f64()?;
                    let y = r.f64()?;
                    let z = r.f64()?;
                    let _count = r.i16()?;
                    self.entities.insert(eid, WorldEntity { id: eid, x, y, z, prev_x: x, prev_y: y, prev_z: z, target_x: x, target_y: y, target_z: z, orb: true, ..Default::default() });
                }
                play_s2c::ENTITY_ANIMATION => {
                    let eid = r.varint()?;
                    let _anim = r.u8()?;
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.swing = 0.3;
                    }
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        p.swing = 0.3;
                    }
                }
                play_s2c::ENTITY_EVENT => {
                    // 1.21.1: entity id (int) + event id (byte); the old data int was removed.
                    let eid = r.i32()?;
                    let event = r.u8()?;
                    match event {
                        2 => {
                            // hurt
                            if let Some(e) = self.entities.get_mut(&eid) {
                                e.hurt = 0.35;
                            }
                            if let Some(p) = self.remote_players.get_mut(&eid) {
                                p.hurt = 0.35;
                            }
                        }
                        3 => {
                            // death animation
                            if let Some(e) = self.entities.get_mut(&eid) {
                                e.dying = true;
                                e.death_t = 0.0;
                            }
                        }
                        // All other status events are queued for the per-entity animation state
                        // machines (warden/ravager/golem attacks, sheep grazing, armor stand hit,
                        // squid thrust reset, armadillo peek, ...).
                        _ => {
                            if let Some(e) = self.entities.get_mut(&eid) {
                                e.anim.events.push(event);
                            }
                        }
                    }
                }
                play_s2c::HURT_ANIMATION => {
                    let eid = r.varint()?;
                    let _yaw = r.f32()?;
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.hurt = 0.35;
                    }
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        p.hurt = 0.35;
                    }
                }
                play_s2c::SET_EQUIPMENT => {
                    // Vanilla layout (1.21.1): entity id VarInt followed by (slot Byte, item stack)
                    // entries. The low 7 bits of the slot byte are the EquipmentSlot ordinal; the
                    // high bit (0x80) is set when another entry follows, and the last entry has it
                    // cleared.
                    let eid = r.varint()?;
                    let mut eq: [Option<(i32, i32)>; 6] = [None; 6];
                    let mut present = [false; 6];
                    let mut guard = 0;
                    while r.remaining() > 0 && guard < 16 {
                        guard += 1;
                        let b = r.u8()?;
                        let slot = (b & 0x7F) as usize;
                        let raw = crate::mc::slot::read_slot_raw(&mut r)?;
                        if slot < 6 {
                            present[slot] = true;
                            eq[slot] = raw.item.map(|it| (it.item_id, it.count));
                        }
                        if b & 0x80 == 0 {
                            break;
                        }
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        for s in 0..6 {
                            if present[s] {
                                e.equip[s] = eq[s];
                            }
                        }
                    }
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        for s in 0..6 {
                            if present[s] {
                                p.equip[s] = eq[s];
                            }
                        }
                    }
                }
                play_s2c::TAKE_ITEM_ENTITY => {
                    let item_eid = r.varint()?;
                    let _collector = r.varint()?;
                    let _count = r.varint()?;
                    // The server sends remove_entities right after; hide it immediately for a
                    // snappier pickup.
                    self.entities.remove(&item_eid);
                }
                play_s2c::LEVEL_PARTICLES => {
                    if let Err(e) = self.handle_level_particles(&mut r) {
                        log::debug!("level_particles parse failed: {e:#}");
                    }
                }
                play_s2c::SET_ENTITY_DATA => {
                    let eid = r.varint()?;
                    let mut sneaking: Option<bool> = None;
                    let mut slot_item: Option<crate::mc::slot::SlotItem> = None;
                    let mut slot_extras = crate::mc::slot::SlotExtras::default();
                    let mut size_varint: Option<i32> = None;
                    let mut villager_data: Option<(i32, i32)> = None;
                    let mut mbytes: Vec<(u8, u8)> = Vec::new();
                    let mut mints: Vec<(u8, i32)> = Vec::new();
                    let mut mlongs: Vec<(u8, i64)> = Vec::new();
                    let mut mstrs: Vec<(u8, String)> = Vec::new();
                    let mut mfloats: Vec<(u8, [f32; 3])> = Vec::new();
                    let mut health_meta: Option<f32> = None;
                    let mut guard = 0;
                    while r.remaining() > 0 && guard < 64 {
                        guard += 1;
                        let index = r.u8()?;
                        if index == 0xFF {
                            break;
                        }
                        let ty = r.varint()?;
                        match ty {
                            0 => {
                                // byte (entity flags at index 0)
                                let v = r.u8()?;
                                mbytes.push((index, v));
                                if index == 0 {
                                    sneaking = Some(v & 0x02 != 0);
                                }
                            }
                            1 | 12 | 14 | 15 | 17 => {
                                let v = r.varint()?;
                                mints.push((index, v));
                                if index == 16 && ty == 1 {
                                    // Slime / magma cube size.
                                    size_varint = Some(v);
                                }
                            }
                            2 => {
                                // var-long (e.g. camel LAST_POSE_TICK)
                                mlongs.push((index, r.varlong()?));
                            }
                            3 => {
                                let v = r.f32()?;
                                // LivingEntity.HEALTH is tracked index 9 (after Entity's 8 fields +
                                // LIVING_FLAGS). Only health is sent as a bare float on living mobs.
                                if index == 9 {
                                    health_meta = Some(v);
                                }
                            }
                            4 => {
                                mstrs.push((index, r.string()?));
                            }
                            5 => {
                                let _ = skip_network_nbt(&mut r);
                            }
                            6 => {
                                if r.bool()? {
                                    let _ = skip_network_nbt(&mut r);
                                }
                            }
                            7 => {
                                match crate::mc::slot::read_slot_raw(&mut r) {
                                    Ok(sd) => {
                                        // Slot-typed entity metadata (e.g. an item entity's stack).
                                        if sd.item.is_some() {
                                            slot_item = sd.item;
                                            slot_extras = sd.extras;
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                            8 => {
                                let v = r.bool()?;
                                mbytes.push((index, v as u8));
                            }
                            9 => {
                                let a = r.f32()?;
                                let b = r.f32()?;
                                let c = r.f32()?;
                                mfloats.push((index, [a, b, c]));
                            }
                            10 => {
                                let _ = r.i64()?;
                            }
                            11 => {
                                if r.bool()? {
                                    let _ = r.i64()?;
                                }
                            }
                            13 => {
                                if r.bool()? {
                                    let _ = r.uuid()?;
                                }
                            }
                            16 => {
                                let _ = skip_network_nbt(&mut r);
                            }
                            19 => {
                                // villager data: type, profession, level
                                let vt = r.varint()?;
                                let vp = r.varint()?;
                                let _ = r.varint()?;
                                villager_data = Some((vt, vp));
                            }
                            20 => {
                                // optional varint: encoded as value + 1 (0 = empty)
                                let raw = r.varint()?;
                                if raw != 0 {
                                    mints.push((index, raw - 1));
                                }
                            }
                            t if t >= 21 && t <= 40 => {
                                let v = r.varint()?;
                                mints.push((index, v));
                            }
                            _ => break,
                        }
                    }
                    if let Some(s) = sneaking {
                        if let Some(p) = self.remote_players.get_mut(&eid) {
                            p.sneaking = s;
                        }
                    }
                    if let Some(item) = slot_item {
                        let ty_name = self
                            .entities
                            .get(&eid)
                            .map(|e| self.entity_type_name(e.type_id).to_string())
                            .unwrap_or_default();
                        let is_item_entity = matches!(ty_name.as_str(), "minecraft:item" | "item");
                        if is_item_entity {
                            if let Some(e) = self.entities.get_mut(&eid) {
                                e.item = Some(item);
                                e.item_extras = slot_extras.clone();
                            }
                        } else if let Some(e) = self.entities.get_mut(&eid) {
                            // Other slot-bearing entities (item frames, etc.) keep their item.
                            e.item = Some(item);
                            e.item_extras = slot_extras.clone();
                        }
                    }
                    if let Some(sz) = size_varint {
                        if let Some(e) = self.entities.get_mut(&eid) {
                            e.variant = sz.max(1) as f32;
                        }
                    }
                    if let Some((vt, vp)) = villager_data {
                        if let Some(e) = self.entities.get_mut(&eid) {
                            e.vtype = vt;
                            e.vprof = vp;
                        }
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        if let Some(h) = health_meta {
                            e.health = h;
                        }
                        for (i, v) in mbytes {
                            if let Some(slot) = e.mbytes.iter_mut().find(|(idx, _)| *idx == i) {
                                slot.1 = v;
                            } else {
                                e.mbytes.push((i, v));
                            }
                        }
                        for (i, v) in mints {
                            if let Some(slot) = e.mints.iter_mut().find(|(idx, _)| *idx == i) {
                                slot.1 = v;
                            } else {
                                e.mints.push((i, v));
                            }
                        }
                        for (i, v) in mlongs {
                            if let Some(slot) = e.mlongs.iter_mut().find(|(idx, _)| *idx == i) {
                                slot.1 = v;
                            } else {
                                e.mlongs.push((i, v));
                            }
                        }
                        for (i, v) in mstrs {
                            if let Some(slot) = e.mstrs.iter_mut().find(|(idx, _)| *idx == i) {
                                slot.1 = v;
                            } else {
                                e.mstrs.push((i, v));
                            }
                        }
                        for (i, v) in mfloats {
                            if let Some(slot) = e.mfloats.iter_mut().find(|(idx, _)| *idx == i) {
                                slot.1 = v;
                            } else {
                                e.mfloats.push((i, v));
                            }
                        }
                    }
                }
                play_s2c::REMOVE_ENTITIES => {
                    let n = r.varint()?;
                    for _ in 0..n.max(0) {
                        let eid = r.varint()?;
                        self.remote_players.remove(&eid);
                        self.entities.remove(&eid);
                    }
                }
                play_s2c::TELEPORT_ENTITY => {
                    let eid = r.varint()?;
                    let x = r.f64()?;
                    let y = r.f64()?;
                    let z = r.f64()?;
                    let yaw = f32_from_angle(r.i8()?);
                    let pitch = f32_from_angle(r.i8()?);
                    let on_ground = r.bool()?;
                    // Vanilla tracks living entities toward the latest server target over 3
                    // ticks (bodyTrackingIncrements = 3); huge jumps snap immediately.
                    let big = |cx: f64, cy: f64, cz: f64| {
                        let ddx = x - cx;
                        let ddy = y - cy;
                        let ddz = z - cz;
                        ddx * ddx + ddy * ddy + ddz * ddz > 256.0
                    };
                    let is_item = self.entity_is_item(eid);
                    let ent_steps = self.entity_tracking_steps(eid);
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        if big(p.x, p.y, p.z) {
                            p.x = x;
                            p.y = y;
                            p.z = z;
                            p.prev_x = x;
                            p.prev_y = y;
                            p.prev_z = z;
                            p.yaw = yaw;
                            p.pitch = pitch;
                            p.prev_yaw = yaw;
                            p.prev_pitch = pitch;
                            p.body_steps = 0;
                        } else {
                            p.target_x = x;
                            p.target_y = y;
                            p.target_z = z;
                            p.target_yaw = yaw;
                            p.target_pitch = pitch;
                            p.body_steps = 3;
                        }
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        if is_item {
                            e.x = x;
                            e.y = y;
                            e.z = z;
                            e.prev_x = x;
                            e.prev_y = y;
                            e.prev_z = z;
                            e.target_x = x;
                            e.target_y = y;
                            e.target_z = z;
                            e.yaw = yaw;
                            e.pitch = pitch;
                            e.prev_yaw = yaw;
                            e.prev_pitch = pitch;
                            e.body_steps = 0;
                        } else if big(e.x, e.y, e.z) {
                            e.x = x;
                            e.y = y;
                            e.z = z;
                            e.prev_x = x;
                            e.prev_y = y;
                            e.prev_z = z;
                            e.yaw = yaw;
                            e.pitch = pitch;
                            e.prev_yaw = yaw;
                            e.prev_pitch = pitch;
                            e.body_steps = 0;
                        } else {
                            e.target_x = x;
                            e.target_y = y;
                            e.target_z = z;
                            e.target_yaw = yaw;
                            e.target_pitch = pitch;
                            e.body_steps = ent_steps;
                        }
                        e.on_ground = on_ground;
                    }
                }
                play_s2c::MOVE_ENTITY_POS => {
                    let eid = r.varint()?;
                    let dx = r.i16()? as f64 / 4096.0;
                    let dy = r.i16()? as f64 / 4096.0;
                    let dz = r.i16()? as f64 / 4096.0;
                    let g = r.bool()?;
                    let ent_steps = self.entity_tracking_steps(eid);
                    let is_item = self.entity_is_item(eid);
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        p.target_x += dx;
                        p.target_y += dy;
                        p.target_z += dz;
                        p.body_steps = 3;
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.target_x += dx;
                        e.target_y += dy;
                        e.target_z += dz;
                        if is_item {
                            // Item entities are simulated locally (ItemEntity.tick); the server
                            // syncs their position only every 20 ticks, which snaps us back.
                            e.x = e.target_x;
                            e.y = e.target_y;
                            e.z = e.target_z;
                        } else {
                            e.body_steps = ent_steps;
                        }
                        e.on_ground = g;
                    }
                }
                play_s2c::MOVE_ENTITY_POS_ROT => {
                    let eid = r.varint()?;
                    let dx = r.i16()? as f64 / 4096.0;
                    let dy = r.i16()? as f64 / 4096.0;
                    let dz = r.i16()? as f64 / 4096.0;
                    let yaw = f32_from_angle(r.i8()?);
                    let pitch = f32_from_angle(r.i8()?);
                    let g = r.bool()?;
                    let ent_steps = self.entity_tracking_steps(eid);
                    let is_item = self.entity_is_item(eid);
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        p.target_x += dx;
                        p.target_y += dy;
                        p.target_z += dz;
                        p.target_yaw = yaw;
                        p.target_pitch = pitch;
                        p.body_steps = 3;
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.target_x += dx;
                        e.target_y += dy;
                        e.target_z += dz;
                        e.target_yaw = yaw;
                        e.target_pitch = pitch;
                        if is_item {
                            e.x = e.target_x;
                            e.y = e.target_y;
                            e.z = e.target_z;
                            e.yaw = yaw;
                            e.pitch = pitch;
                            e.prev_yaw = yaw;
                            e.prev_pitch = pitch;
                        } else {
                            e.body_steps = ent_steps;
                        }
                        e.on_ground = g;
                    }
                }
                play_s2c::MOVE_ENTITY_ROT => {
                    let eid = r.varint()?;
                    let yaw = f32_from_angle(r.i8()?);
                    let pitch = f32_from_angle(r.i8()?);
                    let g = r.bool()?;
                    let ent_steps = self.entity_tracking_steps(eid);
                    let is_item = self.entity_is_item(eid);
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        p.target_yaw = yaw;
                        p.target_pitch = pitch;
                        p.body_steps = 3;
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.target_yaw = yaw;
                        e.target_pitch = pitch;
                        if is_item {
                            e.yaw = yaw;
                            e.pitch = pitch;
                            e.prev_yaw = yaw;
                            e.prev_pitch = pitch;
                        } else {
                            e.body_steps = ent_steps;
                        }
                        e.on_ground = g;
                    }
                }
                play_s2c::ENTITY_HEAD_ROTATION => {
                    let eid = r.varint()?;
                    let hy = f32_from_angle(r.i8()?);
                    if let Some(p) = self.remote_players.get_mut(&eid) {
                        p.target_head_yaw = hy;
                        p.head_steps = 3;
                    }
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.target_head_yaw = hy;
                        e.head_steps = 3;
                    }
                }
                play_s2c::SET_ENTITY_MOTION => {
                    let eid = r.varint()?;
                    let vx = r.i16()? as f64 / 8000.0;
                    let vy = r.i16()? as f64 / 8000.0;
                    let vz = r.i16()? as f64 / 8000.0;
                    if let Some(e) = self.entities.get_mut(&eid) {
                        e.vx = vx;
                        e.vy = vy;
                        e.vz = vz;
                    }
                }
                play_s2c::SOUND_EFFECT => {
                    let holder = r.varint()?;
                    let sound = self.read_sound_holder(&mut r, holder)?;
                    let _category = r.varint()?;
                    let x = r.i32()? as f32 / 8.0;
                    let y = r.i32()? as f32 / 8.0;
                    let z = r.i32()? as f32 / 8.0;
                    let volume = r.f32()?;
                    let pitch = r.f32()?;
                    let _seed = r.i64()?;
                    if let Some(name) = sound {
                        self.play_sound_at(&name, volume, pitch, Some([x, y, z]));
                    }
                }
                play_s2c::ENTITY_SOUND_EFFECT => {
                    let holder = r.varint()?;
                    let sound = self.read_sound_holder(&mut r, holder)?;
                    let _category = r.varint()?;
                    let entity_id = r.varint()?;
                    let volume = r.f32()?;
                    let pitch = r.f32()?;
                    let _seed = r.i64()?;
                    let pos = self.entity_sound_pos(entity_id);
                    if let Some(name) = sound {
                        self.play_sound_at(&name, volume, pitch, pos);
                    }
                }
                play_s2c::STOP_SOUND => {
                    // flags: 0x01 = source present, 0x02 = resource location present.
                    let flags = r.u8()?;
                    let source = if flags & 1 != 0 { Some(r.varint()?) } else { None };
                    let sound = if flags & 2 != 0 { Some(r.string()?) } else { None };
                    if let Some(a) = &self.audio {
                        if let Some(name) = sound {
                            let short = name.strip_prefix("minecraft:").unwrap_or(&name).to_string();
                            a.stop_event(&short);
                            if self.music_track.as_deref() == Some(short.as_str()) {
                                self.music_track = None;
                            }
                            self.jukebox_playing.retain(|_, v| v != &short);
                        } else if source.is_some() {
                            // Source-only stop (e.g. resource reload): stop music/records, keep UI sounds.
                            if let Some(track) = self.music_track.take() {
                                a.stop_event(&track);
                            }
                            for ev in self.jukebox_playing.values() {
                                a.stop_event(ev);
                            }
                            self.jukebox_playing.clear();
                        } else {
                            a.stop_all();
                            self.music_track = None;
                            self.jukebox_playing.clear();
                        }
                    }
                }
                play_s2c::RESPAWN => {
                    let _dim_type = r.varint()?;
                    let _dim_name = r.string()?;
                    let _seed = r.i64()?;
                    let gm = r.u8()?;
                    let _prev = r.i8()?;
                    let _debug = r.bool()?;
                    let _flat = r.bool()?;
                    // Optional death location: bool + dimension name + packed block position.
                    if r.bool()? {
                        let _ = r.string()?;
                        let _ = r.i64()?;
                    }
                    let _portal_cooldown = r.varint()?;
                    let _copy_metadata = r.u8()?;
                    self.entities.clear();
                    self.remote_players.clear();
                    self.particles.clear();
                    self.game_mode = gm;
                    self.creative = gm == 1;
                    self.dead = false;
                    self.health = 20.0;
                    self.player.spawned = false;
                    self.chunks.clear();
                    self.versions.clear();
                    self.gpu_versions.clear();
                    self.dirty.clear();
                    self.in_flight.clear();
                    self.ready_uploads.clear();
                    if let Ok(mut b) = self.bridge.lock() {
                        b.mesh_ops.push(GpuMeshOp::Clear);
                    }
                }
                play_s2c::CONTAINER_SET_CONTENT => {
                    let window = r.u8()?;
                    let state = r.varint()?;
                    let count = r.varint()?;
                    if count < 0 || count > 512 {
                        anyhow::bail!("invalid container slot count");
                    }
                    let mut slots = Vec::with_capacity(count as usize);
                    for _ in 0..count {
                        slots.push(crate::mc::slot::read_slot_raw(&mut r)?);
                    }
                    let carried = crate::mc::slot::read_slot_raw(&mut r)?;
                    self.on_container_content(window, state, slots, carried);
                }
                play_s2c::CONTAINER_SET_SLOT => {
                    // sync id is a signed byte: -1 = cursor stack, -2 = direct player inventory slot.
                    let window = r.u8()? as i8;
                    let state = r.varint()?;
                    let slot = r.i16()?;
                    let item = crate::mc::slot::read_slot_raw(&mut r)?;
                    self.on_container_slot(window, state, slot, item);
                }
                play_s2c::OPEN_SCREEN => {
                    let window = r.varint()?;
                    let container_type = r.varint()?;
                    let title_nbt = parse_network_nbt(&mut r).ok();
                    let title = title_nbt
                        .map(|n| crate::mc::status::strip_formatting(&crate::nbt::component_text_lang(&n, &self.assets.lang)))
                        .unwrap_or_else(|| "Container".into());
                    if window > 0 && window <= 255 {
                        self.close_inventory_local();
                        self.inventory.window_id = window as u8;
                        self.inventory.container_type = container_type;
                        self.inventory.title = title;
                        self.inventory.slots.clear();
                        self.inventory.carried = crate::mc::slot::SlotData::empty();
                        self.inventory.state_id = 0;
                        self.inventory.server_opened = true;
                    }
                }
                play_s2c::CONTAINER_CLOSE => {
                    let window = r.u8()?;
                    if self.inventory.window_id == window && window != 0 {
                        self.close_inventory_local();
                    }
                }
                play_s2c::CONTAINER_SET_DATA => {
                    let window = r.u8()?;
                    let property = r.i16()?;
                    let value = r.i16()?;
                    if window == self.inventory.window_id && property >= 0 {
                        let idx = property as usize;
                        if self.inventory.props.len() <= idx {
                            self.inventory.props.resize(idx + 1, 0);
                        }
                        self.inventory.props[idx] = value;
                    }
                }
                play_s2c::HORSE_SCREEN_OPEN => {
                    let window = r.u8()?;
                    let columns = r.varint()?;
                    let horse_id = r.i32()?;
                    if window != 0 {
                        self.close_inventory_local();
                        self.inventory.window_id = window;
                        self.inventory.container_type = CONTAINER_HORSE;
                        self.inventory.title = self.horse_screen_title(horse_id);
                        self.inventory.slots.clear();
                        self.inventory.carried = crate::mc::slot::SlotData::empty();
                        self.inventory.state_id = 0;
                        self.inventory.horse_columns = columns.max(0);
                        self.inventory.horse_entity = horse_id;
                        self.inventory.server_opened = true;
                    }
                }
                play_s2c::MERCHANT_OFFERS => {
                    let window = r.varint()?;
                    let offers = read_trade_offers(&mut r)?;
                    let level_progress = r.varint()?;
                    let experience = r.varint()?;
                    let leveled = r.bool()?;
                    let refreshable = r.bool()?;
                    if window == self.inventory.window_id as i32 {
                        self.inventory.merchant = Some(MerchantData { offers, level_progress, experience, leveled, refreshable });
                    }
                }
                play_s2c::OPEN_BOOK => {
                    let hand = r.varint()?.clamp(0, 1) as u8;
                    self.pending_book_open = Some(hand);
                }
                play_s2c::OPEN_SIGN_EDITOR => {
                    let pos = r.position()?;
                    let front = r.bool()?;
                    self.pending_sign_edit = Some((pos, front));
                }
                play_s2c::UPDATE_RECIPES => match crate::recipes::parse_update_recipes(data) {
                    Ok(recs) => self.stonecutter_recipes = recs,
                    Err(e) => log::debug!("failed to parse update_recipes: {e:#}"),
                },
                play_s2c::LIGHT_UPDATE => {
                    let cx = r.varint()?;
                    let cz = r.varint()?;
                    let pos = (cx, cz);
                    let Some(chunk_arc) = self.chunks.get_mut(&pos) else { return Ok(()) };
                    let chunk = Arc::make_mut(chunk_arc);
                    crate::world::chunk::decode_light_update(data, chunk)?;
                    self.bump_version(pos);
                    self.dirty.insert(pos);
                    // Light spills across chunk borders, so border neighbours may need a remesh.
                    for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                        let np = (pos.0 + dx, pos.1 + dz);
                        if self.chunks.contains_key(&np) {
                            self.bump_version(np);
                            self.dirty.insert(np);
                        }
                    }
                }
                play_s2c::SET_PASSENGERS => {
                    let vehicle = r.varint()?;
                    let n = r.varint()?.clamp(0, 64);
                    let mut passengers = Vec::with_capacity(n as usize);
                    for _ in 0..n {
                        passengers.push(r.varint()?);
                    }
                    if let Some(e) = self.entities.get_mut(&vehicle) {
                        e.passengers = passengers.clone();
                    }
                    if let Some(p) = self.remote_players.get_mut(&vehicle) {
                        p.passengers = passengers.clone();
                    }
                    let local_id = self.join.as_ref().map(|j| j.entity_id);
                    if let Some(lid) = local_id {
                        if passengers.contains(&lid) {
                            self.local_riding = Some(vehicle);
                        } else if self.local_riding == Some(vehicle) {
                            self.local_riding = None;
                        }
                    }
                }
                play_s2c::SET_DEFAULT_SPAWN => {}
                play_s2c::LEVEL_EVENT => {
                    let event = r.i32()?;
                    let pos = r.position()?;
                    let data = r.i32()?;
                    let _global = r.bool()?;
                    match event {
                        // Block break / block break (no sound): spawn texture fragments.
                        2000 => self.spawn_block_fragments(pos.0 as f32 + 0.5, pos.1 as f32 + 0.5, pos.2 as f32 + 0.5, data.clamp(0, u16::MAX as i32) as u16, 10, 0.35, 2.2),
                        2001 => {
                            let st = data.clamp(0, u16::MAX as i32) as u16;
                            let (cx, cy, cz) = (pos.0 as f32 + 0.5, pos.1 as f32 + 0.5, pos.2 as f32 + 0.5);
                            self.spawn_block_fragments(cx, cy, cz, st, 26, 0.45, 3.2);
                            self.play_block_sound(st, "break", 0.8, 0.8, [cx, cy, cz]);
                        }
                        // Jukebox play / stop (parrots dance nearby while a song plays; music
                        // discs are real vanilla OGG tracks resolved through sounds.json).
                        1010 => {
                            if !self.jukebox_songs.contains(&pos) {
                                self.jukebox_songs.push(pos);
                            }
                            // Data is the jukebox item id (Item.getId in 1.21.1); map music_disc_* -> music_disc.*
                            let item_name = self.registry.item_name(data).to_string();
                            if let Some(rest) = item_name.strip_prefix("music_disc_") {
                                let event = format!("music_disc.{rest}");
                                if let Some(prev) = self.jukebox_playing.remove(&pos) {
                                    if let Some(a) = &self.audio {
                                        a.stop_event(&prev);
                                    }
                                }
                                if let Some(a) = &self.audio {
                                    if let Some(track) = self.music_track.take() {
                                        a.stop_event(&track);
                                    }
                                    let dx = pos.0 as f32 + 0.5 - self.player.pos.x;
                                    let dy = pos.1 as f32 + 0.5 - (self.player.pos.y + PLAYER_EYE);
                                    let dz = pos.2 as f32 + 0.5 - self.player.pos.z;
                                    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                                    let att = (1.0 - dist / 64.0).clamp(0.0, 1.0);
                                    let vol = self.settings.sound_volume * self.settings.music_volume.max(0.35) * 1.4 * att;
                                    if vol > 0.001 {
                                        a.play(&event, vol, 1.0);
                                    }
                                }
                                self.jukebox_playing.insert(pos, event);
                                self.music_timer = self.music_timer.max(30.0);
                            }
                        }
                        1011 => {
                            self.jukebox_songs.retain(|p| *p != pos);
                            if let Some(ev) = self.jukebox_playing.remove(&pos) {
                                if let Some(a) = &self.audio {
                                    a.stop_event(&ev);
                                }
                            }
                            if self.jukebox_playing.is_empty() {
                                self.music_timer = 25.0 + self.rand_f() * 35.0;
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = res {
            log::debug!("failed to handle play packet {id:#04x} (len {}): {e:#}", data.len());
            if id == play_s2c::CHUNK_DATA && self.chunks_received < 3 {
                self.emit_chat(ChatKind::System, format!("Chunk decode error: {e:#}"));
            }
        }
    }

    // ------------------------------------------------------------------
    // World storage + meshing scheduler
    // ------------------------------------------------------------------
    fn bump_version(&mut self, pos: ChunkPos) -> u64 {
        self.version_counter += 1;
        self.versions.insert(pos, self.version_counter);
        self.version_counter
    }

    fn mark_dirty(&mut self, pos: ChunkPos) {
        if self.chunks.contains_key(&pos) {
            self.dirty.insert(pos);
        }
    }

    fn mark_dirty_with_neighbors(&mut self, pos: ChunkPos) {
        self.mark_dirty(pos);
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
            let np = (pos.0 + dx, pos.1 + dz);
            if self.chunks.contains_key(&np) {
                self.bump_version(np);
                self.dirty.insert(np);
            }
        }
    }

    fn accept_chunk(&mut self, chunk: Chunk) {
        let pos = (chunk.cx, chunk.cz);
        self.chunks.insert(pos, Arc::new(chunk));
        self.bump_version(pos);
        self.mark_dirty(pos);
        // Border faces of neighbours become hidden once this chunk exists; bump their versions.
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let np = (pos.0 + dx, pos.1 + dz);
            if self.chunks.contains_key(&np) {
                self.bump_version(np);
                self.dirty.insert(np);
            }
        }
    }

    fn unload_chunk(&mut self, pos: ChunkPos) {
        self.block_entities
            .retain(|p, _| !(p.0.div_euclid(16) == pos.0 && p.2.div_euclid(16) == pos.1));
        self.chunks.remove(&pos);
        self.versions.remove(&pos);
        self.dirty.remove(&pos);
        if self.gpu_versions.remove(&pos).is_some() {
            if let Ok(mut b) = self.bridge.lock() {
                b.mesh_ops.push(GpuMeshOp::Remove(pos));
            }
        }
    }

    pub fn get_world_block(&self, x: i32, y: i32, z: i32) -> u16 {
        if y < self.world_min_y || y >= self.world_min_y + self.world_height {
            return 0;
        }
        let cx = x.div_euclid(16);
        let cz = z.div_euclid(16);
        match self.chunks.get(&(cx, cz)) {
            Some(c) => c.get_block(x.rem_euclid(16), y, z.rem_euclid(16)),
            None => 0,
        }
    }

    pub fn set_world_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        self.apply_block_changes(vec![(x, y, z, state)]);
    }

    /// Applies one or more block state changes from the server and re-lights the affected
    /// area locally. Vanilla clients run their own sky/block light engines for block edits
    /// (the server only sends `light_update` packets for chunks at the tracking edge), so
    /// without this newly exposed faces would keep stale light values.
    pub fn apply_block_changes(&mut self, changes: Vec<(i32, i32, i32, u16)>) {
        if changes.is_empty() {
            return;
        }
        // Server block changes supersede any optimistic placement at the same position.
        if let Some(p) = self.pending_place {
            if changes.iter().any(|&(x, y, z, _)| x == p.x && y == p.y && z == p.z) {
                self.pending_place = None;
            }
        }
        // Keep only real changes in loaded chunks.
        let mut applied: Vec<(i32, i32, i32, u16)> = Vec::with_capacity(changes.len());
        let mut cols: HashSet<(i32, i32)> = HashSet::new();
        for (x, y, z, state) in changes {
            let cx = x.div_euclid(16);
            let cz = z.div_euclid(16);
            let Some(chunk_arc) = self.chunks.get(&(cx, cz)) else {
                log::debug!("set_world_block: chunk ({cx},{cz}) not loaded for ({x},{y},{z})");
                continue;
            };
            if y < chunk_arc.min_y || y >= chunk_arc.min_y + chunk_arc.height {
                continue;
            }
            let lx = x.rem_euclid(16);
            let lz = z.rem_euclid(16);
            if chunk_arc.get_block(lx, y, lz) == state {
                continue;
            }
            cols.insert((x, z));
            applied.push((x, y, z, state));
        }
        if applied.is_empty() {
            return;
        }
        // Sky-light column surfaces before the edit (used to detect direct-sky changes).
        let mut old_surfaces: HashMap<(i32, i32), i32> = HashMap::with_capacity(cols.len());
        for &(x, z) in &cols {
            old_surfaces.insert((x, z), crate::world::light::column_surface(&self.chunks, &self.registry, x, z));
        }
        // Write the new block states.
        let mut dirty_chunks: HashSet<ChunkPos> = HashSet::new();
        for &(x, y, z, state) in &applied {
            let cx = x.div_euclid(16);
            let cz = z.div_euclid(16);
            let lx = x.rem_euclid(16);
            let lz = z.rem_euclid(16);
            let pos = (cx, cz);
            if let Some(chunk_arc) = self.chunks.get_mut(&pos) {
                Arc::make_mut(chunk_arc).set_block_local(lx, y, lz, state);
            }
            if self.block_entities.contains_key(&(x, y, z)) && !self.registry.state_name(state as u32).ends_with("_sign") {
                self.block_entities.remove(&(x, y, z));
            }
            self.chunks_meshed += 1; // edited chunks are re-meshed; counted as work
            dirty_chunks.insert(pos);
            // If on a border, neighbour meshes need refreshing (culling / AO).
            if lx == 0 {
                dirty_chunks.insert((cx - 1, cz));
            }
            if lx == 15 {
                dirty_chunks.insert((cx + 1, cz));
            }
            if lz == 0 {
                dirty_chunks.insert((cx, cz - 1));
            }
            if lz == 15 {
                dirty_chunks.insert((cx, cz + 1));
            }
        }
        // Client-side relight (sky + block light).
        let changed_positions: Vec<(i32, i32, i32)> = applied.iter().map(|&(x, y, z, _)| (x, y, z)).collect();
        let lit = crate::world::light::relight_edits(&mut self.chunks, &self.registry, &changed_positions, &old_surfaces);
        // Chunks whose light changed need remeshing, plus their 8 neighbours because smooth
        // lighting at chunk borders samples light from adjacent chunks.
        for tp in lit {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    dirty_chunks.insert((tp.0 + dx, tp.1 + dz));
                }
            }
        }
        for p in dirty_chunks {
            if self.chunks.contains_key(&p) {
                self.bump_version(p);
                self.dirty.insert(p);
            }
        }
    }

    fn mesh_radius(&self) -> i32 {
        // Mesh everything the server is likely to send, bounded by our requested distance + 2.
        self.settings.base_render_distance.clamp(2, 16) + 2
    }

    fn schedule_mesh_jobs(&mut self) {
        let max_inflight = self.pool.threads * 2 + 1;
        if self.in_flight.len() >= max_inflight || self.dirty.is_empty() {
            return;
        }
        let pcx = self.player.pos.x.floor() as i32 >> 4;
        let pcz = self.player.pos.z.floor() as i32 >> 4;
        let max_r = self.mesh_radius();
        let max_r2 = max_r * max_r;
        let mut count = 0usize;
        while self.in_flight.len() < max_inflight && !self.dirty.is_empty() && count < 64 {
            count += 1;
            let mut best: Option<(i32, ChunkPos)> = None;
            for &p in self.dirty.iter() {
                if self.in_flight.contains(&p) {
                    continue;
                }
                let dx = p.0 - pcx;
                let dz = p.1 - pcz;
                let d2 = dx * dx + dz * dz;
                if d2 > max_r2 + 8 {
                    continue;
                }
                if best.map(|(bd, _)| d2 < bd).unwrap_or(true) {
                    best = Some((d2, p));
                }
            }
            let Some((_, pos)) = best else { break };
            self.dirty.remove(&pos);
            if !self.chunks.contains_key(&pos) {
                continue;
            }
            let Some(center) = self.chunks.get(&pos).cloned() else { continue };
            let Some(&version) = self.versions.get(&pos) else { continue };
            let neighbors: [Option<Arc<Chunk>>; 8] = [
                self.chunks.get(&(pos.0 - 1, pos.1 - 1)).cloned(),
                self.chunks.get(&(pos.0, pos.1 - 1)).cloned(),
                self.chunks.get(&(pos.0 + 1, pos.1 - 1)).cloned(),
                self.chunks.get(&(pos.0 - 1, pos.1)).cloned(),
                self.chunks.get(&(pos.0 + 1, pos.1)).cloned(),
                self.chunks.get(&(pos.0 - 1, pos.1 + 1)).cloned(),
                self.chunks.get(&(pos.0, pos.1 + 1)).cloned(),
                self.chunks.get(&(pos.0 + 1, pos.1 + 1)).cloned(),
            ];
            if self.pool.tx.send(MeshJob { pos, version, center, neighbors }).is_ok() {
                self.in_flight.insert(pos);
            }
        }
    }

    fn drain_mesh_results(&mut self) {
        let mut results: Vec<MeshResult> = Vec::new();
        while let Ok(res) = self.pool.rx.try_recv() {
            results.push(res);
        }
        for res in results {
            self.in_flight.remove(&res.pos);
            let current = self.versions.get(&res.pos).copied();
            if current == Some(res.version) && self.chunks.contains_key(&res.pos) {
                self.last_mesh_ms = res.elapsed_ms;
                self.last_mesh_culled_faces = res.mesh.culled_faces;
                if self.avg_mesh_ms <= 0.0 {
                    self.avg_mesh_ms = res.elapsed_ms;
                } else {
                    self.avg_mesh_ms = self.avg_mesh_ms * 0.92 + res.elapsed_ms * 0.08;
                }
                self.ready_uploads.push_back((res.pos, res.version, res.mesh, res.elapsed_ms));
            } else if self.chunks.contains_key(&res.pos) {
                // Stale result (chunk or neighbour changed while meshing): retry.
                self.dirty.insert(res.pos);
            }
        }
    }

    fn upload_ready_meshes(&mut self, budget: usize) {
        let mut uploaded = 0usize;
        let mut ops = Vec::new();
        while uploaded < budget {
            let Some((pos, version, mesh, _ms)) = self.ready_uploads.pop_front() else { break };
            if self.versions.get(&pos).copied() != Some(version) {
                continue;
            }
            self.gpu_versions.insert(pos, version);
            ops.push(GpuMeshOp::Upsert { pos, mesh });
            uploaded += 1;
        }
        if !ops.is_empty() {
            if let Ok(mut b) = self.bridge.lock() {
                b.mesh_ops.extend(ops);
            }
        }
    }

    // ------------------------------------------------------------------
    // Main per-frame update
    // ------------------------------------------------------------------
    pub fn update(&mut self, dt: f32, paused: bool) {
        let dt = dt.clamp(0.0, 0.25);
        self.time_seconds += dt;
        self.pump_network();
        self.poll_skins();
        self.poll_resource_packs();
        self.connect_timer += dt;

        if self.is_in_game() {
            self.apply_input_look(dt);
            self.tick_accum += dt;
            let mut steps = 0;
            while self.tick_accum >= TICK_DT && steps < 8 {
                self.tick_accum -= TICK_DT;
                steps += 1;
                self.player.prev_pos = self.player.pos;
                self.player.prev_horizontal_speed = self.player.horizontal_speed;
                self.player.prev_stride_distance = self.player.stride_distance;
                self.physics_tick(TICK_DT, paused);
                self.network_tick();
                self.tick_hand_equip();
                self.tick_entity_interpolation();
                self.tick_entity_animations(TICK_DT);
                self.tick_item_entities();
            }
            if steps == 8 {
                self.tick_accum = 0.0;
            }
            // Refresh the look/entity raycast BEFORE handling clicks and mining so hit detection
            // uses this frame's camera and entity positions (not last frame's).
            self.update_raycast();
            self.handle_block_actions(dt, paused);
            // smooth time of day
            let target = self.day_time as f32;
            if (target - self.day_time_view).abs() > 30000.0 {
                self.day_time_view = target;
            } else {
                self.day_time_view += (target - self.day_time_view) * (dt * 5.0).min(1.0);
            }
            self.animate_remote_players(dt);
            self.animate_entities(dt);
            // Expire unconfirmed optimistic block placements (revert the ghost block).
            if let Some(p) = self.pending_place {
                if p.ttl <= dt {
                    self.pending_place = None;
                    if self.get_world_block(p.x, p.y, p.z) == p.to {
                        self.set_world_block(p.x, p.y, p.z, p.from);
                    }
                } else if let Some(pm) = self.pending_place.as_mut() {
                    pm.ttl -= dt;
                }
            }
            if !paused {
                self.tick_background_music(dt);
            }
            self.attack_cooldown = (self.attack_cooldown - dt).max(0.0);
            // Client-side particles: integrate velocity, gravity and drag; drop expired ones.
            if !self.particles.is_empty() {
                let mut i = 0;
                while i < self.particles.len() {
                    let (expired, age) = {
                        let p = &mut self.particles[i];
                        p.age += dt;
                        if p.age < p.life {
                            p.x += p.vx * dt;
                            p.y += p.vy * dt;
                            p.z += p.vz * dt;
                            p.vy -= p.gravity * dt;
                            let d = (1.0 - p.drag * dt).max(0.0);
                            p.vx *= d;
                            p.vz *= d;
                            if p.gravity.abs() < 2.0 {
                                p.vy *= d;
                            }
                        }
                        (p.age >= p.life, p.age)
                    };
                    let _ = age;
                    if expired {
                        self.particles.swap_remove(i);
                    } else {
                        i += 1;
                    }
                }
            }
            // First-person hand walk bob.
            let speed = (self.player.vel.x * self.player.vel.x + self.player.vel.z * self.player.vel.z).sqrt();
            let target_amp = if self.player.on_ground && !self.player.flying && speed > 0.35 {
                (speed / 4.3).clamp(0.4, 1.0)
            } else {
                0.0
            };
            self.hand_bob_amp += (target_amp - self.hand_bob_amp) * (dt * 8.0).min(1.0);
            if self.hand_bob_amp > 0.01 {
                self.hand_bob_phase += dt * (3.4 + speed * 1.5);
                if self.hand_bob_phase > std::f32::consts::TAU * 64.0 {
                    self.hand_bob_phase -= std::f32::consts::TAU * 64.0;
                }
            }
            self.schedule_mesh_jobs();
            self.drain_mesh_results();
            let budget = if self.perf.avg_ms > self.perf.target_ms * 1.15 { 2 } else { 5 };
            self.upload_ready_meshes(budget);
            self.update_bridge();
            self.action_bar_age += dt;
            if self.action_bar_age > 4.0 {
                self.action_bar.clear();
            }
        } else {
            // Idle camera for menu backdrop is driven by app/UI; keep bridge frame sane.
            self.update_menu_bridge(dt);
        }
        for line in self.chat.iter_mut() {
            line.age += dt;
        }
        if self.chat.len() > 200 {
            let drop_n = self.chat.len() - 200;
            self.chat.drain(0..drop_n);
        }
        // Swing progress runs over ~0.3 s (full swing values start at 0.30-0.35).
        self.swing_anim = (self.swing_anim - dt * 1.15).max(0.0);
    }

    fn apply_input_look(&mut self, _dt: f32) {
        // Mouse deltas are applied directly by `add_look` from the window event loop.
    }

    pub fn add_look(&mut self, dx: f32, dy: f32) {
        if !self.is_in_game() || !self.input.pointer_active {
            return;
        }
        let sens = 0.11;
        self.player.yaw += dx * sens;
        self.player.pitch = (self.player.pitch + dy * sens).clamp(-89.9, 89.9);
        if self.player.yaw > 180.0 {
            self.player.yaw -= 360.0;
        } else if self.player.yaw < -180.0 {
            self.player.yaw += 360.0;
        }
    }

    pub fn on_key_space(&mut self) {
        // Double-tap space toggles creative flight.
        if !self.player.can_fly {
            return;
        }
        if self.time_seconds - self.input.last_space_press < 0.32 {
            self.player.flying = !self.player.flying;
            self.player.vel.y = 0.0;
            self.input.last_space_press = -10.0;
        } else {
            self.input.last_space_press = self.time_seconds;
        }
    }

    fn chunk_loaded_at(&self, x: f32, z: f32) -> bool {
        self.chunks.contains_key(&((x.floor() as i32).div_euclid(16), (z.floor() as i32).div_euclid(16)))
    }

    /// Collision boxes (local coordinates) for a world block position.
    fn collision_boxes_at(&self, x: i32, y: i32, z: i32) -> &[crate::world::shapes::Aabb] {
        let st = self.get_world_block(x, y, z) as u32;
        self.registry.collisions.get(st)
    }

    /// True if a player-sized AABB with feet at `pos` overlaps any block collision box.
    fn collides(&self, pos: Vec3) -> bool {
        self.aabb_collides(pos.x, pos.y, pos.z, PLAYER_WIDTH * 0.5, PLAYER_HEIGHT)
    }

    fn aabb_collides(&self, x: f32, y: f32, z: f32, half: f32, height: f32) -> bool {
        const EPS: f32 = 1e-5;
        let min = [x - half, y, z - half];
        let max = [x + half, y + height, z + half];
        let bx0 = (min[0] + EPS).floor() as i32;
        let bx1 = (max[0] - EPS).floor() as i32;
        let by0 = (min[1] + EPS).floor() as i32;
        let by1 = (max[1] - EPS).floor() as i32;
        let bz0 = (min[2] + EPS).floor() as i32;
        let bz1 = (max[2] - EPS).floor() as i32;
        for by in by0..=by1 {
            for bz in bz0..=bz1 {
                for bx in bx0..=bx1 {
                    for sh in self.collision_boxes_at(bx, by, bz) {
                        let bmin = [bx as f32 + sh.min[0], by as f32 + sh.min[1], bz as f32 + sh.min[2]];
                        let bmax = [bx as f32 + sh.max[0], by as f32 + sh.max[1], bz as f32 + sh.max[2]];
                        if bmax[0] > min[0] + EPS
                            && bmin[0] < max[0] - EPS
                            && bmax[1] > min[1] + EPS
                            && bmin[1] < max[1] - EPS
                            && bmax[2] > min[2] + EPS
                            && bmin[2] < max[2] - EPS
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Sweeps an AABB (feet at `pos`) along one axis by `delta`, returning the resolved
    /// coordinate on that axis and whether a collision box blocked the movement.
    fn clip_axis(&self, pos: Vec3, delta: f32, axis: usize, half: f32, height: f32) -> (f32, bool) {
        const EPS: f32 = 1e-5;
        let center = match axis {
            0 => pos.x,
            1 => pos.y,
            _ => pos.z,
        };
        if delta == 0.0 {
            return (center, false);
        }
        let min = [pos.x - half, pos.y, pos.z - half];
        let max = [pos.x + half, pos.y + height, pos.z + half];
        let (pmin, pmax) = if axis == 1 { (min[1], max[1]) } else if axis == 0 { (min[0], max[0]) } else { (min[2], max[2]) };
        let mut best = delta;
        let mut hit = false;
        let mut bmin_blk = [0i32; 3];
        let mut bmax_blk = [0i32; 3];
        for a in 0..3 {
            let (lo, hi) = if a == axis {
                if delta > 0.0 {
                    (pmin, pmax + delta)
                } else {
                    (pmin + delta, pmax)
                }
            } else {
                (min[a], max[a])
            };
            bmin_blk[a] = (lo + EPS).floor() as i32;
            bmax_blk[a] = (hi - EPS).floor() as i32;
        }
        for by in bmin_blk[1]..=bmax_blk[1] {
            for bz in bmin_blk[2]..=bmax_blk[2] {
                for bx in bmin_blk[0]..=bmax_blk[0] {
                    for sh in self.collision_boxes_at(bx, by, bz) {
                        let bmin = [bx as f32 + sh.min[0], by as f32 + sh.min[1], bz as f32 + sh.min[2]];
                        let bmax = [bx as f32 + sh.max[0], by as f32 + sh.max[1], bz as f32 + sh.max[2]];
                        // Overlap on the two axes we are not moving along.
                        let mut ok = true;
                        for a in 0..3 {
                            if a == axis {
                                continue;
                            }
                            if bmax[a] <= min[a] + EPS || bmin[a] >= max[a] - EPS {
                                ok = false;
                                break;
                            }
                        }
                        if !ok {
                            continue;
                        }
                        if delta > 0.0 {
                            // Box must be ahead of (or touching) our leading edge.
                            if bmin[axis] < pmax - EPS {
                                continue;
                            }
                            let limit = bmin[axis] - pmax;
                            if limit < best {
                                best = limit;
                                hit = true;
                            }
                        } else {
                            if bmax[axis] > pmin + EPS {
                                continue;
                            }
                            let limit = bmax[axis] - pmin;
                            if limit > best {
                                best = limit;
                                hit = true;
                            }
                        }
                    }
                }
            }
        }
        if hit {
            (center + best.max(if delta > 0.0 { 0.0 } else { delta }), true)
        } else {
            (center + delta, false)
        }
    }

    /// True when any block overlapping the player-sized AABB at `pos` has the given block name.
    fn player_touching_block(&self, pos: Vec3, name: &str) -> bool {
        let half = PLAYER_WIDTH * 0.5;
        let bx0 = (pos.x - half + 1e-4).floor() as i32;
        let bx1 = (pos.x + half - 1e-4).floor() as i32;
        let by0 = (pos.y + 1e-4).floor() as i32;
        let by1 = (pos.y + PLAYER_HEIGHT - 1e-4).floor() as i32;
        let bz0 = (pos.z - half + 1e-4).floor() as i32;
        let bz1 = (pos.z + half - 1e-4).floor() as i32;
        for by in by0..=by1 {
            for bz in bz0..=bz1 {
                for bx in bx0..=bx1 {
                    let st = self.get_world_block(bx, by, bz) as u32;
                    if self.registry.state_name(st) == name {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn physics_tick(&mut self, dt: f32, paused: bool) {
        if !self.player.spawned || self.dead {
            return;
        }
        if paused || !self.input.pointer_active {
            // Still settle physics lightly when unfocused? Freeze movement while UI is open.
        }
        let mut p = self.player.clone();
        if !self.chunk_loaded_at(p.pos.x, p.pos.z) {
            return;
        }
        let yaw = p.yaw.to_radians();
        let fwd = v3(yaw.sin(), 0.0, -yaw.cos());
        let right = v3(yaw.cos(), 0.0, yaw.sin());
        let mut wish = v3(0.0, 0.0, 0.0);
        if self.input.forward {
            wish += fwd;
        }
        if self.input.back {
            wish -= fwd;
        }
        if self.input.right {
            wish += right;
        }
        if self.input.left {
            wish -= right;
        }
        if wish.length() > 1e-4 {
            wish = wish.normalized();
        }
        // Water check at feet / waist.
        let feet = self.get_world_block(p.pos.x.floor() as i32, p.pos.y.floor() as i32, p.pos.z.floor() as i32);
        let waist = self.get_world_block(p.pos.x.floor() as i32, (p.pos.y + 0.6).floor() as i32, p.pos.z.floor() as i32);
        p.in_water = feet == self.registry.water_state as u16 || waist == self.registry.water_state as u16;
        // Climbable blocks (ladders / vines / scaffolding) let the player climb when pressing forward or jump.
        let is_climbable = |state: u16| -> bool {
            if state == 0 {
                return false;
            }
            let n = self.registry.state_name(state as u32);
            n.contains("ladder") || n.contains("vine") || n.contains("scaffolding")
        };
        let on_ladder = !p.in_water && (is_climbable(feet) || is_climbable(waist));
        let in_cobweb = !p.in_water && self.player_touching_block(p.pos, "cobweb");

        self.tick_counter += 1;
        // Vanilla sprint state machine (ClientPlayerEntity.tickMovement): start by holding the
        // sprint key while moving forward, or by double-tapping forward within 7 ticks; stop on
        // releasing forward, sneaking, flying, low hunger, water or a horizontal collision.
        if self.ticks_left_to_double_tap_sprint > 0 {
            self.ticks_left_to_double_tap_sprint -= 1;
        }
        let forward_now = self.input.forward && !self.input.back;
        let forward_pressed = forward_now && !self.prev_forward_input;
        self.prev_forward_input = forward_now;
        let mut double_tap = false;
        if forward_pressed {
            if self.tick_counter - self.last_forward_press_tick <= 7 {
                double_tap = true;
            }
            self.last_forward_press_tick = self.tick_counter;
        }
        let sneaking = self.input.sneak && !p.flying;
        let can_sprint = self.food > 6 || p.can_fly;
        if !p.sprinting && forward_now && !sneaking && !p.flying && !p.in_water && !in_cobweb && can_sprint {
            if self.input.sprint || (double_tap && p.on_ground) {
                p.sprinting = true;
            }
        }
        if p.sprinting && (!forward_now || sneaking || p.flying || !can_sprint || p.in_water || in_cobweb) {
            p.sprinting = false;
        }
        if p.flying {
            let speed = 11.0;
            let target = wish * speed;
            let vertical = if self.input.jump { 8.0 } else if self.input.sneak { -8.0 } else { 0.0 };
            let blend = (dt * 8.0).min(1.0);
            p.vel.x += (target.x - p.vel.x) * blend;
            p.vel.z += (target.z - p.vel.z) * blend;
            p.vel.y += (vertical - p.vel.y) * blend;
            p.sprinting = false;
        } else if on_ladder {
            let target = wish * 2.2;
            let blend = (dt * 10.0).min(1.0);
            p.vel.x += (target.x - p.vel.x) * blend;
            p.vel.z += (target.z - p.vel.z) * blend;
            let climb_want = self.input.jump || (self.input.forward && !sneaking);
            let climb = if climb_want {
                2.4
            } else if self.input.sneak {
                -2.6
            } else {
                0.0
            };
            p.vel.y += (climb - p.vel.y) * (dt * 12.0).min(1.0);
            if climb == 0.0 {
                p.vel.y *= (1.0 - 6.0 * dt).max(0.0);
            }
            p.vel.y = p.vel.y.clamp(-3.0, 3.0);
            p.sprinting = false;
        } else if p.in_water {
            let speed = if self.input.sprint { 3.4 } else { 2.3 };
            let target = wish * speed;
            let blend = (dt * 5.0).min(1.0);
            p.vel.x += (target.x - p.vel.x) * blend;
            p.vel.z += (target.z - p.vel.z) * blend;
            p.vel.y -= 7.0 * dt;
            if self.input.jump {
                p.vel.y += 16.0 * dt;
            }
            p.vel.y *= (1.0 - 2.0 * dt).max(0.0);
            p.vel.y = p.vel.y.clamp(-3.0, 3.2);
            p.sprinting = false;
        } else {
            let speed = if in_cobweb {
                1.0
            } else if sneaking {
                1.35
            } else if p.sprinting {
                5.612
            } else {
                4.317
            };
            let target = wish * speed;
            let accel = if p.on_ground { 28.0 } else { 10.0 };
            p.vel.x += (target.x - p.vel.x) * (accel * dt).min(1.0);
            p.vel.z += (target.z - p.vel.z) * (accel * dt).min(1.0);
            if p.on_ground && wish.length() < 0.01 {
                let f = (1.0 - 12.0 * dt).max(0.0);
                p.vel.x *= f;
                p.vel.z *= f;
            }
            // gravity (vanilla-like; cobwebs heavily damp both movement and falling)
            let gravity = if in_cobweb { 8.0 } else { 32.0 };
            p.vel.y = (p.vel.y - gravity * dt) * (1.0 - 1.5 * dt);
            p.vel.y = p.vel.y.clamp(-60.0, 40.0);
            if self.input.jump && p.on_ground {
                p.vel.y = if in_cobweb { 4.0 } else { 9.0 };
                p.on_ground = false;
                if p.sprinting {
                    p.vel.x += fwd.x * 1.2;
                    p.vel.z += fwd.z * 1.2;
                }
            }
            if in_cobweb {
                p.vel.x *= 0.35;
                p.vel.z *= 0.35;
                if p.vel.y < 0.0 {
                    p.vel.y *= 0.35;
                }
            }
        }
        p.sneaking = sneaking;

        // Axis-separated AABB sweep against the per-state collision shapes, with vanilla-style
        // 0.6 block step-up for slabs/stairs and sneaking edge protection.
        let was_on_ground = p.on_ground;
        let pre_vel_y = p.vel.y;
        let old_pos = p.pos;
        let mut pos = p.pos;
        let mut vel = p.vel;
        let half = PLAYER_WIDTH * 0.5;
        let dx = vel.x * dt;
        let dy = vel.y * dt;
        let dz = vel.z * dt;

        // Vertical first so landing/ceiling contacts snap to the exact surface.
        let (ny, hit_y) = self.clip_axis(pos, dy, 1, half, PLAYER_HEIGHT);
        pos.y = ny;
        let mut on_ground = false;
        if hit_y {
            if dy < 0.0 {
                on_ground = true;
            }
            vel.y = 0.0;
        }
        // Horizontal X and Z.
        let (nx, _) = self.clip_axis(pos, dx, 0, half, PLAYER_HEIGHT);
        pos.x = nx;
        let (nz, _) = self.clip_axis(pos, dz, 2, half, PLAYER_HEIGHT);
        pos.z = nz;
        let stopped_x = (nx - old_pos.x).abs() + 1e-4 < dx.abs();
        let stopped_z = (nz - old_pos.z).abs() + 1e-4 < dz.abs();
        if stopped_x {
            vel.x = 0.0;
        }
        if stopped_z {
            vel.z = 0.0;
        }
        let mut hit_horiz = stopped_x || stopped_z;

        // Step up onto slabs/stairs (up to 0.6) when a grounded horizontal move is blocked.
        if hit_horiz && (was_on_ground || on_ground) && !sneaking && !p.flying && !in_cobweb && wish.length() > 0.01 {
            let (try_y, _) = self.clip_axis(old_pos, 0.6, 1, half, PLAYER_HEIGHT);
            if try_y > old_pos.y + 0.01 {
                let raised = v3(old_pos.x, try_y, old_pos.z);
                let (sx, _) = self.clip_axis(raised, dx, 0, half, PLAYER_HEIGHT);
                let mut cpos = v3(sx, try_y, old_pos.z);
                let (sz, _) = self.clip_axis(cpos, dz, 2, half, PLAYER_HEIGHT);
                cpos.z = sz;
                let gain = ((cpos.x - old_pos.x).abs() - (pos.x - old_pos.x).abs())
                    + ((cpos.z - old_pos.z).abs() - (pos.z - old_pos.z).abs());
                if gain > 0.005 {
                    let drop = try_y - old_pos.y + 0.02;
                    let (ly, hit_drop) = self.clip_axis(cpos, -drop, 1, half, PLAYER_HEIGHT);
                    if hit_drop && ly > old_pos.y + 0.01 {
                        pos = v3(cpos.x, ly, cpos.z);
                        vel.y = 0.0;
                        on_ground = true;
                        hit_horiz = false;
                        vel.x = p.vel.x;
                        vel.z = p.vel.z;
                    }
                }
            }
        }

        // Sneaking must not let the player walk off an edge (vanilla sneak edge guard).
        if sneaking && was_on_ground && !p.flying && (dx.abs() > 1e-4 || dz.abs() > 1e-4) {
            if !self.aabb_collides(pos.x, pos.y - 0.61, pos.z, half, 0.6) {
                pos.x = old_pos.x;
                pos.z = old_pos.z;
                vel.x = 0.0;
                vel.z = 0.0;
            }
        }

        // Ground probe when resting on a surface.
        if !on_ground && vel.y <= 0.0 && self.aabb_collides(pos.x, pos.y - 0.02, pos.z, half, PLAYER_HEIGHT) {
            on_ground = true;
        }
        // A horizontal collision cancels sprinting (vanilla horizontalCollision).
        if p.sprinting && hit_horiz {
            p.sprinting = false;
        }
        p.pos = pos;
        p.vel = vel;
        p.on_ground = on_ground;
        // Vanilla movement accumulators for view/arm bobbing.
        let mdx = pos.x - old_pos.x;
        let mdz = pos.z - old_pos.z;
        p.horizontal_speed += (mdx * mdx + mdz * mdz).sqrt() * 0.6;
        let stride_target = if on_ground && !p.in_water {
            ((vel.x * vel.x + vel.z * vel.z).sqrt() / 20.0).min(0.1)
        } else {
            0.0
        };
        p.stride_distance += (stride_target - p.stride_distance) * 0.4;
        // Footsteps and landing thud from the block under the player's feet.
        if on_ground && !p.in_water && !p.flying {
            let under = self.get_world_block(pos.x.floor() as i32, (pos.y - 0.2).floor() as i32, pos.z.floor() as i32);
            if under != 0 {
                let moved_h = ((pos.x - old_pos.x).powi(2) + (pos.z - old_pos.z).powi(2)).sqrt();
                self.step_dist += moved_h;
                if self.step_dist >= 2.0 {
                    self.step_dist = 0.0;
                    let pitch = 0.9 + self.rand_f() * 0.2;
                    let vol = if sneaking { 0.06 } else { 0.15 };
                    self.play_block_sound(under, "step", vol, pitch, [pos.x, pos.y, pos.z]);
                }
                if !was_on_ground && pre_vel_y < -5.5 {
                    let vol = (0.18 + (-pre_vel_y) * 0.03).min(0.5);
                    self.play_block_sound(under, "fall", vol, 1.0, [pos.x, pos.y, pos.z]);
                }
            }
        }
        // Vanilla FOV multiplier smoothing: sprinting 1.15x, flying 1.10x.
        self.prev_fov_multiplier = self.fov_multiplier;
        let fov_target = if p.flying {
            1.1
        } else if p.sprinting {
            1.15
        } else {
            1.0
        };
        self.fov_multiplier = (self.fov_multiplier + (fov_target - self.fov_multiplier) * 0.5).clamp(0.1, 1.5);
        let sprinting_now = p.sprinting;
        let on_ground_now = p.on_ground;
        let in_water_now = p.in_water;
        self.player = p;
        self.send_player_state_commands();
        if sprinting_now && on_ground_now && !in_water_now {
            self.spawn_sprint_particle();
        }
        let _ = paused;
    }

    fn network_tick(&mut self) {
        if !self.player.spawned {
            return;
        }
        let pos = self.player.pos;
        let yaw = self.player.yaw;
        // Network yaw uses the vanilla convention (0 = +Z south); the camera yaw is 0 = -Z north.
        let yaw_wire = wrap_yaw(yaw + 180.0);
        let pitch = self.player.pitch;
        let on_ground = self.player.on_ground;
        let moved = (pos - self.last_pos_sent).length() > 1e-3;
        let rotated = (yaw - self.last_yaw_pitch.0).abs() > 0.05 || (pitch - self.last_yaw_pitch.1).abs() > 0.05;
        self.move_ticks_since_send += 1;
        if moved || rotated || self.move_ticks_since_send >= 20 || on_ground != self.last_on_ground {
            let mut w = Writer::new();
            if moved && rotated {
                w.f64(pos.x as f64).f64(pos.y as f64).f64(pos.z as f64).f32(yaw_wire).f32(pitch).bool(on_ground);
                self.send_packet(play_c2s::MOVE_PLAYER_POS_ROT, w.into_inner());
            } else if moved {
                w.f64(pos.x as f64).f64(pos.y as f64).f64(pos.z as f64).bool(on_ground);
                self.send_packet(play_c2s::MOVE_PLAYER_POS, w.into_inner());
            } else if rotated {
                w.f32(yaw_wire).f32(pitch).bool(on_ground);
                self.send_packet(play_c2s::MOVE_PLAYER_ROT, w.into_inner());
            } else {
                w.bool(on_ground);
                self.send_packet(play_c2s::MOVE_PLAYER_STATUS_ONLY, w.into_inner());
            }
            self.last_pos_sent = pos;
            self.last_yaw_pitch = (yaw, pitch);
            self.last_on_ground = on_ground;
            self.move_ticks_since_send = 0;
        }
    }

    // Need custom network tick at fixed rate: piggyback on fixed accumulator loop by
    // calling from physics_tick's caller. We call it via update below.
    fn update_raycast(&mut self) {
        if !self.player.spawned || !self.is_in_game() {
            self.target = None;
            self.target_entity = None;
            return;
        }
        let (fwd, _, _) = camera_basis(self.player.yaw, self.player.pitch);
        let eye = self.render_eye_pos();
        let block_hit = self.raycast(eye, fwd, REACH);
        // Entities are only targeted in first person, and only when nearer than the block hit.
        let ent_max = block_hit.map(|t| (t.hit - eye).length()).unwrap_or(REACH);
        self.target_entity = if self.camera_mode == 0 { self.entity_raycast(eye, fwd, ent_max) } else { None };
        self.target = block_hit;
    }

    pub fn eye_pos(&self) -> Vec3 {
        let sneak_off = if self.player.sneaking { 0.14 } else { 0.0 };
        self.player.pos + v3(0.0, PLAYER_EYE - sneak_off, 0.0)
    }

    /// Fraction of the current 50 ms game tick elapsed (0..1); used to interpolate rendered
    /// positions between the previous and current tick for frame-rate independent motion.
    #[inline]
    pub fn tick_alpha(&self) -> f32 {
        (self.tick_accum / TICK_DT).clamp(0.0, 1.0)
    }

    /// Local player feet position interpolated between the previous and current tick.
    pub fn render_player_pos(&self) -> Vec3 {
        self.player.prev_pos.lerp(self.player.pos, self.tick_alpha())
    }

    /// Interpolated eye position used by the camera, screen effects and raycasts so that the
    /// view matches the rendered world at any frame rate.
    pub fn render_eye_pos(&self) -> Vec3 {
        let sneak_off = if self.player.sneaking { 0.14 } else { 0.0 };
        self.render_player_pos() + v3(0.0, PLAYER_EYE - sneak_off, 0.0)
    }

    /// Tracking-interpolation step count for an entity: vanilla living entities (and vehicles)
    /// glide toward server updates over 3 ticks; plain entities (items, projectiles, orbs)
    /// update directly and interpolate over a single tick.
    fn entity_tracking_steps(&self, eid: i32) -> u8 {
        let Some(e) = self.entities.get(&eid) else { return 1 };
        if e.orb {
            return 1;
        }
        let ty = self.entity_type_name(e.type_id);
        if crate::render::entities::mob_def(ty).is_some() {
            3
        } else {
            1
        }
    }

    /// Per-tick interpolation for tracked entities and remote players, mirroring vanilla's
    /// `Entity.resetPosition` + `LivingEntity.lerpPosAndRotation` / `lerpHeadYaw`: keep the
    /// previous tick's transform for rendering and advance 1/steps of the remaining distance
    /// toward the latest server target each tick (constant velocity in steady state).
    fn tick_entity_interpolation(&mut self) {
        let item_ids: HashSet<i32> = self
            .entities
            .values()
            .filter(|e| !e.orb && is_item_entity_name(self.entity_type_name(e.type_id)))
            .map(|e| e.id)
            .collect();
        for e in self.entities.values_mut() {
            if item_ids.contains(&e.id) {
                continue;
            }
            e.prev_x = e.x;
            e.prev_y = e.y;
            e.prev_z = e.z;
            e.prev_yaw = e.yaw;
            e.prev_pitch = e.pitch;
            e.prev_head_yaw = e.head_yaw;
            if e.body_steps > 0 {
                let f = 1.0 / e.body_steps as f64;
                e.x += (e.target_x - e.x) * f;
                e.y += (e.target_y - e.y) * f;
                e.z += (e.target_z - e.z) * f;
                e.yaw = lerp_angle_deg(e.yaw, e.target_yaw, f as f32);
                e.pitch += (e.target_pitch - e.pitch) * (f as f32);
                e.body_steps -= 1;
            }
            if e.head_steps > 0 {
                let f = 1.0 / e.head_steps as f32;
                e.head_yaw = lerp_angle_deg(e.head_yaw, e.target_head_yaw, f);
                e.head_steps -= 1;
            }
        }
        for p in self.remote_players.values_mut() {
            p.prev_x = p.x;
            p.prev_y = p.y;
            p.prev_z = p.z;
            p.prev_yaw = p.yaw;
            p.prev_pitch = p.pitch;
            p.prev_head_yaw = p.head_yaw;
            if p.body_steps > 0 {
                let f = 1.0 / p.body_steps as f64;
                p.x += (p.target_x - p.x) * f;
                p.y += (p.target_y - p.y) * f;
                p.z += (p.target_z - p.z) * f;
                p.yaw = lerp_angle_deg(p.yaw, p.target_yaw, f as f32);
                p.pitch += (p.target_pitch - p.pitch) * (f as f32);
                p.body_steps -= 1;
            }
            if p.head_steps > 0 {
                let f = 1.0 / p.head_steps as f32;
                p.head_yaw = lerp_angle_deg(p.head_yaw, p.target_head_yaw, f);
                p.head_steps -= 1;
            }
        }
    }

    /// True if the tracked entity is a dropped item stack (locally simulated physics).
    fn entity_is_item(&self, eid: i32) -> bool {
        self.entities
            .get(&eid)
            .map(|e| !e.orb && is_item_entity_name(self.entity_type_name(e.type_id)))
            .unwrap_or(false)
    }

    fn is_solid_for_item(&self, state: u16) -> bool {
        if state == 0 {
            return false;
        }
        self.registry.meta_of_state(state as u32).bounding_box == "block"
    }

    /// Advances every dropped item entity by one client tick. Vanilla item entities are
    /// simulated client-side (ItemEntity.tick); the server only sends position/velocity
    /// corrections occasionally (item tracking interval is 20 ticks), so without local
    /// simulation dropped items visibly jump/fall in delayed steps.
    fn tick_item_entities(&mut self) {
        let ids: Vec<i32> = self
            .entities
            .values()
            .filter(|e| !e.orb && is_item_entity_name(self.entity_type_name(e.type_id)))
            .map(|e| e.id)
            .collect();
        for id in ids {
            let Some(mut e) = self.entities.remove(&id) else { continue };
            self.tick_item_entity(&mut e);
            self.entities.insert(id, e);
        }
    }

    /// Port of the client-side part of vanilla 1.21.1 ItemEntity.tick / Entity.move:
    /// gravity (0.04/tick) or water/lava buoyancy, axis-separated AABB collision against
    /// solid blocks (0.25 x 0.25 hitbox), landing zeroes vertical velocity, then friction
    /// (0.98 in air, slipperiness * 0.98 on the ground).
    fn tick_item_entity(&self, e: &mut WorldEntity) {
        e.prev_x = e.x;
        e.prev_y = e.y;
        e.prev_z = e.z;

        // Fluid check over the item's hitbox.
        const HW: f64 = 0.125;
        const H: f64 = 0.25;
        let mut water = false;
        let mut lava = false;
        'fluid: for by in (e.y + 0.01).floor() as i32..=(e.y + H - 0.05).floor() as i32 {
            for bz in (e.z - HW).floor() as i32..=(e.z + HW).floor() as i32 {
                for bx in (e.x - HW).floor() as i32..=(e.x + HW).floor() as i32 {
                    let s = self.get_world_block(bx, by, bz);
                    if s == 0 {
                        continue;
                    }
                    let name = self.registry.state_name(s as u32);
                    if name.contains("water") {
                        water = true;
                        break 'fluid;
                    }
                    if name.contains("lava") {
                        lava = true;
                        break 'fluid;
                    }
                }
            }
        }
        if water {
            e.vx *= 0.99;
            e.vz *= 0.99;
            if e.vy < 0.06 {
                e.vy += 0.0005;
            }
        } else if lava {
            e.vx *= 0.95;
            e.vz *= 0.95;
            if e.vy < 0.06 {
                e.vy += 0.0005;
            }
        } else {
            e.vy -= 0.04;
        }

        let mut on_ground = false;
        // --- Y axis ---
        if e.vy != 0.0 {
            let dy = e.vy;
            let x0 = (e.x - HW).floor() as i32;
            let x1 = (e.x + HW - 1e-7).floor() as i32;
            let z0 = (e.z - HW).floor() as i32;
            let z1 = (e.z + HW - 1e-7).floor() as i32;
            let mut new_y = e.y + dy;
            if dy < 0.0 {
                let from = (e.y - 1e-7).floor() as i32;
                let to = new_y.floor() as i32;
                'down: for by in (to..=from).rev() {
                    let top = (by + 1) as f64;
                    if top > e.y + 1e-6 || new_y >= top {
                        continue;
                    }
                    for bz in z0..=z1 {
                        for bx in x0..=x1 {
                            if self.is_solid_for_item(self.get_world_block(bx, by, bz)) {
                                new_y = top;
                                on_ground = true;
                                break 'down;
                            }
                        }
                    }
                }
            } else {
                let from = (e.y + H - 1e-7).floor() as i32;
                let to = (new_y + H).floor() as i32;
                'up: for by in from..=to {
                    let bottom = by as f64;
                    if bottom < e.y + H - 1e-6 || new_y + H <= bottom {
                        continue;
                    }
                    for bz in z0..=z1 {
                        for bx in x0..=x1 {
                            if self.is_solid_for_item(self.get_world_block(bx, by, bz)) {
                                new_y = bottom - H;
                                break 'up;
                            }
                        }
                    }
                }
            }
            if new_y != e.y + dy {
                e.vy = 0.0;
            }
            e.y = new_y;
        }
        // --- X axis ---
        if e.vx != 0.0 {
            let dx = e.vx;
            let y0 = (e.y + 1e-7).floor() as i32;
            let y1 = (e.y + H - 1e-7).floor() as i32;
            let z0 = (e.z - HW).floor() as i32;
            let z1 = (e.z + HW - 1e-7).floor() as i32;
            let mut new_x = e.x + dx;
            if dx > 0.0 {
                let b0 = (e.x + HW).floor() as i32;
                let b1 = (new_x + HW).floor() as i32;
                'xpos: for bx in b0..=b1 {
                    let face = bx as f64;
                    if face < e.x + HW - 1e-6 || new_x + HW <= face {
                        continue;
                    }
                    for by in y0..=y1 {
                        for bz in z0..=z1 {
                            if self.is_solid_for_item(self.get_world_block(bx, by, bz)) {
                                new_x = face - HW;
                                e.vx = 0.0;
                                break 'xpos;
                            }
                        }
                    }
                }
            } else {
                let b0 = (e.x - HW).floor() as i32;
                let b1 = (new_x - HW).floor() as i32;
                'xneg: for bx in (b1..=b0).rev() {
                    let face = (bx + 1) as f64;
                    if face > e.x - HW + 1e-6 || new_x - HW >= face {
                        continue;
                    }
                    for by in y0..=y1 {
                        for bz in z0..=z1 {
                            if self.is_solid_for_item(self.get_world_block(bx, by, bz)) {
                                new_x = face + HW;
                                e.vx = 0.0;
                                break 'xneg;
                            }
                        }
                    }
                }
            }
            e.x = new_x;
        }
        // --- Z axis ---
        if e.vz != 0.0 {
            let dz = e.vz;
            let y0 = (e.y + 1e-7).floor() as i32;
            let y1 = (e.y + H - 1e-7).floor() as i32;
            let x0 = (e.x - HW).floor() as i32;
            let x1 = (e.x + HW - 1e-7).floor() as i32;
            let mut new_z = e.z + dz;
            if dz > 0.0 {
                let b0 = (e.z + HW).floor() as i32;
                let b1 = (new_z + HW).floor() as i32;
                'zpos: for bz in b0..=b1 {
                    let face = bz as f64;
                    if face < e.z + HW - 1e-6 || new_z + HW <= face {
                        continue;
                    }
                    for by in y0..=y1 {
                        for bx in x0..=x1 {
                            if self.is_solid_for_item(self.get_world_block(bx, by, bz)) {
                                new_z = face - HW;
                                e.vz = 0.0;
                                break 'zpos;
                            }
                        }
                    }
                }
            } else {
                let b0 = (e.z - HW).floor() as i32;
                let b1 = (new_z - HW).floor() as i32;
                'zneg: for bz in (b1..=b0).rev() {
                    let face = (bz + 1) as f64;
                    if face > e.z - HW + 1e-6 || new_z - HW >= face {
                        continue;
                    }
                    for by in y0..=y1 {
                        for bx in x0..=x1 {
                            if self.is_solid_for_item(self.get_world_block(bx, by, bz)) {
                                new_z = face + HW;
                                e.vz = 0.0;
                                break 'zneg;
                            }
                        }
                    }
                }
            }
            e.z = new_z;
        }

        // Friction (vanilla: 0.98 in air, block slipperiness * 0.98 on the ground).
        let mut f = 0.98f64;
        if on_ground {
            let below = self.get_world_block(
                e.x.floor() as i32,
                (e.y - 0.2).floor() as i32,
                e.z.floor() as i32,
            );
            let slip = if below == 0 {
                0.6
            } else {
                let n = self.registry.state_name(below as u32);
                if n == "blue_ice" {
                    0.989
                } else if n.contains("ice") {
                    0.98
                } else if n == "slime_block" {
                    0.8
                } else {
                    0.6
                }
            };
            f = slip * 0.98;
        }
        e.vx *= f;
        e.vz *= f;
        e.vy *= 0.98;
        if on_ground && e.vy < 0.0 {
            e.vy *= -0.5;
        }
        e.on_ground = on_ground;
    }

    fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<BlockTarget> {
        let mut x = origin.x.floor() as i32;
        let mut y = origin.y.floor() as i32;
        let mut z = origin.z.floor() as i32;
        let step_x = if dir.x >= 0.0 { 1 } else { -1 };
        let step_y = if dir.y >= 0.0 { 1 } else { -1 };
        let step_z = if dir.z >= 0.0 { 1 } else { -1 };
        let t_delta_x = if dir.x.abs() > 1e-7 { (1.0 / dir.x).abs() } else { f32::INFINITY };
        let t_delta_y = if dir.y.abs() > 1e-7 { (1.0 / dir.y).abs() } else { f32::INFINITY };
        let t_delta_z = if dir.z.abs() > 1e-7 { (1.0 / dir.z).abs() } else { f32::INFINITY };
        let mut t_max_x = if dir.x.abs() > 1e-7 {
            let bx = if step_x > 0 { (x + 1) as f32 } else { x as f32 };
            (bx - origin.x) / dir.x
        } else {
            f32::INFINITY
        };
        let mut t_max_y = if dir.y.abs() > 1e-7 {
            let by = if step_y > 0 { (y + 1) as f32 } else { y as f32 };
            (by - origin.y) / dir.y
        } else {
            f32::INFINITY
        };
        let mut t_max_z = if dir.z.abs() > 1e-7 {
            let bz = if step_z > 0 { (z + 1) as f32 } else { z as f32 };
            (bz - origin.z) / dir.z
        } else {
            f32::INFINITY
        };
        let mut face = 0u8;
        let mut t = 0.0f32;
        for _ in 0..512 {
            let state = self.get_world_block(x, y, z);
            if state != 0 {
                let m = self.assets.state_model(state as u32, &self.registry);
                if !m.is_water && !m.quads.is_empty() {
                    return Some(BlockTarget {
                        x,
                        y,
                        z,
                        face,
                        dist: t,
                        hit: origin + dir * t,
                    });
                }
            }
            if t_max_x < t_max_y && t_max_x < t_max_z {
                t = t_max_x;
                t_max_x += t_delta_x;
                x += step_x;
                face = if step_x > 0 { 5 } else { 4 }; // entering from WEST/EAST face
            } else if t_max_y < t_max_z {
                t = t_max_y;
                t_max_y += t_delta_y;
                y += step_y;
                face = if step_y > 0 { 0 } else { 1 }; // entering from DOWN/UP face
            } else {
                t = t_max_z;
                t_max_z += t_delta_z;
                z += step_z;
                face = if step_z > 0 { 2 } else { 3 }; // entering from NORTH/SOUTH face
            }
            if t > max_dist {
                break;
            }
        }
        None
    }

    fn handle_block_actions(&mut self, dt: f32, ui_blocks_input: bool) {
        if !self.player.spawned || self.dead {
            return;
        }
        let primary = self.input.primary_down && !ui_blocks_input;
        let secondary = self.input.secondary_down && !ui_blocks_input;
        let entity_target = self.target_entity;

        // -------- attacking entities --------
        // A fresh click always attacks immediately (no dropped clicks while the repeat gate is
        // cooling down); holding the button repeats every 0.42 s.
        let attack_click = self.input.primary_pressed && !ui_blocks_input;
        if entity_target.is_some() && (attack_click || (primary && self.attack_cooldown <= 0.0)) {
            if let Some(eid) = entity_target {
                let mut w = Writer::new();
                w.varint(eid).varint(1).bool(self.player.sneaking);
                self.send_packet(play_c2s::INTERACT, w.into_inner());
                let mut sw = Writer::new();
                sw.varint(0);
                self.send_packet(play_c2s::SWING, sw.into_inner());
                self.attack_cooldown = 0.42;
                self.swing_anim = 0.35;
                let pitch = 0.85 + self.rand_f() * 0.3;
                self.play_sound_at("entity.player.attack.strong", 0.55, pitch, None);
            }
        }

        // -------- breaking --------
        if let Some(mut br) = self.breaking.take() {
            if !primary && !br.sent_stop {
                // Released early: abort.
                if !br.abort_sent {
                    let mut w = Writer::new();
                    let seq = self.next_sequence();
                    w.varint(1).position(br.x, br.y, br.z).i8(br.face as i8).varint(seq);
                    self.send_packet(play_c2s::PLAYER_ACTION, w.into_inner());
                    br.abort_sent = true;
                }
                // drop state
            } else {
                br.elapsed += dt;
                let current_state = self.get_world_block(br.x, br.y, br.z);
                let gone = current_state == 0 || (self.creative && br.sent_stop);
                // Repeated block "hit" thumps while mining (vanilla every 4 ticks, pitch ~0.5).
                if !br.sent_stop && primary && current_state != 0 {
                    br.hit_timer -= dt;
                    if br.hit_timer <= 0.0 {
                        br.hit_timer = 0.22;
                        let pitch = 0.5 + self.rand_f() * 0.12;
                        self.play_block_sound(current_state, "hit", 0.24, pitch, [br.x as f32 + 0.5, br.y as f32 + 0.5, br.z as f32 + 0.5]);
                    }
                }
                // Vanilla calls swingHand while block breaking is active; swingHand restarts
                // the 6-tick swing at its half-way point, so the hand keeps punching until the
                // block breaks (full swing is 0.35 in swing_anim units, half is 0.175).
                if !br.sent_stop && current_state != 0 && primary && self.swing_anim <= 0.175 {
                    self.swing_anim = 0.35;
                }
                if !br.sent_stop && (br.elapsed >= br.total || current_state == 0) {
                    let mut w = Writer::new();
                    let seq = self.next_sequence();
                    w.varint(2).position(br.x, br.y, br.z).i8(br.face as i8).varint(seq);
                    self.send_packet(play_c2s::PLAYER_ACTION, w.into_inner());
                    br.sent_stop = true;
                    br.repeat_wait = 0.12;
                    self.swing_anim = 0.35;
                } else if br.sent_stop {
                    br.repeat_wait -= dt;
                    if br.repeat_wait <= 0.0 || gone {
                        br = BreakState { x: br.x, y: br.y, z: br.z, face: br.face, elapsed: 0.0, total: 0.0, sent_stop: true, abort_sent: false, repeat_wait: 0.0, hit_timer: 0.0 };
                        // drop state; a new block will be started below if still holding
                    } else {
                        self.breaking = Some(br);
                    }
                } else {
                    self.breaking = Some(br);
                }
            }
        }
        if primary && self.breaking.is_none() && entity_target.is_none() {
            if let Some(t) = self.target {
                let state = self.get_world_block(t.x, t.y, t.z);
                if state != 0 {
                    let hardness = self.registry.meta_of_state(state as u32).hardness;
                    let unbreakable = matches!(self.registry.state_name(state as u32), "bedrock" | "barrier" | "end_portal_frame");
                    let total = if self.creative {
                        0.05
                    } else if hardness < 0.0 || unbreakable {
                        3.0
                    } else {
                        (hardness * 0.75).clamp(0.12, 3.0)
                    };
                    let mut w = Writer::new();
                    let seq = self.next_sequence();
                    w.varint(0).position(t.x, t.y, t.z).i8(t.face as i8).varint(seq);
                    self.send_packet(play_c2s::PLAYER_ACTION, w.into_inner());
                    self.breaking = Some(BreakState {
                        x: t.x,
                        y: t.y,
                        z: t.z,
                        face: t.face,
                        elapsed: 0.0,
                        total,
                        sent_stop: false,
                        abort_sent: false,
                        repeat_wait: 0.0,
                        hit_timer: 0.0,
                    });
                    self.swing_anim = 0.3;
                }
            }
        }

        // -------- placing / item use --------
        self.repeat_place_wait = (self.repeat_place_wait - dt).max(0.0);
        let want_place = self.input.secondary_pressed || (secondary && self.repeat_place_wait <= 0.0);
        if want_place && !self.dead {
            self.repeat_place_wait = 0.22;
            let hand = self.use_hand_id();
            let held_name = self
                .use_held_slot(hand as u8)
                .and_then(|s| s.item)
                .map(|it| self.registry.item_name(it.item_id).to_string())
                .unwrap_or_default();
            let is_writable_book = held_name == "writable_book";
            let is_written_book = held_name == "written_book";
            if let Some(eid) = entity_target {
                // Right-click on an entity: interact packet = entity id, action (0 = INTERACT),
                // hand (0 main / 1 offhand), then the sneaking flag.
                let mut w = Writer::new();
                w.varint(eid).varint(0).varint(hand).bool(self.player.sneaking);
                self.send_packet(play_c2s::INTERACT, w.into_inner());
                let mut sw = Writer::new();
                sw.varint(hand);
                self.send_packet(play_c2s::SWING, sw.into_inner());
                if hand == 0 {
                    self.swing_anim = 0.35;
                }
            } else if let Some(t) = self.target {
                // Always send the interaction: with blocks this places, with empty hands or
                // interactive blocks (chests, doors, buttons...) the server decides what happens.
                let mut w = Writer::new();
                w.varint(hand);
                w.position(t.x, t.y, t.z);
                w.varint(t.face as i32);
                w.f32((t.hit.x - t.x as f32).clamp(0.0, 1.0));
                w.f32((t.hit.y - t.y as f32).clamp(0.0, 1.0));
                w.f32((t.hit.z - t.z as f32).clamp(0.0, 1.0));
                w.bool(false);
                let seq = self.next_sequence();
                w.varint(seq);
                self.send_packet(play_c2s::USE_ITEM_ON, w.into_inner());
                // Client-side placement prediction: show the new block immediately; the server
                // block update confirms/adjusts it (or the TTL reverts if the server rejects it).
                if let Some(st) = self.registry.default_state(&held_name).filter(|&s| s != 0) {
                    let target_state = self.get_world_block(t.x, t.y, t.z);
                    let target_name = self.registry.state_name(target_state as u32).to_string();
                    let target_replaceable = target_state == 0
                        || self.registry.meta_of_state(target_state as u32).bounding_box == "empty";
                    let may_place = !is_interactive_block_name(&target_name) || self.player.sneaking;
                    if may_place {
                        let (px, py, pz) = if target_replaceable {
                            (t.x, t.y, t.z)
                        } else {
                            match t.face {
                                0 => (t.x, t.y - 1, t.z),
                                1 => (t.x, t.y + 1, t.z),
                                2 => (t.x, t.y, t.z - 1),
                                3 => (t.x, t.y, t.z + 1),
                                4 => (t.x - 1, t.y, t.z),
                                _ => (t.x + 1, t.y, t.z),
                            }
                        };
                        let cur = self.get_world_block(px, py, pz);
                        let cur_replaceable = cur == 0
                            || self.registry.meta_of_state(cur as u32).bounding_box == "empty";
                        let half = PLAYER_WIDTH * 0.5;
                        let overlap_player = (px as f32) < self.player.pos.x + half
                            && (px as f32 + 1.0) > self.player.pos.x - half
                            && (py as f32) < self.player.pos.y + PLAYER_HEIGHT
                            && (py as f32 + 1.0) > self.player.pos.y
                            && (pz as f32) < self.player.pos.z + half
                            && (pz as f32 + 1.0) > self.player.pos.z - half;
                        let chunk_ok = self
                            .chunks
                            .get(&(px.div_euclid(16), pz.div_euclid(16)))
                            .map(|c| py >= c.min_y && py < c.min_y + c.height)
                            .unwrap_or(false);
                        if cur_replaceable && !overlap_player && chunk_ok {
                            let from = cur;
                            let to = st as u16;
                            self.apply_block_changes(vec![(px, py, pz, to)]);
                            self.pending_place = Some(PendingPlace { x: px, y: py, z: pz, from, to, ttl: 0.6 });
                        }
                    }
                }
                let mut sw = Writer::new();
                sw.varint(hand);
                self.send_packet(play_c2s::SWING, sw.into_inner());
                if hand == 0 {
                    self.swing_anim = 0.35;
                }
                // Books fall through to Item.use when the targeted block does not consume the
                // interaction (vanilla Block.use returns PASS for non-interactive blocks).
                let state = self.get_world_block(t.x, t.y, t.z);
                let block_name = self.registry.state_name(state as u32);
                if !is_interactive_block_name(block_name) {
                    if is_writable_book {
                        self.pending_book_edit = Some(hand as u8);
                        self.send_use_item(hand);
                    } else if is_written_book {
                        self.send_use_item(hand);
                    }
                }
            } else {
                // Right-click in the air: Item.use.
                self.send_use_item(hand);
                let mut sw = Writer::new();
                sw.varint(hand);
                self.send_packet(play_c2s::SWING, sw.into_inner());
                if hand == 0 {
                    self.swing_anim = 0.35;
                }
                if is_writable_book {
                    self.pending_book_edit = Some(hand as u8);
                }
            }
        }
        self.input.primary_pressed = false;
        self.input.secondary_pressed = false;
        self.input.primary_released = false;
        self.input.secondary_released = false;
    }

    pub fn select_slot(&mut self, slot: usize) {
        if slot >= 9 || slot == self.selected_slot {
            return;
        }
        self.selected_slot = slot;
        let mut w = Writer::new();
        w.i16(slot as i16);
        self.send_packet(play_c2s::SET_CARRIED_ITEM, w.into_inner());
    }

    // ------------------------------------------------------------------
    // Inventory & container windows
    // ------------------------------------------------------------------
    fn sync_hotbar_from_player_slots(&mut self) {
        // Server-authoritative hotbar slots (survival sync and creative slot echoes after
        // offhand swaps / drops / creative palette assignments).
        if self.inventory.player_slots.len() < 45 {
            return;
        }
        for i in 0..9 {
            self.hotbar[i] = match self.inventory.player_slots.get(36 + i) {
                Some(sd) => match sd.item {
                    Some(it) => {
                        let name = self.registry.item_name(it.item_id);
                        if name == "air" || name.is_empty() {
                            None
                        } else {
                            Some(ItemStack {
                                item: name.to_string(),
                                item_id: it.item_id,
                                count: it.count.clamp(1, 255) as u8,
                                extras: sd.extras.clone(),
                            })
                        }
                    }
                    None => None,
                },
                None => None,
            };
        }
    }

    fn on_container_content(&mut self, window: u8, state: i32, slots: Vec<crate::mc::slot::SlotData>, carried: crate::mc::slot::SlotData) {
        if window == 0 {
            self.inventory.player_slots = slots.clone();
            self.inventory.player_state_id = state;
            self.sync_hotbar_from_player_slots();
            if self.inventory.window_id == 0 {
                self.inventory.slots = slots;
                self.inventory.carried = carried;
                self.inventory.state_id = state;
            }
        } else if window == self.inventory.window_id {
            self.inventory.slots = slots;
            self.inventory.carried = carried;
            self.inventory.state_id = state;
        }
    }

    fn on_container_slot(&mut self, window: i8, state: i32, slot: i16, item: crate::mc::slot::SlotData) {
        if window == -1 {
            // Cursor stack update; carries the latest server revision too.
            self.inventory.carried = item;
            if self.inventory.window_id != 0 {
                self.inventory.state_id = state;
            }
            return;
        }
        if window == -2 {
            // Direct player-inventory slot update (creative inventory action response).
            if slot >= 0 {
                let idx = slot as usize;
                if idx < self.inventory.player_slots.len() {
                    self.inventory.player_slots[idx] = item.clone();
                }
                if self.inventory.window_id == 0 && idx < self.inventory.slots.len() {
                    self.inventory.slots[idx] = item;
                }
                if (36..45).contains(&idx) {
                    self.sync_hotbar_from_player_slots();
                }
            }
            return;
        }
        let win = window as u8;
        if win == self.inventory.window_id {
            self.inventory.state_id = state;
            if slot == -1 {
                self.inventory.carried = item.clone();
            } else if slot >= 0 {
                let idx = slot as usize;
                if idx < self.inventory.slots.len() {
                    self.inventory.slots[idx] = item.clone();
                }
            }
        }
        if win == 0 {
            self.inventory.player_state_id = state;
            if slot == -1 {
                if self.inventory.window_id == 0 {
                    self.inventory.carried = item.clone();
                }
            } else if slot >= 0 {
                let idx = slot as usize;
                if idx < self.inventory.player_slots.len() {
                    self.inventory.player_slots[idx] = item.clone();
                }
                if self.inventory.window_id == 0 && idx < self.inventory.slots.len() {
                    self.inventory.slots[idx] = item.clone();
                }
                if (36..45).contains(&idx) {
                    self.sync_hotbar_from_player_slots();
                }
            }
        }
    }

    /// Sends a vanilla ClickSlot (container_click) packet. The server is authoritative and
    /// answers with updated slot contents.
    pub fn click_slot(&mut self, slot: i16, button: i8, mode: i32) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.u8(self.inventory.window_id)
            .varint(self.inventory.state_id)
            .i16(slot)
            .i8(button)
            .varint(mode)
            .varint(0); // predicted changed slots (none)
        // Predicted carried stack: our current carried stack (replayed from the exact server
        // bytes). The server resyncs the cursor whenever the resulting stack differs from this,
        // so no client-side slot prediction is needed.
        if self.inventory.carried.raw.is_empty() {
            w.varint(0);
        } else {
            w.bytes(&self.inventory.carried.raw);
        }
        self.send_packet(play_c2s::CONTAINER_CLICK, w.into_inner());
    }

    /// Sends a vanilla ButtonClick (container_button_click) for the open container (enchant
    /// option, stonecutter/loom recipe, lectern page button, ...).
    pub fn click_button(&mut self, button: i32) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.varint(self.inventory.window_id as i32).varint(button);
        self.send_packet(play_c2s::CONTAINER_BUTTON_CLICK, w.into_inner());
    }

    /// Selects a villager trade offer (select_trade).
    pub fn send_select_trade(&mut self, index: i32) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.varint(index);
        self.send_packet(play_c2s::SELECT_TRADE, w.into_inner());
    }

    /// Applies beacon effects (set_beacon). Ids are raw status-effect registry ids (0 = speed, ...).
    pub fn send_set_beacon(&mut self, primary: Option<i32>, secondary: Option<i32>) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        match primary {
            Some(id) => {
                w.bool(true).varint(id);
            }
            None => {
                w.bool(false);
            }
        }
        match secondary {
            Some(id) => {
                w.bool(true).varint(id);
            }
            None => {
                w.bool(false);
            }
        }
        self.send_packet(play_c2s::SET_BEACON, w.into_inner());
    }

    /// Sends the anvil rename text (rename_item).
    pub fn send_rename_item(&mut self, name: &str) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.string(name);
        self.send_packet(play_c2s::RENAME_ITEM, w.into_inner());
    }

    /// Toggles a crafter slot's enabled state (container_slot_state_changed).
    pub fn send_slot_state_changed(&mut self, slot: i32, enabled: bool) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.varint(slot).varint(self.inventory.window_id as i32).bool(enabled);
        self.send_packet(play_c2s::CONTAINER_SLOT_STATE_CHANGED, w.into_inner());
    }

    /// Saves/signs a writable book (edit_book). Slot is the hotbar index 0..8, or 40 for offhand.
    pub fn send_book_update(&mut self, slot: i32, pages: &[String], title: Option<&str>) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.varint(slot).varint(pages.len() as i32);
        for p in pages {
            w.string(p);
        }
        match title {
            Some(t) => {
                w.bool(true).string(t);
            }
            None => {
                w.bool(false);
            }
        }
        self.send_packet(play_c2s::EDIT_BOOK, w.into_inner());
    }

    /// Commits sign text (sign_update) for the front or back of a sign.
    pub fn send_sign_update(&mut self, pos: (i32, i32, i32), front: bool, lines: &[String; 4]) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.position(pos.0, pos.1, pos.2).bool(front);
        for l in lines {
            w.string(l);
        }
        self.send_packet(play_c2s::SIGN_UPDATE, w.into_inner());
        // Optimistically update the local block entity so the sign shows the new text at once.
        use crate::world::signs::SignEntity;
        let entry = self.block_entities.entry(pos).or_insert_with(|| BlockEntity::Sign(SignEntity::default()));
        if let BlockEntity::Sign(sign) = entry {
            let mut t = if front { sign.front.clone() } else { sign.back.clone() };
            t.messages = lines.clone();
            if front {
                sign.front = t;
            } else {
                sign.back = t;
            }
        }
    }

    /// Sends a vanilla UseItem (player_interact_item) packet for the given hand.
    pub fn send_use_item(&mut self, hand: i32) {
        if !self.is_in_game() {
            return;
        }
        let seq = self.next_sequence();
        let yaw = wrap_yaw(self.player.yaw + 180.0);
        let mut w = Writer::new();
        w.varint(hand).varint(seq).f32(yaw).f32(self.player.pitch);
        self.send_packet(play_c2s::USE_ITEM, w.into_inner());
    }

    /// Slot data of the item in the given hand (0 = selected hotbar slot, 1 = offhand).
    pub fn use_held_slot(&self, hand: u8) -> Option<crate::mc::slot::SlotData> {
        let idx = if hand == 0 { 36 + self.selected_slot } else { 45 };
        self.inventory.player_slots.get(idx).filter(|s| !s.is_empty()).cloned()
    }

    fn horse_screen_title(&self, horse_id: i32) -> String {
        if let Some(e) = self.entities.get(&horse_id) {
            if let Some(raw) = self.entity_types.get(e.type_id.max(0) as usize) {
                let short = raw.rsplit(':').next().unwrap_or(raw);
                let pretty = short
                    .split('_')
                    .filter(|w| !w.is_empty())
                    .map(|w| {
                        let mut c = w.chars();
                        match c.next() {
                            Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                            None => String::new(),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if !pretty.is_empty() {
                    return pretty;
                }
            }
        }
        "Horse".into()
    }

    /// Closes any server-opened container locally (restoring the player inventory view).
    pub fn close_inventory_local(&mut self) {
        let inv = &mut self.inventory;
        inv.window_id = 0;
        inv.title.clear();
        inv.container_type = 0;
        inv.slots = inv.player_slots.clone();
        inv.carried = crate::mc::slot::SlotData::empty();
        inv.state_id = inv.player_state_id;
        inv.server_opened = false;
        inv.props.clear();
        inv.merchant = None;
        inv.horse_columns = 0;
        inv.horse_entity = 0;
    }

    /// User-initiated close: tells the server when a container window is open.
    pub fn close_inventory_screen(&mut self) {
        if !self.is_in_game() {
            return;
        }
        if self.inventory.window_id != 0 {
            let mut w = Writer::new();
            w.u8(self.inventory.window_id);
            self.send_packet(play_c2s::CLOSE_CONTAINER, w.into_inner());
        }
        self.close_inventory_local();
    }

    pub fn send_chat_input(&mut self, text: &str) {
        let msg = text.trim();
        if msg.is_empty() || !self.is_in_game() {
            return;
        }
        self.chat_history.push(msg.to_string());
        if self.chat_history.len() > 100 {
            self.chat_history.remove(0);
        }
        if let Some(cmd) = msg.strip_prefix('/') {
            // 1.21.1's chat_command packet carries the command line without the leading slash.
            let mut w = Writer::new();
            w.string(cmd);
            self.send_packet(play_c2s::CHAT_COMMAND, w.into_inner());
        } else {
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let mut w = Writer::new();
            w.string(msg).i64(now_ms).i64(0).bool(false);
            w.varint(0); // offset / acknowledged message count
            w.bytes(&[0, 0, 0]); // last seen 20 bits
            self.send_packet(play_c2s::CHAT_MESSAGE, w.into_inner());
        }
    }

    pub fn respawn(&mut self) {
        if !self.is_in_game() {
            return;
        }
        let mut w = Writer::new();
        w.varint(0); // perform respawn
        self.send_packet(play_c2s::CLIENT_COMMAND, w.into_inner());
    }

    /// Creative palette assignment (also used to stock a default hotbar on join).
    pub fn set_creative_slot(&mut self, hotbar_slot: usize, item_name: &str) {
        if hotbar_slot >= 9 || !self.is_in_game() {
            return;
        }
        let Some(item_id) = self.registry.item_id(item_name) else { return };
        self.hotbar[hotbar_slot] = Some(ItemStack {
            item: item_name.to_string(),
            item_id,
            count: 1,
            extras: crate::mc::slot::SlotExtras::default(),
        });
        if self.creative {
            let mut w = Writer::new();
            w.i16(36 + hotbar_slot as i16);
            w.varint(1).varint(item_id).varint(0).varint(0);
            self.send_packet(play_c2s::SET_CREATIVE_SLOT, w.into_inner());
        }
    }

    pub fn stock_default_hotbar(&mut self) {
        if !self.creative {
            return;
        }
        let items = [
            "grass_block",
            "stone",
            "oak_planks",
            "oak_log",
            "glass",
            "oak_stairs",
            "torch",
            "white_wool",
            "bricks",
        ];
        for (i, it) in items.iter().enumerate() {
            // Directly set without waiting for server (still send packets).
            self.set_creative_slot(i, it);
        }
    }

    // ------------------------------------------------------------------
    // Render bridge update
    // ------------------------------------------------------------------
    /// Collects sign block entities near the camera for the in-world text renderer.
    fn collect_sign_render(&self, cam_pos: crate::math::Vec3, daylight: f32) -> Vec<crate::render::SignRenderData> {
        let mut out = Vec::new();
        for (pos, be) in &self.block_entities {
            let BlockEntity::Sign(sign) = be;
            if sign.front.is_blank() && sign.back.is_blank() {
                continue;
            }
            let dx = pos.0 as f32 + 0.5 - cam_pos.x;
            let dy = pos.1 as f32 + 0.5 - cam_pos.y;
            let dz = pos.2 as f32 + 0.5 - cam_pos.z;
            if dx * dx + dy * dy + dz * dz > 80.0 * 80.0 {
                continue;
            }
            let state = self.get_world_block(pos.0, pos.1, pos.2);
            let name = self.registry.state_name(state as u32);
            if !name.ends_with("_sign") {
                continue;
            }
            let props = self.registry.state_props_of(state as u32);
            let hanging = name.contains("hanging");
            let wall = name.contains("wall");
            let rotation_deg = if wall {
                match props.iter().find(|(k, _)| k == "facing").map(|(_, v)| v.as_str()) {
                    Some("south") => 0.0,
                    Some("west") => 90.0,
                    Some("north") => 180.0,
                    Some("east") => 270.0,
                    _ => 0.0,
                }
            } else {
                props.iter().find(|(k, _)| k == "rotation").and_then(|(_, v)| v.parse::<f32>().ok()).unwrap_or(0.0) * 22.5
            };
            let cx = pos.0.div_euclid(16);
            let cz = pos.2.div_euclid(16);
            let mut light = 1.0f32;
            if let Some(ch) = self.chunks.get(&(cx, cz)) {
                let lx = pos.0.rem_euclid(16);
                let lz = pos.2.rem_euclid(16);
                let sky = ch.sky_light_at(lx, pos.1, lz) as f32 / 15.0;
                let blk = ch.block_light_at(lx, pos.1, lz) as f32 / 15.0;
                light = (sky * (0.22 + 0.78 * daylight)).max(blk).clamp(0.22, 1.0);
            }
            out.push(crate::render::SignRenderData {
                pos: [pos.0 as f32, pos.1 as f32, pos.2 as f32],
                rotation_deg,
                hanging,
                wall,
                front: sign.front.messages.clone(),
                back: sign.back.messages.clone(),
                front_color: sign.front.color,
                back_color: sign.back.color,
                front_glow: sign.front.glowing,
                back_glow: sign.back.glowing,
                light,
            });
        }
        out
    }

    fn update_bridge(&mut self) {
        let (w, h) = {
            let b = self.bridge.lock().unwrap();
            (b.screen_dimensions[0].max(1.0), b.screen_dimensions[1].max(1.0))
        };
        let aspect = w / h;
        let alpha = self.tick_alpha() as f64;
        let alpha_f = alpha as f32;
        let fov_rad = (self.settings.fov.clamp(30.0, 120.0) * lerp_f32(self.prev_fov_multiplier, self.fov_multiplier, alpha_f).clamp(0.1, 2.0)).to_radians();
        let (fwd, right, up) = camera_basis(self.player.yaw, self.player.pitch);
        let eye = self.render_eye_pos();
        let rpos = self.render_player_pos();
        let cam_mode = self.camera_mode;
        // First-person or third-person camera (behind / in front of the player, with obstruction
        // pull-in for the behind camera).
        let (cam_pos, vfwd, vright, vup) = if cam_mode == 1 {
            let mut dist = 4.0f32;
            if let Some(hit) = self.raycast(eye, -fwd, 4.0) {
                dist = ((hit.hit - eye).length() - 0.25).clamp(0.6, 4.0);
            }
            (eye + (-fwd) * dist, fwd, right, up)
        } else if cam_mode == 2 {
            (eye + fwd * 3.2, -fwd, -right, up)
        } else {
            (eye, fwd, right, up)
        };
        let far = (self.settings.base_render_distance as f32 * 16.0 * 2.5).clamp(256.0, 1024.0);
        let proj = Mat4::perspective(fov_rad, aspect, 0.05, far);
        // Vanilla GameRenderer.bobView: view-space translate + Z/X rotation driven by the
        // player's horizontal speed and stride distance (same transform for world and hand).
        let bob = {
            let p = &self.player;
            let f = p.horizontal_speed - p.prev_horizontal_speed;
            let g = -(p.horizontal_speed + f * alpha_f);
            let h = lerp_f32(p.prev_stride_distance, p.stride_distance, alpha_f);
            let tx = (g * std::f32::consts::PI).sin() * h * 0.5;
            let ty = -(g * std::f32::consts::PI).cos().abs() * h;
            let rz = (g * std::f32::consts::PI).sin() * h * 3.0;
            let rx = ((g * std::f32::consts::PI - 0.2).cos().abs() * h) * 5.0;
            mat4_view_bob(tx, ty, rz, rx)
        };
        let view = bob.mul(Mat4::look_at(cam_pos, cam_pos + vfwd, v3(0.0, 1.0, 0.0)));
        let vp = proj.mul(view);
        let env = sky_env((self.day_time_view as i64).max(0));
        let rd = self.effective_render_distance();
        let fog_end = (rd as f32 * 16.0).max(32.0);
        let fog_start = fog_end * 0.62;
        let underwater = self.get_world_block(
            rpos.x.floor() as i32,
            (rpos.y + PLAYER_EYE).floor() as i32,
            rpos.z.floor() as i32,
        ) == self.registry.water_state as u16;
        let time = self.time_seconds;

        // ----- resolve held items first (needs &mut self for dynamic item-atlas tiles) -----
        // Reuse the scratch maps/vec instead of allocating four HashMaps and four Vecs per frame.
        let mut entity_held = std::mem::take(&mut self.held_scratch);
        let mut entity_offhand = std::mem::take(&mut self.offhand_scratch);
        let mut remote_held = std::mem::take(&mut self.remote_held_scratch);
        let mut remote_offhand = std::mem::take(&mut self.remote_offhand_scratch);
        entity_held.clear();
        entity_offhand.clear();
        remote_held.clear();
        remote_offhand.clear();
        let mut slots = std::mem::take(&mut self.slots_scratch);
        slots.clear();
        slots.extend(self.entities.values().filter(|e| !e.dying).map(|e| (e.id, e.equip[0])));
        for (id, slot) in slots.drain(..) {
            if let Some(h) = self.held_render(slot) {
                entity_held.insert(id, h);
            }
        }
        slots.extend(self.entities.values().filter(|e| !e.dying).map(|e| (e.id, e.equip[1])));
        for (id, slot) in slots.drain(..) {
            if let Some(h) = self.held_render(slot) {
                entity_offhand.insert(id, h);
            }
        }
        slots.extend(self.remote_players.iter().map(|(id, p)| (*id, p.equip[0])));
        for (id, slot) in slots.drain(..) {
            if let Some(h) = self.held_render(slot) {
                remote_held.insert(id, h);
            }
        }
        slots.extend(self.remote_players.iter().map(|(id, p)| (*id, p.equip[1])));
        for (id, slot) in slots.drain(..) {
            if let Some(h) = self.held_render(slot) {
                remote_offhand.insert(id, h);
            }
        }
        self.slots_scratch = slots;
        let self_equip_slots = self.local_player_equip();
        let self_equip = self.equip_render(&self_equip_slots);
        let self_held = self.held_render(self.hotbar[self.selected_slot].as_ref().map(|s| (s.item_id, s.count as i32)));
        let self_off_held = self.offhand_stack().and_then(|s| self.held_render(Some((s.item_id, s.count as i32))));

        // Armor layer textures needed by visible players / mobs.
        let mut armor_needed = std::mem::take(&mut self.armor_scratch);
        armor_needed.clear();
        for p in self.remote_players.values() {
            armor_needed.push(self.equip_render(&p.equip));
        }
        for e in self.entities.values() {
            if crate::render::entities::mob_def(self.entity_type_name(e.type_id)).is_some() {
                armor_needed.push(self.equip_render(&e.equip));
            }
        }
        if cam_mode != 0 {
            armor_needed.push(self_equip);
        }
        for i in 0..armor_needed.len() {
            self.collect_armor_uploads(armor_needed[i]);
        }
        self.armor_scratch = armor_needed;

        // ----- players (remote + local body in third person) -----
        let mut players: Vec<PlayerRender> = Vec::new();
        for (id, p) in &self.remote_players {
            let px = p.prev_x + (p.x - p.prev_x) * alpha;
            let py = p.prev_y + (p.y - p.prev_y) * alpha;
            let pz = p.prev_z + (p.z - p.prev_z) * alpha;
            let pyaw = lerp_angle_deg(p.prev_yaw, p.yaw, alpha_f);
            let ppitch = p.prev_pitch + (p.pitch - p.prev_pitch) * alpha_f;
            let phead = lerp_angle_deg(p.prev_head_yaw, p.head_yaw, alpha_f);
            let (sky, block) = self.light_at_pos(px, py + 1.0, pz);
            players.push(PlayerRender {
                pos: [px as f32, py as f32, pz as f32],
                yaw: pyaw,
                pitch: ppitch,
                head_yaw: phead,
                skin_id: p.uuid,
                slim: p.slim,
                sneaking: p.sneaking,
                walk_phase: p.walk_phase,
                walk_amp: p.walk_amp,
                light_sky: sky,
                light_block: block,
                is_self: false,
                equip: self.equip_render(&p.equip),
                held: remote_held.get(id).copied(),
                off_held: remote_offhand.get(id).copied(),
                hurt: p.hurt.clamp(0.0, 1.0),
                death: 0.0,
                riding: false,
            });
        }
        if cam_mode != 0 {
            let (sky, block) = self.light_at_pos(rpos.x as f64, rpos.y as f64 + 1.0, rpos.z as f64);
            // `player.yaw` is the camera yaw (0 = north, -Z); the body model uses vanilla yaw
            // (0 = south, +Z), so add 180 degrees.
            let body_yaw = wrap_yaw(self.player.yaw + 180.0);
            players.push(PlayerRender {
                pos: rpos.to_array(),
                yaw: body_yaw,
                pitch: self.player.pitch,
                head_yaw: body_yaw,
                skin_id: 0,
                slim: false,
                sneaking: self.player.sneaking,
                walk_phase: self.hand_bob_phase,
                walk_amp: self.hand_bob_amp,
                light_sky: sky,
                light_block: block,
                is_self: true,
                equip: self_equip,
                held: self_held,
                off_held: self_off_held,
                hurt: 0.0,
                death: 0.0,
                riding: self.local_riding.is_some(),
            });
        }

        // ----- first-person hand: empty arm and held items (vanilla HeldItemRenderer) -----
        let swing_progress = if self.swing_anim > 0.0 {
            (1.0 - self.swing_anim / 0.35).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (hsky, hblk) = self.light_at_pos(
            (eye.x + fwd.x * 0.6) as f64,
            (eye.y + fwd.y * 0.6) as f64,
            (eye.z + fwd.z * 0.6) as f64,
        );
        // Take/put-back avoids cloning the rendered stacks just to satisfy the &mut self borrow.
        let main_stack = self.hand_main_rendered.take();
        let main_item = main_stack.as_ref().and_then(|s| self.hand_item_render(s));
        self.hand_main_rendered = main_stack;
        let off_stack = self.hand_off_rendered.take();
        let off_item = off_stack.as_ref().and_then(|s| self.hand_item_render(s));
        self.hand_off_rendered = off_stack;
        let hand = crate::render::HandRender {
            swing_main: swing_progress,
            swing_off: 0.0,
            equip_main: 1.0 - lerp_f32(self.prev_hand_main_equip, self.hand_main_equip, alpha_f),
            equip_off: 1.0 - lerp_f32(self.prev_hand_off_equip, self.hand_off_equip, alpha_f),
            light_sky: hsky,
            light_block: hblk,
            fov_scale: ((fov_rad * 0.5).tan() / (35.0f32.to_radians().tan())).clamp(0.2, 4.0),
            arm_main: main_item.is_none(),
            main_item,
            off_item,
        };
        let hand_block = if cam_mode != 0 {
            None
        } else {
            crate::render::player::build_first_person_item_mesh(
                &self.assets,
                &self.registry,
                &hand,
                eye.to_array(),
                right.to_array(),
                up.to_array(),
                fwd.to_array(),
            )
        };

        // ----- mobs + held items in hands -----
        let mut mobs: Vec<crate::render::MobRender> = Vec::new();
        let mut mob_skins_needed: Vec<(u16, &'static str, u128, bool)> = Vec::new();
        let mut held_draws: Vec<crate::render::entities::HeldItemDraw> = Vec::new();
        for p in &players {
            for (item, main) in [(&p.held, true), (&p.off_held, false)] {
                if let Some(h) = item {
                    held_draws.push(crate::render::entities::HeldItemDraw {
                        pos: hand_position(p.pos, p.yaw, if main { 1.0 } else { 0.92 }, main),
                        yaw: p.yaw,
                        block_state: h.block_state,
                        sprite_uv: h.sprite_uv,
                        sky: p.light_sky,
                        block: p.light_block,
                        scale: if main { 1.0 } else { 0.85 },
                    });
                }
            }
        }
        // Move the entity map out for the duration of this loop (none of the helpers called
        // below read `self.entities`), so entities are not cloned every frame.
        let entities = std::mem::take(&mut self.entities);
        for e in entities.values() {
            if e.orb {
                continue;
            }
            let ty = self.entity_type_name(e.type_id).to_string();
            let Some((kind, def)) = crate::render::entities::mob_def(&ty) else { continue };
            let dx = e.x - eye.x as f64;
            let dy = e.y - eye.y as f64;
            let dz = e.z - eye.z as f64;
            if dx * dx + dy * dy + dz * dz > 80.0 * 80.0 {
                continue;
            }
            if !self.mob_skins_uploaded.contains(&kind) {
                mob_skins_needed.push((kind, def.texture, crate::render::entities::mob_skin_id(kind), true));
            }
            if !def.overlay_texture.is_empty() && !self.mob_skins_uploaded.contains(&(kind | 0x8000)) {
                mob_skins_needed.push((kind | 0x8000, def.overlay_texture, crate::render::entities::mob_overlay_skin_id(kind), true));
            }
            let base_skin = if let Some(zombie) = crate::render::entities::is_villager_type(&ty) {
                self.villager_skin(zombie, e.vtype, e.vprof)
            } else {
                crate::render::entities::mob_skin_id(kind)
            };
            let base_skin2 = if def.overlay_texture.is_empty() { 0 } else { crate::render::entities::mob_overlay_skin_id(kind) };
            let mut vis = self.resolve_mob_variant(&ty, kind, def, e, base_skin, base_skin2);
            // Upload extra feature-layer textures (charged creeper, collars, saddles, armor…).
            {
                use crate::render::entities as fe;
                let a = &e.anim.mob;
                if ty == "minecraft:creeper" && a.charged {
                    self.energy_swirl_skin(fe::EXTRA_CREEPER_ARMOR, "textures/entity/creeper/creeper_armor.png");
                }
                if ty == "minecraft:breeze" {
                    self.variant_tex_skin(fe::EXTRA_BREEZE_EYES, "textures/entity/breeze/breeze_eyes.png");
                }
                if ty == "minecraft:ender_dragon" {
                    self.variant_tex_skin(fe::EXTRA_DRAGON_EYES, "textures/entity/enderdragon/dragon_eyes.png");
                }
                if ty == "minecraft:iron_golem" && a.golem_crack > 0 {
                    const CR: [&str; 3] = ["low", "medium", "high"];
                    let c = (a.golem_crack.clamp(1, 3) - 1) as usize;
                    self.variant_tex_skin(
                        fe::EXTRA_IRON_CRACK_BASE + c as u128,
                        &format!("textures/entity/iron_golem/iron_golem_crackiness_{}.png", CR[c]),
                    );
                }
                if ty == "minecraft:snow_golem" && a.snow_pumpkin {
                    self.pumpkin_skin();
                }
                if ty == "minecraft:wither" {
                    let i = a.wither_invul;
                    if i > 0 && (i > 80 || (i / 5) % 2 != 1) {
                        vis.skin_id = self.variant_tex_skin(fe::EXTRA_WITHER_INVUL, "textures/entity/wither/wither_invulnerable.png");
                    }
                }
                if ty == "minecraft:wolf" {
                    if a.wolf_armor {
                        self.variant_tex_skin(fe::EXTRA_WOLF_ARMOR, "textures/entity/wolf/wolf_armor.png");
                    }
                    if a.wolf_collar < 16 {
                        self.collar_skin(false, a.wolf_collar);
                    }
                }
                if ty == "minecraft:cat" && a.cat_collar < 16 {
                    self.collar_skin(true, a.cat_collar);
                }
                if ty == "minecraft:pig" && a.saddled {
                    self.variant_tex_skin(fe::EXTRA_PIG_SADDLE, "textures/entity/pig/pig_saddle.png");
                }
                if ty == "minecraft:strider" && a.saddled {
                    self.variant_tex_skin(fe::EXTRA_STRIDER_SADDLE, "textures/entity/strider/strider_saddle.png");
                }
                if ty == "minecraft:wither" && a.wither_overlay {
                    self.energy_swirl_skin(fe::EXTRA_WITHER_ARMOR, "textures/entity/wither/wither_armor.png");
                }
                if a.horse_armor > 0 {
                    const HA: [&str; 4] = ["leather", "iron", "gold", "diamond"];
                    let m = (a.horse_armor.clamp(1, 4) - 1) as usize;
                    self.variant_tex_skin(fe::EXTRA_HORSE_ARMOR_BASE + m as u128, &format!("textures/entity/horse/armor/horse_armor_{}.png", HA[m]));
                }
                if a.llama_decor < 16 {
                    const LC: [&str; 16] = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"];
                    let c = a.llama_decor as usize;
                    self.variant_tex_skin(fe::EXTRA_LLAMA_DECOR_BASE + c as u128, &format!("textures/entity/llama/decor/{}.png", LC[c]));
                } else if a.llama_decor == 16 {
                    self.variant_tex_skin(fe::EXTRA_TRADER_LLAMA_DECOR, "textures/entity/llama/decor/trader_llama.png");
                }
            }
            let ex = e.prev_x + (e.x - e.prev_x) * alpha;
            let ey = e.prev_y + (e.y - e.prev_y) * alpha;
            let ez = e.prev_z + (e.z - e.prev_z) * alpha;
            let eyaw = lerp_angle_deg(e.prev_yaw, e.yaw, alpha_f);
            let epitch = e.prev_pitch + (e.pitch - e.prev_pitch) * alpha_f;
            let ehead = lerp_angle_deg(e.prev_head_yaw, e.head_yaw, alpha_f);
            let (sky, blk) = self.light_at_pos(ex, ey + 1.0, ez);
            let equip = self.equip_render(&e.equip);
            self.collect_armor_uploads(equip);
            let held = entity_held.get(&e.id).copied();
            let off_held = entity_offhand.get(&e.id).copied();
            for (item, main) in [(&held, true), (&off_held, false)] {
                if let Some(h) = item {
                    let hand_h = (def.height * 0.58 * vis.body_scale).clamp(0.3, 1.35);
                    held_draws.push(crate::render::entities::HeldItemDraw {
                        pos: hand_position([ex as f32, ey as f32, ez as f32], eyaw, hand_h, main),
                        yaw: eyaw,
                        block_state: h.block_state,
                        sprite_uv: h.sprite_uv,
                        sky,
                        block: blk,
                        scale: (if main { 0.85 } else { 0.72 } * def.scale * vis.body_scale).max(0.3),
                    });
                }
            }
            mobs.push(crate::render::MobRender {
                pos: [ex as f32, ey as f32, ez as f32],
                yaw: eyaw,
                head_yaw: ehead,
                pitch: epitch,
                kind,
                walk_phase: e.walk_phase,
                walk_amp: e.walk_amp,
                light_sky: sky,
                light_block: blk,
                skin_id: vis.skin_id,
                skin_id2: vis.skin_id2,
                equip,
                held,
                off_held,
                hurt: e.hurt.clamp(0.0, 1.0),
                death: if e.dying { (e.death_t / 0.75).clamp(0.0, 1.0) } else { 0.0 },
                size: if e.variant > 0.5 { e.variant } else { 1.0 },
                age: e.age,
                body_scale: vis.body_scale,
                pose: vis.pose,
                peek: vis.peek,
                armor_pose: vis.armor_pose,
                puff: vis.puff,
                large: vis.large,
                cold: vis.cold,
                astand: vis.astand,
                horns: vis.horns,
                subtype: vis.subtype,
                anim: e.anim.mob,
            });
        }
        self.entities = entities;
        for (kind, tex, skin_id, native) in mob_skins_needed {
            self.mob_skins_uploaded.insert(kind);
            if let Some((w, h, rgba)) = self.assets.jar_png(tex) {
                self.pending_skin_uploads.push(crate::render::SkinUpload { id: skin_id, width: w, height: h, rgba, native });
            }
        }

        // ----- dropped items, projectiles and experience orbs -----
        let mut item_requests: Vec<(f64, f64, f64, f32, f32, String, bool, Option<crate::mc::slot::SlotExtras>)> = Vec::new();
        let mut block_ent_requests: Vec<(f64, f64, f64, u16)> = Vec::new();
        let mut special_entities: Vec<(String, [f32; 3], f32)> = Vec::new();
        let mut frame_reqs: Vec<([f32; 3], f32, f32, Option<(String, crate::mc::slot::SlotExtras)>, u8, bool, u8, u8)> = Vec::new();
        for e in self.entities.values() {
            let ex = e.prev_x + (e.x - e.prev_x) * alpha;
            let ey = e.prev_y + (e.y - e.prev_y) * alpha;
            let ez = e.prev_z + (e.z - e.prev_z) * alpha;
            let bty = if e.orb { "" } else { self.entity_type_name(e.type_id) };
            if bty == "minecraft:falling_block" && e.data > 0 && e.data <= u16::MAX as i32 {
                block_ent_requests.push((ex, ey, ez, e.data as u16));
            } else if bty == "minecraft:tnt" {
                if let Some(st) = self.registry.default_state("tnt") {
                    block_ent_requests.push((ex, ey, ez, st as u16));
                }
            }
            // Special non-mob entities using their own entity textures.
            let special = match bty {
                "minecraft:shulker_bullet" => Some(("entity/shulker/spark", 0.05f32, 0.16f32)),
                "minecraft:llama_spit" => Some(("entity/llama/spit", 0.05, 0.15)),
                "minecraft:evoker_fangs" => Some(("entity/illager/evoker_fangs", 0.32, 0.42)),
                "minecraft:fishing_bobber" => Some(("entity/fishing_hook", 0.0, 0.11)),
                _ => None,
            };
            if let Some((tex, yoff, half)) = special {
                let dx = ex - eye.x as f64;
                let dy = ey - eye.y as f64;
                let dz = ez - eye.z as f64;
                if dx * dx + dy * dy + dz * dz <= 64.0 * 64.0 {
                    special_entities.push((tex.to_string(), [ex as f32, ey as f32 + yoff, ez as f32], half));
                }
            }
            if bty == "minecraft:item_frame" || bty == "minecraft:glow_item_frame" {
                let dx = ex - eye.x as f64;
                let dy = ey - eye.y as f64;
                let dz = ez - eye.z as f64;
                if dx * dx + dy * dy + dz * dz <= 64.0 * 64.0 {
                    let (sky, blk) = self.light_at_pos(ex, ey, ez);
                    let rotation = e
                        .mints
                        .iter()
                        .find(|(i, v)| *i == 9 && (0..=7).contains(v))
                        .map(|(_, v)| *v as u8)
                        .unwrap_or(0);
                    let item = e.item.and_then(|slot| {
                        let name = self.registry.item_name(slot.item_id).to_string();
                        if name.is_empty() || name == "air" {
                            None
                        } else {
                            Some((name, e.item_extras.clone()))
                        }
                    });
                    frame_reqs.push((
                        [ex as f32, ey as f32, ez as f32],
                        e.yaw,
                        e.pitch,
                        item,
                        rotation,
                        bty == "minecraft:glow_item_frame",
                        sky,
                        blk,
                    ));
                }
            }
            let ty = if e.orb { "minecraft:experience_orb" } else { self.entity_type_name(e.type_id) };
            if ty == "minecraft:item" || ty == "item" {
                let Some(slot) = e.item else { continue };
                let name = self.registry.item_name(slot.item_id).to_string();
                if name.is_empty() || name == "air" {
                    continue;
                }
                let dx = ex - eye.x as f64;
                let dy = ey - eye.y as f64;
                let dz = ez - eye.z as f64;
                if dx * dx + dy * dy + dz * dz > 64.0 * 64.0 {
                    continue;
                }
                item_requests.push((ex, ey, ez, e.age, e.id as f32, name, false, Some(e.item_extras.clone())));
            } else if let Some(item_name) = crate::render::entities::projectile_item(ty) {
                let dx = ex - eye.x as f64;
                let dy = ey - eye.y as f64;
                let dz = ez - eye.z as f64;
                if dx * dx + dy * dy + dz * dz > 96.0 * 96.0 {
                    continue;
                }
                item_requests.push((ex, ey, ez, e.age, e.id as f32, item_name.to_string(), true, None));
            }
        }
        let mut draws: Vec<crate::render::entities::DroppedItemDraw> = Vec::with_capacity(item_requests.len());
        for (x, y, z, age, idf, name, billboard, extras) in item_requests {
            let is_block = !billboard && self.registry.default_state(&name).is_some();
            let sprite_uv = if is_block {
                None
            } else if let Some(ex) = extras.as_ref() {
                self.item_uv_with_extras(&name, ex)
            } else {
                self.item_uv(&name)
            };
            let (sky, blk) = self.light_at_pos(x, y + 0.25, z);
            let bob = if billboard { 0.0 } else { ((age * 2.2 + idf * 1.31) as f64).sin() * 0.045 };
            let spin = age * 2.4 + idf * 1.3;
            let center = [x as f32, (y + if billboard { 0.03 } else { 0.17 }) as f32 + bob as f32, z as f32];
            let size = if billboard {
                if name == "arrow" || name == "trident" {
                    0.20
                } else if name == "fire_charge" || name == "snowball" || name == "egg" || name == "ender_pearl" || name == "ender_eye" {
                    0.13
                } else {
                    0.16
                }
            } else {
                0.0
            };
            draws.push(crate::render::entities::DroppedItemDraw { center, spin, item_name: name, sprite_uv, sky, block: blk, billboard, size });
        }
        let mut world_items = crate::render::entities::build_dropped_items(&self.assets, &self.registry, &draws, vright.to_array(), vup.to_array());
        if !special_entities.is_empty() || !frame_reqs.is_empty() {
            let mut emesh = crate::render::HandBlockMesh::default();
            for (tex, center, half) in special_entities {
                let layer = self.assets.texture_layer(&tex);
                let (sky, blk) = self.light_at_pos(center[0] as f64, center[1] as f64, center[2] as f64);
                crate::render::entities::append_atlas_billboard(
                    layer,
                    center,
                    half,
                    vright.to_array(),
                    vup.to_array(),
                    sky,
                    blk,
                    &mut emesh,
                );
            }
            let wood_layer = self.assets.texture_layer("block/birch_planks");
            let mut frame_draws = Vec::new();
            for (center, yaw, pitch, item, rotation, glow, sky, blk) in frame_reqs {
                let yr = yaw.to_radians();
                let pr = pitch.to_radians();
                let right = [yr.cos(), 0.0, yr.sin()];
                let normal = [-yr.sin() * pr.cos(), -pr.sin(), yr.cos() * pr.cos()];
                let up = [
                    normal[1] * right[2] - normal[2] * right[1],
                    normal[2] * right[0] - normal[0] * right[2],
                    normal[0] * right[1] - normal[1] * right[0],
                ];
                let item_uv = item.and_then(|(name, extras)| self.item_uv_with_extras(&name, &extras));
                let back_tex = if glow { "block/glow_item_frame" } else { "block/item_frame" };
                frame_draws.push(crate::render::entities::ItemFrameDraw {
                    center,
                    right,
                    up,
                    normal,
                    back_layer: self.assets.texture_layer(back_tex),
                    wood_layer,
                    item_uv,
                    rotation,
                    sky,
                    block_l: blk,
                });
            }
            crate::render::entities::append_item_frames(&frame_draws, &mut emesh);
            match world_items.as_mut() {
                Some(w) => crate::render::entities::merge_item_mesh(w, &emesh),
                None => world_items = Some(emesh),
            }
        }
        if !block_ent_requests.is_empty() {
            let mut bmesh = crate::render::HandBlockMesh::default();
            for (x, y, z, st) in block_ent_requests {
                crate::render::entities::append_block_cube(&self.assets, &self.registry, st, [x as f32, y as f32 + 0.5, z as f32], 0.0, 0.98, 15, 0, &mut bmesh);
            }
            match world_items.as_mut() {
                Some(w) => crate::render::entities::merge_item_mesh(w, &bmesh),
                None => world_items = Some(bmesh),
            }
        }

        // ----- held items on entities (block cubes / item sprite billboards) -----
        if !held_draws.is_empty() {
            let mut mesh = crate::render::HandBlockMesh::default();
            crate::render::entities::append_held_items(&self.assets, &self.registry, &held_draws, vright.to_array(), vup.to_array(), &mut mesh);
            match world_items.as_mut() {
                Some(w) => crate::render::entities::merge_item_mesh(w, &mesh),
                None => world_items = Some(mesh),
            }
        }

        // ----- particles -----
        if !self.particles.is_empty() {
            let mut need_tiles: Vec<(String, u8, [u8; 3])> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for p in &self.particles {
                if !p.block_atlas && p.sprite_uv.is_none() && !self.item_tiles.contains_key(&p.sprite_key) && seen.insert(p.sprite_key.clone()) {
                    need_tiles.push((p.sprite_key.clone(), p.shape, p.tint));
                }
            }
            for (key, shape, tint) in need_tiles {
                self.ensure_particle_tile(&key, shape, tint);
            }
            let item_tiles = &self.item_tiles;
            for p in self.particles.iter_mut() {
                if !p.block_atlas && p.sprite_uv.is_none() {
                    p.sprite_uv = item_tiles.get(&p.sprite_key).map(|s| crate::render::entities::item_tile_uv(*s));
                }
            }
            let mut pmesh = crate::render::HandBlockMesh::default();
            crate::render::particles::build_particle_mesh(&self.particles, vright.to_array(), vup.to_array(), &mut pmesh);
            match world_items.as_mut() {
                Some(w) => crate::render::entities::merge_item_mesh(w, &pmesh),
                None => world_items = Some(pmesh),
            }
        }
        if let Some(w) = world_items.as_ref() {
            if w.opaque.indices.is_empty() && w.cutout.indices.is_empty() {
                world_items = None;
            }
        }

        let signs = self.collect_sign_render(cam_pos, env.daylight);
        self.held_scratch = entity_held;
        self.offhand_scratch = entity_offhand;
        self.remote_held_scratch = remote_held;
        self.remote_offhand_scratch = remote_offhand;
        let mut b = self.bridge.lock().unwrap();
        b.signs = signs;
        b.frame = FrameData {
            view_proj: vp.to_cols_array(),
            cam_pos: cam_pos.to_array(),
            cam_fwd: vfwd.to_array(),
            cam_right: vright.to_array(),
            cam_up: vup.to_array(),
            tan_half_fov: (fov_rad * 0.5).tan(),
            aspect,
            time,
            env,
            fog_start,
            fog_end,
            underwater,
        };
        b.render_scale = if self.settings.dynamic_resolution { self.perf.render_scale } else { 1.0 };
        b.settings.clouds = self.settings.clouds;
        b.settings.hd_clouds = self.settings.hd_clouds;
        b.settings.advanced_lighting = self.settings.advanced_lighting;
        b.settings.fog = self.settings.fog;
        b.settings.water_effects = self.settings.water_effects;
        b.settings.smooth_lighting = self.settings.smooth_lighting;
        b.settings.show_sky = true;
        b.players = players;
        b.mobs = mobs;
        b.hand = if cam_mode == 0 { Some(hand) } else { None };
        b.hand_block = hand_block;
        b.world_items = world_items;
        for up in self.pending_skin_uploads.drain(..) {
            b.skin_uploads.push(up);
        }
        for up in self.item_tile_uploads.drain(..) {
            b.item_tile_uploads.push(up);
        }
        // Note: selection outline is projected in UI from the frame camera.
    }

    /// Cycles the camera: first person -> third person (behind) -> third person (front).
    pub fn cycle_camera(&mut self) {
        self.camera_mode = (self.camera_mode + 1) % 3;
    }

    fn update_menu_bridge(&mut self, dt: f32) {
        // Slow orbiting flyover for the title screen background.
        let time = self.time_seconds + 200.0;
        let env = sky_env(2350);
        let center = v3(8.0, 78.0, 8.0);
        let radius = 36.0 + (time * 0.03).sin() * 6.0;
        let angle = time * 0.045;
        let eye = center + v3(angle.sin() * radius, 18.0 + (time * 0.07).sin() * 5.0, angle.cos() * radius);
        let target = center + v3(0.0, 8.0, 0.0);
        let (w, h) = {
            let b = self.bridge.lock().unwrap();
            (b.screen_dimensions[0].max(1.0), b.screen_dimensions[1].max(1.0))
        };
        let aspect = w / h;
        let fov_rad = 70f32.to_radians();
        let (fwd, right, up) = camera_basis_from_look(eye, target);
        let proj = Mat4::perspective(fov_rad, aspect, 0.05, 1024.0);
        let view = Mat4::look_at(eye, target, v3(0.0, 1.0, 0.0));
        let vp = proj.mul(view);
        let _ = dt;
        let mut b = self.bridge.lock().unwrap();
        b.frame = FrameData {
            view_proj: vp.to_cols_array(),
            cam_pos: eye.to_array(),
            cam_fwd: fwd.to_array(),
            cam_right: right.to_array(),
            cam_up: up.to_array(),
            tan_half_fov: (fov_rad * 0.5).tan(),
            aspect,
            time,
            env,
            fog_start: 72.0,
            fog_end: 150.0,
            underwater: false,
        };
        b.render_scale = 1.0;
        b.settings.clouds = self.settings.clouds;
        b.settings.hd_clouds = self.settings.hd_clouds;
        b.settings.advanced_lighting = self.settings.advanced_lighting;
        b.settings.fog = self.settings.fog;
        b.settings.water_effects = self.settings.water_effects;
        b.settings.smooth_lighting = self.settings.smooth_lighting;
        b.settings.show_sky = true;
        b.players.clear();
        b.mobs.clear();
        b.hand = None;
        b.hand_block = None;
        b.world_items = None;
        b.item_tile_uploads.clear();
        b.skin_uploads.clear();
        b.signs.clear();
    }

    pub fn effective_render_distance(&self) -> i32 {
        if self.settings.adaptive_render_distance {
            self.perf.effective_render_distance.max(2)
        } else {
            self.settings.base_render_distance
        }
    }

    /// Project the targeted block's outline into UI-normalised screen coordinates [0..1].
    pub fn target_outline(&self) -> Option<[[f32; 2]; 8]> {
        let t = self.target?;
        let vp = {
            let b = self.bridge.lock().ok()?;
            Mat4 { cols: b.frame.view_proj }
        };
        let x0 = t.x as f32 - 0.003;
        let y0 = t.y as f32 - 0.003;
        let z0 = t.z as f32 - 0.003;
        let x1 = t.x as f32 + 1.003;
        let y1 = t.y as f32 + 1.003;
        let z1 = t.z as f32 + 1.003;
        let corners = [
            [x0, y0, z0],
            [x1, y0, z0],
            [x1, y0, z1],
            [x0, y0, z1],
            [x0, y1, z0],
            [x1, y1, z0],
            [x1, y1, z1],
            [x0, y1, z1],
        ];
        let mut out = [[0.0f32; 2]; 8];
        for (i, c) in corners.iter().enumerate() {
            let (ndc, w) = vp.project(v3(c[0], c[1], c[2]));
            if w <= 0.01 || ndc[2] < 0.0 || ndc[2] > 1.0 {
                return None;
            }
            out[i] = [ndc[0] * 0.5 + 0.5, 0.5 - ndc[1] * 0.5];
        }
        Some(out)
    }

    // ------------------------------------------------------------------
    // Remote player skins / animation
    // ------------------------------------------------------------------
    fn try_fetch_skin(&mut self, uuid: u128) {
        if self.skin_requested.contains(&uuid) {
            return;
        }
        let Some(url) = self.player_infos.get(&uuid).and_then(|i| i.skin_url.clone()) else {
            return;
        };
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        self.skin_requested.insert(uuid);
        let (tx, rx) = std::sync::mpsc::channel();
        self.skin_rx.push(rx);
        std::thread::spawn(move || {
            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(12)))
                .build()
                .new_agent();
            let fetched = (|| -> Option<(u32, u32, Vec<u8>)> {
                let resp = agent.get(&url).call().ok()?;
                if resp.status().as_u16() >= 400 {
                    return None;
                }
                let bytes = resp.into_body().read_to_vec().ok()?;
                crate::world::assets::parse_png_rgba(&bytes).ok()
            })();
            if let Some((w, h, rgba)) = fetched {
                let _ = tx.send((uuid, w, h, rgba));
            }
        });
    }

    fn poll_skins(&mut self) {
        let mut i = 0;
        while i < self.skin_rx.len() {
            match self.skin_rx[i].try_recv() {
                Ok((id, w, h, rgba)) => {
                    self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba, native: false });
                    self.skin_rx.swap_remove(i);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => i += 1,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.skin_rx.swap_remove(i);
                }
            }
        }
    }

    fn light_at_pos(&self, x: f64, y: f64, z: f64) -> (u8, u8) {
        let bx = x.floor() as i32;
        let by = y.floor() as i32;
        let bz = z.floor() as i32;
        let cx = bx.div_euclid(16);
        let cz = bz.div_euclid(16);
        match self.chunks.get(&(cx, cz)) {
            Some(c) => (
                c.sky_light_at(bx.rem_euclid(16), by, bz.rem_euclid(16)),
                c.block_light_at(bx.rem_euclid(16), by, bz.rem_euclid(16)),
            ),
            None => (15, 0),
        }
    }

    fn entity_type_name(&self, type_id: i32) -> &str {
        self.entity_types.get(type_id.max(0) as usize).map(|s| s.as_str()).unwrap_or("")
    }

    /// Returns the item-atlas UV rect for an item sprite, generating and queueing its 32x32 icon
    /// on first use.
    fn rand_f(&mut self) -> f32 {
        self.particle_rng = self.particle_rng.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.particle_rng >> 8) & 0xFFFFFF) as f32 / 16777216.0
    }

    fn ensure_particle_tile(&mut self, key: &str, shape: u8, tint: [u8; 3]) -> Option<u32> {
        if let Some(&slot) = self.item_tiles.get(key) {
            return Some(slot);
        }
        if self.item_tiles.len() as u32 >= crate::render::entities::ITEM_ATLAS_SLOTS {
            return None;
        }
        let slot = self.next_item_tile % crate::render::entities::ITEM_ATLAS_SLOTS;
        self.next_item_tile += 1;
        let rgba = crate::render::particles::particle_icon(shape, tint);
        self.item_tiles.insert(key.to_string(), slot);
        self.item_tile_uploads.push(crate::render::ItemTileUpload { slot, rgba });
        Some(slot)
    }

    /// Spawns block-texture fragment particles (block breaking, dust from falling blocks...).
    fn spawn_block_fragments(&mut self, x: f32, y: f32, z: f32, state: u16, count: usize, spread: f32, speed: f32) {
        let baked = self.assets.state_model(state as u32, &self.registry);
        let Some(q) = baked.quads.first() else { return };
        let (mut u0, mut v0, mut u1, mut v1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for uv in &q.uv {
            u0 = u0.min(uv[0]);
            v0 = v0.min(uv[1]);
            u1 = u1.max(uv[0]);
            v1 = v1.max(uv[1]);
        }
        let layer = (q.layer & 0xFFFF) as u16;
        let tint = q.tint.rgb();
        let du = (u1 - u0) / 8.0;
        let dv = (v1 - v0) / 8.0;
        for _ in 0..count {
            let rx = self.rand_f();
            let ry = self.rand_f();
            let rz = self.rand_f();
            let su = u0 + (u1 - u0 - du) * self.rand_f();
            let sv = v0 + (v1 - v0 - dv) * self.rand_f();
            let vx = (self.rand_f() * 2.0 - 1.0) * speed;
            let vy = self.rand_f() * speed * 0.8 + 0.6;
            let vz = (self.rand_f() * 2.0 - 1.0) * speed;
            let size = 0.12 + self.rand_f() * 0.07;
            let life = 0.45 + self.rand_f() * 0.6;
            self.particles.push(crate::render::particles::Particle {
                x: x + (rx * 2.0 - 1.0) * spread,
                y: y + (ry * 2.0 - 1.0) * spread,
                z: z + (rz * 2.0 - 1.0) * spread,
                vx,
                vy,
                vz,
                age: 0.0,
                life,
                size,
                block_state: state,
                layer,
                uv: [su, sv, su + du, sv + dv],
                shape: 0,
                tint,
                gravity: 14.0,
                drag: 1.2,
                block_atlas: true,
                sprite_key: String::new(),
                sprite_uv: None,
            });
        }
        if self.particles.len() > 4000 {
            let n = self.particles.len() - 4000;
            self.particles.drain(0..n);
        }
    }

    fn handle_level_particles(&mut self, r: &mut Reader) -> anyhow::Result<()> {
        // 1.21.1 (protocol 767) Level Particles layout:
        //   longDistance bool, x/y/z f64, xDist/yDist/zDist f32, maxSpeed f32, count i32,
        //   particle id VarInt, then particle-type-specific options.
        let _always_show = r.bool()?;
        let x = r.f64()? as f32;
        let y = r.f64()? as f32;
        let z = r.f64()? as f32;
        let xd = r.f32()?;
        let yd = r.f32()?;
        let zd = r.f32()?;
        let max_speed = r.f32()?;
        let count = r.i32()?.clamp(0, 256) as usize;
        let pid = r.varint()?;
        let Some(name) = self.particle_types.get(pid.max(0) as usize).cloned() else {
            return Ok(());
        };
        let name = name.as_str();
        let mut tint_override: Option<[u8; 3]> = None;
        let mut scale = 1.0f32;
        let mut block_state: Option<u16> = None;
        match name {
            "block" | "block_marker" | "falling_dust" => {
                block_state = Some(r.varint()?.clamp(0, u16::MAX as i32) as u16);
            }
            "dust" | "dust_color_transition" => {
                let cr = r.f32()?;
                let cg = r.f32()?;
                let cb = r.f32()?;
                let sc = r.f32()?;
                if name == "dust_color_transition" {
                    let _ = r.f32()?;
                    let _ = r.f32()?;
                    let _ = r.f32()?;
                }
                tint_override = Some([
                    (cr.clamp(0.0, 1.0) * 255.0) as u8,
                    (cg.clamp(0.0, 1.0) * 255.0) as u8,
                    (cb.clamp(0.0, 1.0) * 255.0) as u8,
                ]);
                scale = sc;
            }
            "item" => {
                let _ = crate::mc::slot::read_slot_raw(r)?;
            }
            // Option payloads we do not decode: skip the whole packet safely.
            "vibration" | "sculk_charge" | "entity_effect" => return Ok(()),
            _ => {}
        }
        let style = crate::render::particles::particle_style(name, tint_override, scale);
        if style.block {
            if let Some(state) = block_state {
                let spread = xd.max(yd).max(zd).max(0.2);
                let speed = (0.8 + max_speed * 3.0).min(4.0);
                self.spawn_block_fragments(x, y, z, state, count.max(1), spread, speed);
            }
            return Ok(());
        }
        let key = format!("@p{}_{:02x}{:02x}{:02x}", style.shape, style.tint[0], style.tint[1], style.tint[2]);
        for _ in 0..count {
            let px = x + (self.rand_f() * 2.0 - 1.0) * xd;
            let py = y + (self.rand_f() * 2.0 - 1.0) * yd;
            let pz = z + (self.rand_f() * 2.0 - 1.0) * zd;
            let v = (0.25 + max_speed * 8.0) * (0.6 + style.velocity_scale);
            let vx = (self.rand_f() * 2.0 - 1.0) * v;
            let vy = (self.rand_f() * 2.0 - 1.0) * v;
            let vz = (self.rand_f() * 2.0 - 1.0) * v;
            let size = style.size * (0.75 + self.rand_f() * 0.5);
            let life = style.life * (0.65 + self.rand_f() * 0.7);
            self.particles.push(crate::render::particles::Particle {
                x: px,
                y: py,
                z: pz,
                vx,
                vy,
                vz,
                age: 0.0,
                life,
                size,
                block_state: 0,
                layer: 0,
                uv: [0.0; 4],
                shape: style.shape,
                tint: style.tint,
                gravity: style.gravity,
                drag: style.drag,
                block_atlas: false,
                sprite_key: key.clone(),
                sprite_uv: None,
            });
        }
        if self.particles.len() > 4000 {
            let n = self.particles.len() - 4000;
            self.particles.drain(0..n);
        }
        Ok(())
    }

    /// Builds (once) the composited villager / zombie-villager texture: base skin with the
    /// biome-type clothing and profession outfit overlays blended on top. Returns the synthetic
    /// skin id used by the renderer.
    fn villager_skin(&mut self, zombie: bool, vtype: i32, vprof: i32) -> u128 {
        const VILLAGER_SKIN_BASE: u128 = 0x5649_4C4C_0000_0000;
        let t = vtype.clamp(0, 6) as u64;
        let p = vprof.clamp(0, 14) as u64;
        let key = (if zombie { 1u64 << 40 } else { 0 }) | (t << 16) | p;
        let skin_id = VILLAGER_SKIN_BASE | key as u128;
        if !self.villager_skins_uploaded.insert(key) {
            return skin_id;
        }
        let types = ["desert", "jungle", "plains", "savanna", "snow", "swamp", "taiga"];
        let profs = ["armorer", "butcher", "cartographer", "cleric", "farmer", "fisherman", "fletcher", "leatherworker", "librarian", "mason", "nitwit", "shepherd", "toolsmith", "weaponsmith", "none"];
        let dir = if zombie { "zombie_villager" } else { "villager" };
        let base_file = if zombie { "zombie_villager.png" } else { "villager.png" };
        let Some((w, h, mut base)) = self.assets.jar_png(&format!("textures/entity/{dir}/{base_file}")) else {
            return skin_id;
        };
        {
            let mut composite = |path: String| {
                let Some((ow, oh, over)) = self.assets.jar_png(&path) else { return };
                if ow != w || oh != h {
                    return;
                }
                for i in 0..(w * h) as usize {
                    let a = over[i * 4 + 3] as u32;
                    if a == 0 {
                        continue;
                    }
                    let inv = 255 - a;
                    for c in 0..3 {
                        base[i * 4 + c] = ((over[i * 4 + c] as u32 * a + base[i * 4 + c] as u32 * inv) / 255) as u8;
                    }
                    base[i * 4 + 3] = base[i * 4 + 3].max(over[i * 4 + 3]);
                }
            };
            if let Some(tn) = types.get(t as usize) {
                composite(format!("textures/entity/{dir}/type/{tn}.png"));
            }
            if let Some(pn) = profs.get(p as usize) {
                if *pn != "none" {
                    composite(format!("textures/entity/{dir}/profession/{pn}.png"));
                }
            }
        }
        self.pending_skin_uploads.push(crate::render::SkinUpload { id: skin_id, width: w, height: h, rgba: base, native: true });
        skin_id
    }

    fn variant_tex_skin(&mut self, id: u128, path: &str) -> u128 {
        if self.variant_skins_uploaded.insert(id) {
            if let Some((w, h, rgba)) = self.assets.jar_png(path) {
                self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba, native: true });
            }
        }
        id
    }

    fn wool_skin(&mut self, color: u8) -> u128 {
        const BASE: u128 = 0x574F_4F4C_0000_0000;
        let id = BASE | (color & 15) as u128;
        if self.variant_skins_uploaded.insert(id) {
            if let Some((w, h, rgba)) = self.assets.jar_png("textures/entity/sheep/sheep_fur.png") {
                let mut out = rgba;
                let c = DYE_COLORS[(color & 15) as usize];
                for px in out.chunks_exact_mut(4) {
                    px[0] = (px[0] as f32 * c[0] / 255.0) as u8;
                    px[1] = (px[1] as f32 * c[1] / 255.0) as u8;
                    px[2] = (px[2] as f32 * c[2] / 255.0) as u8;
                }
                self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba: out, native: true });
            }
        }
        id
    }

    /// Uploads an energy-swirl texture (creeper armor / wither armor) tiled 2x2 so the mesh
    /// builder can emulate the vanilla scrolling UVs (`TextureMat` offset with wrap).
    fn energy_swirl_skin(&mut self, id: u128, path: &str) -> u128 {
        if self.variant_skins_uploaded.insert(id) {
            if let Some((w, h, rgba)) = self.assets.jar_png(path) {
                let w = w as usize;
                let h = h as usize;
                let tw = w * 2;
                let th = h * 2;
                let mut out = vec![0u8; tw * th * 4];
                for y in 0..th {
                    for x in 0..tw {
                        let si = ((y % h) * w + (x % w)) * 4;
                        let di = (y * tw + x) * 4;
                        out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
                    }
                }
                self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: tw as u32, height: th as u32, rgba: out, native: true });
            }
        }
        id
    }

    /// Builds (once) the composited 48x16 snow-golem pumpkin texture: carved front | side | top.
    fn pumpkin_skin(&mut self) -> u128 {
        use crate::render::entities::EXTRA_SNOW_PUMPKIN;
        if self.variant_skins_uploaded.insert(EXTRA_SNOW_PUMPKIN) {
            let parts = ["textures/block/carved_pumpkin.png", "textures/block/pumpkin_side.png", "textures/block/pumpkin_top.png"];
            let mut out = vec![0u8; 48 * 16 * 4];
            for (ti, path) in parts.iter().enumerate() {
                if let Some((w, h, rgba)) = self.assets.jar_png(path) {
                    for y in 0..16u32.min(h) {
                        for x in 0..16u32.min(w) {
                            let si = ((y * w + x) * 4) as usize;
                            let di = ((y * 48 + ti as u32 * 16 + x) * 4) as usize;
                            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
                        }
                    }
                }
            }
            self.pending_skin_uploads.push(crate::render::SkinUpload { id: EXTRA_SNOW_PUMPKIN, width: 48, height: 16, rgba: out, native: true });
        }
        EXTRA_SNOW_PUMPKIN
    }

    /// Tinted cat/wolf collar texture (vanilla multiplies the collar texture by the dye colour).
    fn collar_skin(&mut self, cat: bool, color: u8) -> u128 {
        let id = crate::render::entities::collar_skin_id(cat, color);
        if self.variant_skins_uploaded.insert(id) {
            let path = if cat { "textures/entity/cat/cat_collar.png" } else { "textures/entity/wolf/wolf_collar.png" };
            if let Some((w, h, rgba)) = self.assets.jar_png(path) {
                let mut out = rgba;
                let c = DYE_COLORS[(color & 15) as usize];
                for px in out.chunks_exact_mut(4) {
                    px[0] = (px[0] as f32 * c[0] / 255.0) as u8;
                    px[1] = (px[1] as f32 * c[1] / 255.0) as u8;
                    px[2] = (px[2] as f32 * c[2] / 255.0) as u8;
                }
                self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba: out, native: true });
            }
        }
        id
    }

    fn horse_skin(&mut self, color: u8, markings: u8) -> u128 {
        const BASE: u128 = 0x484F_5253_0000_0000;
        let id = BASE | ((color as u128 & 0xF) << 8) | (markings as u128 & 0xF);
        if self.variant_skins_uploaded.insert(id) {
            const COLORS: [&str; 7] = ["white", "creamy", "chestnut", "brown", "black", "gray", "darkbrown"];
            const MARK: [&str; 5] = ["", "white", "whitefield", "whitedots", "blackdots"];
            if let Some((w, h, mut out)) = self.assets.jar_png(&format!("textures/entity/horse/horse_{}.png", COLORS[color as usize])) {
                if markings > 0 {
                    if let Some((ow, oh, over)) = self.assets.jar_png(&format!("textures/entity/horse/horse_markings_{}.png", MARK[markings as usize])) {
                        if ow == w && oh == h {
                            blend_over(&mut out, &over);
                        }
                    }
                }
                self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba: out, native: true });
            }
        }
        id
    }

    fn tropical_skin(&mut self, variant: i32) -> u128 {
        const BASE: u128 = 0x5452_4F50_0000_0000;
        let id = BASE | (variant as u32 as u128);
        if self.variant_skins_uploaded.insert(id) {
            // 1.21.1 variant layout: low 16 bits = variety (bit 0: 0 small / 1 large, bits 8..: pattern
            // 0..5), bits 16..23 = base dye colour, bits 24..31 = pattern dye colour.
            let variety = variant & 0xFFFF;
            let large = (variety & 1) != 0;
            let pattern = ((variety >> 8) & 0xFF).clamp(0, 5) as usize;
            let base_color = ((variant >> 16) & 0xFF).clamp(0, 15) as usize;
            let pat_color = ((variant >> 24) & 0xFF).clamp(0, 15) as usize;
            let prefix = if large { "b" } else { "a" };
            if let Some((w, h, base_rgba)) = self.assets.jar_png(&format!("textures/entity/fish/tropical_{prefix}.png")) {
                let mut out = vec![0u8; (w * h * 4) as usize];
                let bc = DYE_COLORS[base_color];
                let pc = DYE_COLORS[pat_color];
                for i in 0..(w * h) as usize {
                    for c in 0..3 {
                        out[i * 4 + c] = (base_rgba[i * 4 + c] as f32 * bc[c] / 255.0) as u8;
                    }
                    out[i * 4 + 3] = base_rgba[i * 4 + 3];
                }
                if let Some((ow, oh, over)) = self.assets.jar_png(&format!("textures/entity/fish/tropical_{prefix}_pattern_{}.png", pattern + 1)) {
                    if ow == w && oh == h {
                        for i in 0..(w * h) as usize {
                            let a = over[i * 4 + 3] as u32;
                            if a == 0 {
                                continue;
                            }
                            for c in 0..3 {
                                let oc = (over[i * 4 + c] as f32 * pc[c] / 255.0) as u32;
                                out[i * 4 + c] = ((oc * a + out[i * 4 + c] as u32 * (255 - a)) / 255) as u8;
                            }
                            out[i * 4 + 3] = out[i * 4 + 3].max(over[i * 4 + 3]);
                        }
                    }
                }
                self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba: out, native: true });
            }
        }
        id
    }

    /// Resolves metadata-driven skins and poses for a mob (variant textures, sheep wool colour,
    /// horse coat + markings, tropical fish colouring, cat/wolf sitting, fox/bat resting, baby
    /// scaling, shulker peek and armour-stand poses).
    fn resolve_mob_variant(&mut self, ty: &str, kind: u16, _def: &crate::render::entities::MobDef, e: &WorldEntity, base_skin: u128, base_skin2: u128) -> MobVisual {
        let mint = |i: u8| e.mints.iter().find(|(idx, _)| *idx == i).map(|(_, v)| *v);
        let mbyte = |i: u8| e.mbytes.iter().find(|(idx, _)| *idx == i).map(|(_, v)| *v);
        let mut vis = MobVisual { skin_id: base_skin, skin_id2: base_skin2, pose: 0, peek: 0.0, body_scale: 1.0, armor_pose: [[0.0; 3]; 6], puff: 0, large: false, cold: false, astand: 0, horns: 3, subtype: 0 };
        if AGEABLE_MOBS.contains(&ty) && mbyte(16) == Some(1) {
            vis.body_scale = 0.5;
        }
        if matches!(ty, "minecraft:piglin" | "minecraft:hoglin" | "minecraft:zoglin") && mbyte(17) == Some(1) {
            vis.body_scale = 0.5;
        }
        let vkey = |k: u32| 0x5641_5200_0000_0000u128 | ((kind as u128) << 32) | k as u128;
        match ty {
            "minecraft:cat" | "minecraft:ocelot" => {
                if ty == "minecraft:cat" {
                    if mbyte(17).map(|f| f & 1 != 0).unwrap_or(false) {
                        vis.pose |= POSE_SIT;
                    }
                    const N: [&str; 11] = ["tabby", "black", "red", "siamese", "british_shorthair", "calico", "persian", "ragdoll", "white", "jellie", "all_black"];
                    let v = mint(19).unwrap_or(0).clamp(0, 10) as u32;
                    vis.skin_id = self.variant_tex_skin(vkey(0x1000 | v), &format!("textures/entity/cat/{}.png", N[v as usize]));
                }
            }
            "minecraft:wolf" => {
                let v = mint(22).unwrap_or(0);
                let flags = mbyte(17).unwrap_or(0);
                if flags & 1 != 0 {
                    vis.pose |= POSE_SIT;
                }
                let tame = flags & 0x04 != 0;
                let angry = flags & 0x02 != 0 || mint(21).unwrap_or(0) > 0;
                let base = match v {
                    1 => "wolf_ashen",
                    2 => "wolf_black",
                    3 => "wolf_chestnut",
                    4 => "wolf_striped",
                    5 => "wolf_rusty",
                    6 => "wolf_snowy",
                    7 => "wolf_spotted",
                    9 => "wolf_woods",
                    _ => "wolf",
                };
                let state = if angry { 2u32 } else if tame { 1 } else { 0 };
                let id = vkey(0x20000 | ((v.clamp(0, 15) as u32) << 2) | state);
                if self.variant_skins_uploaded.insert(id) {
                    let mut tried: Vec<String> = Vec::new();
                    if angry {
                        tried.push(format!("textures/entity/wolf/{base}_angry.png"));
                    }
                    if tame || angry {
                        tried.push(format!("textures/entity/wolf/{base}_tame.png"));
                    }
                    tried.push(format!("textures/entity/wolf/{base}.png"));
                    for path in tried {
                        if let Some((w, h, rgba)) = self.assets.jar_png(&path) {
                            self.pending_skin_uploads.push(crate::render::SkinUpload { id, width: w, height: h, rgba, native: true });
                            break;
                        }
                    }
                }
                vis.skin_id = id;
            }
            "minecraft:horse" => {
                let v = mint(18).unwrap_or(0);
                let color = (v & 0xFF).clamp(0, 6) as u8;
                let markings = ((v >> 8) & 0xFF).clamp(0, 4) as u8;
                vis.skin_id = self.horse_skin(color, markings);
            }
            "minecraft:sheep" => {
                let w = mbyte(17).unwrap_or(0);
                if w & 0x10 != 0 {
                    vis.skin_id2 = 0;
                } else {
                    vis.skin_id2 = self.wool_skin(w & 0x0F);
                }
            }
            "minecraft:shulker" => {
                let color = mbyte(18).unwrap_or(16);
                if color < 16 {
                    const N: [&str; 16] = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"];
                    vis.skin_id = self.variant_tex_skin(vkey(0x30000 | color as u32), &format!("textures/entity/shulker/shulker_{}.png", N[color as usize]));
                }
                vis.peek = (mbyte(17).unwrap_or(0) as f32 / 100.0).clamp(0.0, 1.0);
            }
            "minecraft:mooshroom" => {
                if e.mstrs.iter().any(|(i, s)| *i == 17 && s == "brown") {
                    vis.skin_id = self.variant_tex_skin(vkey(0x40001), "textures/entity/cow/brown_mooshroom.png");
                }
            }
            "minecraft:parrot" => {
                const N: [&str; 5] = ["red_blue", "blue", "green", "yellow_blue", "grey"];
                let v = mint(19).unwrap_or(0).clamp(0, 4) as u32;
                vis.skin_id = self.variant_tex_skin(vkey(0x50000 | v), &format!("textures/entity/parrot/parrot_{}.png", N[v as usize]));
                let tf = mbyte(17).unwrap_or(0);
                if tf & 1 != 0 && tf & 4 != 0 {
                    vis.pose |= POSE_SIT;
                }
            }
            "minecraft:rabbit" => {
                const N: [&str; 8] = ["brown", "white", "black", "gold", "salt", "white_splotched", "toast", "caerbannog"];
                let v = match mint(17).unwrap_or(0) {
                    99 => 7usize,
                    x => x.clamp(0, 6) as usize,
                };
                vis.skin_id = self.variant_tex_skin(vkey(0x60000 | v as u32), &format!("textures/entity/rabbit/{}.png", N[v]));
            }
            "minecraft:axolotl" => {
                const N: [&str; 5] = ["lucy", "wild", "gold", "cyan", "blue"];
                let v = mint(17).unwrap_or(0).clamp(0, 4) as u32;
                vis.skin_id = self.variant_tex_skin(vkey(0x70000 | v), &format!("textures/entity/axolotl/axolotl_{}.png", N[v as usize]));
            }
            "minecraft:frog" => {
                const N: [&str; 3] = ["temperate", "warm", "cold"];
                let v = mint(17).unwrap_or(0).clamp(0, 2) as u32;
                vis.skin_id = self.variant_tex_skin(vkey(0x80000 | v), &format!("textures/entity/frog/{}_frog.png", N[v as usize]));
            }
            "minecraft:panda" => {
                const N: [&str; 7] = ["panda", "lazy_panda", "worried_panda", "playful_panda", "brown_panda", "weak_panda", "aggressive_panda"];
                // Product gene: recessive genes (brown=4, weak=5) only show when both genes match.
                let main = mbyte(20).unwrap_or(0).min(6) as u32;
                let hidden = mbyte(21).unwrap_or(0).min(6) as u32;
                let g = if (main == 4 || main == 5) && main != hidden { 0 } else { main };
                vis.skin_id = self.variant_tex_skin(vkey(0x90000 | g), &format!("textures/entity/panda/{}.png", N[g as usize]));
                if mbyte(22).unwrap_or(0) & 8 != 0 {
                    vis.pose |= POSE_SIT;
                }
            }
            "minecraft:tropical_fish" => {
                let v = mint(17).unwrap_or(0);
                vis.large = (v & 1) != 0;
                vis.skin_id = self.tropical_skin(v);
            }
            "minecraft:fox" => {
                let f = mbyte(18).unwrap_or(0);
                if f & 0x20 != 0 {
                    vis.pose |= POSE_SLEEP;
                } else if f & 0x01 != 0 {
                    vis.pose |= POSE_SIT;
                }
                let snow = mint(17).unwrap_or(0) == 1;
                if snow || f & 0x20 != 0 {
                    let path = match (snow, f & 0x20 != 0) {
                        (false, false) => "textures/entity/fox/fox.png",
                        (false, true) => "textures/entity/fox/fox_sleep.png",
                        (true, false) => "textures/entity/fox/snow_fox.png",
                        (true, true) => "textures/entity/fox/snow_fox_sleep.png",
                    };
                    vis.skin_id = self.variant_tex_skin(vkey(0xF0000 | (if snow { 2 } else { 0 }) | (if f & 0x20 != 0 { 1 } else { 0 })), path);
                }
            }
            "minecraft:bat" => {
                if mbyte(16).unwrap_or(0) & 1 != 0 {
                    vis.pose |= POSE_SLEEP;
                }
            }
            "minecraft:armor_stand" => {
                for (i, r) in e.mfloats.iter() {
                    if (16..=21).contains(i) {
                        vis.armor_pose[(*i - 16) as usize] = *r;
                    }
                }
            }
            "minecraft:armor_stand" => {
                let flags = mbyte(15).unwrap_or(0);
                vis.astand = flags;
                if flags & 1 != 0 {
                    vis.body_scale = 0.5;
                }
            }
            "minecraft:pufferfish" => {
                vis.puff = mint(17).unwrap_or(0).clamp(0, 2) as u8;
            }
            "minecraft:strider" => {
                if mbyte(18).unwrap_or(0) != 0 {
                    vis.cold = true;
                    vis.skin_id = self.variant_tex_skin(vkey(0xB0001), "textures/entity/strider/strider_cold.png");
                }
            }
            "minecraft:goat" => {
                let mut h = 0u8;
                if mbyte(18).unwrap_or(1) != 0 {
                    h |= 1;
                }
                if mbyte(19).unwrap_or(1) != 0 {
                    h |= 2;
                }
                vis.horns = h;
            }
            "minecraft:boat" | "minecraft:chest_boat" => {
                const N: [&str; 9] = ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry", "bamboo"];
                // BoatEntity.BOAT_TYPE is tracked data index 8 (the 8 base Entity fields come first).
                let t = mint(8).unwrap_or(0).clamp(0, 8) as usize;
                vis.subtype = t as u8;
                let chest = ty == "minecraft:chest_boat";
                let dir = if chest { "chest_boat" } else { "boat" };
                vis.skin_id = self.variant_tex_skin(vkey(0xA0000 | (if chest { 0x100 } else { 0 }) | t as u32), &format!("textures/entity/{dir}/{}.png", N[t]));
            }
            _ => {}
        }
        vis
    }

    fn equip_render(&self, equip: &[Option<(i32, i32)>; 6]) -> crate::render::EquipRender {
        let mat = |slot: Option<(i32, i32)>| slot.and_then(|(id, _)| crate::render::entities::armor_material(self.registry.item_name(id)));
        crate::render::EquipRender { head: mat(equip[5]), chest: mat(equip[4]), legs: mat(equip[3]), feet: mat(equip[2]) }
    }

    fn local_player_equip(&self) -> [Option<(i32, i32)>; 6] {
        let mut eq = [None; 6];
        // Player inventory window 0: slots 5..=8 are helmet, chestplate, leggings, boots.
        if self.inventory.player_slots.len() >= 45 {
            for (i, slot_idx) in [5usize, 6, 7, 8].iter().enumerate() {
                if let Some(it) = self.inventory.player_slots.get(*slot_idx).and_then(|s| s.item) {
                    eq[5 - i] = Some((it.item_id, it.count));
                }
            }
        }
        eq
    }

    fn collect_armor_uploads(&mut self, eq: crate::render::EquipRender) {
        let mut need: Vec<(u8, u8)> = Vec::new();
        if let Some(m) = eq.head {
            need.push((m, 0));
        }
        if let Some(m) = eq.chest {
            need.push((m, 0));
        }
        if let Some(m) = eq.feet {
            need.push((m, 0));
        }
        if let Some(m) = eq.legs {
            need.push((m, 1));
        }
        for (m, layer) in need {
            let key = (m as u16) * 2 + layer as u16;
            if self.armor_skins_uploaded.insert(key) {
                let path = crate::render::entities::armor_layer_texture(m, layer);
                if let Some((w, h, rgba)) = self.assets.jar_png(&path) {
                    self.pending_skin_uploads.push(crate::render::SkinUpload {
                        id: crate::render::entities::armor_skin_id(m, layer),
                        width: w,
                        height: h,
                        rgba: rgba.clone(),
                        native: false,
                    });
                    // Native 64x32 copy for the vanilla mob armor layer models.
                    self.pending_skin_uploads.push(crate::render::SkinUpload {
                        id: crate::render::entities::armor_skin_id_v(m, layer),
                        width: w,
                        height: h,
                        rgba,
                        native: true,
                    });
                }
            }
        }
    }

    fn held_render(&mut self, slot: Option<(i32, i32)>) -> Option<crate::render::HeldItemRender> {
        let (id, _cnt) = slot?;
        let name = self.registry.item_name(id).to_string();
        if name.is_empty() || name == "air" {
            return None;
        }
        if let Some(state) = self.registry.default_state(&name) {
            if !self.assets.state_model(state, &self.registry).quads.is_empty() {
                return Some(crate::render::HeldItemRender { block_state: Some(state as u16), sprite_uv: None });
            }
        }
        let uv = self.item_uv(&name)?;
        Some(crate::render::HeldItemRender { block_state: None, sprite_uv: Some(uv) })
    }

    /// Ray vs entity bounding boxes; returns the nearest hit (entity id, distance) within `max_dist`.
    fn entity_raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<i32> {
        let mut best: Option<(i32, f32)> = None;
        let o = [origin.x, origin.y, origin.z];
        let d = [dir.x, dir.y, dir.z];
        {
            let mut test = |min: [f32; 3], max: [f32; 3], id: i32| {
                let mut tmin = 0.0f32;
                let mut tmax = max_dist;
                for a in 0..3 {
                    if d[a].abs() < 1e-6 {
                        if o[a] < min[a] || o[a] > max[a] {
                            return;
                        }
                    } else {
                        let t1 = (min[a] - o[a]) / d[a];
                        let t2 = (max[a] - o[a]) / d[a];
                        let (lo, hi) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                        tmin = tmin.max(lo);
                        tmax = tmax.min(hi);
                        if tmin > tmax {
                            return;
                        }
                    }
                }
                if best.map(|(_, bt)| tmin < bt).unwrap_or(true) {
                    best = Some((id, tmin));
                }
            };
            let alpha = self.tick_alpha() as f64;
            for e in self.entities.values() {
                if e.dying || e.orb {
                    continue;
                }
                let ty = self.entity_type_name(e.type_id);
                if ty == "minecraft:item" || ty == "item" || crate::render::entities::projectile_item(ty).is_some() {
                    continue;
                }
                let size = if e.variant > 0.5 { e.variant } else { 1.0 };
                let ex = e.prev_x + (e.x - e.prev_x) * alpha;
                let ey = e.prev_y + (e.y - e.prev_y) * alpha;
                let ez = e.prev_z + (e.z - e.prev_z) * alpha;
                let (mn, mx) = crate::render::entities::entity_bounds(ty, ex, ey, ez, size);
                test(mn, mx, e.id);
            }
            for (id, p) in &self.remote_players {
                let px = (p.prev_x + (p.x - p.prev_x) * alpha) as f32;
                let py = (p.prev_y + (p.y - p.prev_y) * alpha) as f32;
                let pz = (p.prev_z + (p.z - p.prev_z) * alpha) as f32;
                test([px - 0.3, py, pz - 0.3], [px + 0.3, py + 1.8, pz + 0.3], *id);
            }
        }
        best.map(|(id, _)| id)
    }

    fn item_uv(&mut self, item_name: &str) -> Option<[f32; 4]> {
        self.item_uv_key(item_name, item_name, None, false)
    }

    fn item_uv_with_extras(&mut self, item_name: &str, extras: &crate::mc::slot::SlotExtras) -> Option<[f32; 4]> {
        let key = extras.icon_cache_key(item_name);
        if let Some(&slot) = self.item_tiles.get(&key) {
            return Some(crate::render::entities::item_tile_uv(slot));
        }
        let tint = extras.layer0_tint_for(item_name);
        let glint = extras.glint();
        self.item_uv_key(&key, item_name, tint, glint)
    }

    fn item_uv_key(&mut self, key: &str, item_name: &str, tint: Option<[u8; 3]>, glint: bool) -> Option<[f32; 4]> {
        if let Some(&slot) = self.item_tiles.get(key) {
            return Some(crate::render::entities::item_tile_uv(slot));
        }
        if self.item_tiles.len() as u32 >= crate::render::entities::ITEM_ATLAS_SLOTS {
            return None;
        }
        let (w, h, rgba) = self.assets.item_icon_variant(&self.registry, item_name, tint, glint)?;
        let data = if w == 32 && h == 32 {
            rgba
        } else {
            let mut out = vec![0u8; 32 * 32 * 4];
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let sx = ((x as u64 * w as u64) / 32).min(w as u64 - 1) as u32;
                    let sy = ((y as u64 * h as u64) / 32).min(h as u64 - 1) as u32;
                    let si = ((sy * w + sx) * 4) as usize;
                    let di = ((y * 32 + x) * 4) as usize;
                    out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
                }
            }
            out
        };
        let slot = self.next_item_tile % crate::render::entities::ITEM_ATLAS_SLOTS;
        self.next_item_tile += 1;
        self.item_tiles.insert(key.to_string(), slot);
        self.item_tile_uploads.push(crate::render::ItemTileUpload { slot, rgba: data });
        Some(crate::render::entities::item_tile_uv(slot))
    }

    /// Vanilla-style background music: picks a dimension-appropriate music event after a random
    /// delay, pauses while a jukebox record plays, and rotates tracks with a long cooldown.
    fn tick_background_music(&mut self, dt: f32) {
        if !self.jukebox_playing.is_empty() {
            self.music_timer = self.music_timer.max(20.0);
            return;
        }
        self.music_timer -= dt;
        if self.music_timer > 0.0 {
            return;
        }
        let dim = self.dimension_name();
        let event = if self.creative {
            "music.creative"
        } else if dim.contains("nether") {
            const NETHER: [&str; 5] = [
                "music.nether.nether_wastes",
                "music.nether.crimson_forest",
                "music.nether.warped_forest",
                "music.nether.soul_sand_valley",
                "music.nether.basalt_deltas",
            ];
            NETHER[(self.rand_f() * NETHER.len() as f32) as usize % NETHER.len()]
        } else if dim.contains("end") {
            "music.end"
        } else {
            "music.game"
        };
        self.music_timer = 210.0 + self.rand_f() * 240.0;
        let vol = self.settings.music_volume;
        if vol <= 0.01 {
            return;
        }
        if let Some(a) = &self.audio {
            if !a.available {
                return;
            }
            if let Some(prev) = self.music_track.replace(event.to_string()) {
                a.stop_event(&prev);
            }
            a.play(event, vol * 0.9, 1.0);
        }
    }

    /// Lightweight per-frame entity smoothing (age, hurt flash, swing, death and walk cycle).
    fn animate_entities(&mut self, dt: f32) {
        for e in self.entities.values_mut() {
            e.age += dt;
            e.hurt = (e.hurt - dt).max(0.0);
            e.swing = (e.swing - dt).max(0.0);
            if e.dying {
                e.death_t += dt;
            }
            // Walk-cycle blend so mobs animate their legs while moving. Position interpolation
            // happens per tick in `tick_entity_interpolation`; the previous -> current tick
            // delta is a stable movement measure.
            let mdx = e.x - e.prev_x;
            let mdz = e.z - e.prev_z;
            let moved = (mdx * mdx + mdz * mdz).sqrt() > 0.0005;
            let target_amp = if moved { 1.0 } else { 0.0 };
            e.walk_amp += (target_amp - e.walk_amp) * (dt * 10.0).min(1.0);
            if e.walk_amp > 0.02 {
                e.walk_phase += dt * 7.5 * e.walk_amp;
                if e.walk_phase > std::f32::consts::TAU * 64.0 {
                    e.walk_phase -= std::f32::consts::TAU * 64.0;
                }
            } else {
                e.walk_amp = 0.0;
            }
        }
    }

    /// Heavy per-entity animation state machines and metadata pre-pass. Runs once per 50 ms
    /// game tick (20 Hz) instead of every rendered frame so mob-heavy scenes stay cheap on
    /// low-end CPUs.
    fn tick_entity_animations(&mut self, dt: f32) {
        let dtt = dt * 20.0;
        self.anim_clock += dtt as f64;
        let server_ticks = self.anim_clock + self.time_offset;

        // Immutable pre-pass: entity type name, water test and equipment-derived features.
        struct AnimAux {
            ty: String,
            in_water: bool,
            held: u8,
            off_held: u8,
            wolf_armor: bool,
            horse_armor: u8,
            llama_decor: u8,
            has_passengers: bool,
            song_playing: bool,
        }
        let thunder = self.thunder_level;
        // World-space positions of every known entity (wither side-head target tracking).
        let mut positions: std::collections::HashMap<i32, (f64, f64, f64, f64)> = std::collections::HashMap::new();
        if let Some(j) = &self.join {
            let px = self.player.pos.x as f64;
            let py = self.player.pos.y as f64;
            let pz = self.player.pos.z as f64;
            positions.insert(j.entity_id, (px, py, pz, py + 1.62));
        }
        for (pid, p) in &self.remote_players {
            positions.insert(*pid, (p.x, p.y, p.z, p.y + 1.62));
        }
        for (eid, ent) in &self.entities {
            let ety = self.entity_type_name(ent.type_id);
            let eye_h = if ety == "minecraft:player" {
                1.62
            } else {
                crate::render::entities::mob_def(ety).map(|(_, d)| d.height as f64 * 0.85).unwrap_or(1.0)
            };
            positions.insert(*eid, (ent.x, ent.y, ent.z, ent.y + eye_h));
        }
        let ids: Vec<i32> = self.entities.keys().copied().collect();
        let mut aux: std::collections::HashMap<i32, AnimAux> = std::collections::HashMap::with_capacity(ids.len());
        for &id in &ids {
            let Some(e) = self.entities.get(&id) else { continue };
            if e.orb {
                continue;
            }
            let ty = self.entity_type_name(e.type_id).to_string();
            let fx = e.x.floor() as i32;
            let fy = e.y.floor() as i32;
            let fz = e.z.floor() as i32;
            let is_water = |st: u16| -> bool {
                let n = self.registry.state_name(st as u32);
                n == "water" || n == "bubble_column"
            };
            let in_water = is_water(self.get_world_block(fx, fy, fz))
                || is_water(self.get_world_block(fx, (e.y + 0.4).floor() as i32, fz));
            let item_name = |slot: Option<(i32, i32)>| -> Option<String> {
                let (iid, _) = slot?;
                let n = self.registry.item_name(iid);
                if n.is_empty() || n == "air" { None } else { Some(n.to_string()) }
            };
            let kind = |n: Option<String>| -> u8 {
                match n.as_deref() {
                    None => crate::render::HELD_NONE,
                    Some("bow") => crate::render::HELD_BOW,
                    Some("crossbow") => crate::render::HELD_CROSSBOW,
                    _ => crate::render::HELD_ITEM,
                }
            };
            let main_name = item_name(e.equip[0]);
            let off_name = item_name(e.equip[1]);
            let body_name = item_name(e.equip[4]);
            let wolf_armor = matches!(body_name.as_deref(), Some("wolf_armor"));
            let horse_armor = match body_name.as_deref() {
                Some("leather_horse_armor") => 1,
                Some("iron_horse_armor") => 2,
                Some("golden_horse_armor") => 3,
                Some("diamond_horse_armor") => 4,
                _ => 0,
            };
            let llama_decor = if ty == "minecraft:llama" || ty == "minecraft:trader_llama" {
                match body_name.as_deref().and_then(|n| n.strip_suffix("_carpet")) {
                    Some(c) => match c {
                        "white" => 0, "orange" => 1, "magenta" => 2, "light_blue" => 3, "yellow" => 4,
                        "lime" => 5, "pink" => 6, "gray" => 7, "light_gray" => 8, "cyan" => 9,
                        "purple" => 10, "blue" => 11, "brown" => 12, "green" => 13, "red" => 14,
                        "black" => 15, _ => 15,
                    },
                    None => if ty == "minecraft:trader_llama" { 16 } else { 255 },
                }
            } else {
                255
            };
            let has_passengers = !e.passengers.is_empty();
            let song_playing = if ty == "minecraft:parrot" {
                let mut playing = false;
                for &(sx, sy, sz) in &self.jukebox_songs {
                    let dx = e.x - (sx as f64 + 0.5);
                    let dy = e.y - (sy as f64 + 0.5);
                    let dz = e.z - (sz as f64 + 0.5);
                    if dx * dx + dy * dy + dz * dz <= 3.46 * 3.46 {
                        let st = self.get_world_block(sx, sy, sz);
                        if self.registry.state_name(st as u32) == "jukebox" {
                            playing = true;
                            break;
                        }
                    }
                }
                playing
            } else {
                false
            };
            aux.insert(id, AnimAux { ty, in_water, held: kind(main_name), off_held: kind(off_name), wolf_armor, horse_armor, llama_decor, has_passengers, song_playing });
        }

        // Animation state machines (metadata triggers, status events, client-side timers).
        let pi = std::f32::consts::PI;
        for &id in &ids {
            let Some(ax) = aux.get(&id) else { continue };
            let Some(e) = self.entities.get_mut(&id) else { continue };
            let ty = ax.ty.as_str();
            let e_anim = &mut e.anim;
            let mint = |i: u8| e.mints.iter().find(|(idx, _)| *idx == i).map(|(_, v)| *v);
            let mbyte = |i: u8| e.mbytes.iter().find(|(idx, _)| *idx == i).map(|(_, v)| *v);
            let mlong = |i: u8| e.mlongs.iter().find(|(idx, _)| *idx == i).map(|(_, v)| *v);
            let ma = &mut e_anim.mob;
            // Advance all running keyframe animation timers.
            for t in ma.timers.iter_mut() {
                if *t >= 0.0 {
                    *t += dt;
                }
            }
            let evs = std::mem::take(&mut e_anim.events);
            let mob_flags = mbyte(15).unwrap_or(0);
            ma.attacking = mob_flags & 4 != 0;
            ma.left_handed = mob_flags & 2 != 0;
            ma.held_kind = ax.held;
            ma.off_held_kind = ax.off_held;
            ma.on_ground = e.on_ground;
            ma.in_water = ax.in_water;
            ma.swing = if e.swing > 0.0 { (1.0 - e.swing / 0.3).clamp(0.0, 1.0) } else { 0.0 };
            ma.charged = false;
            ma.wolf_armor = ax.wolf_armor;
            ma.horse_armor = ax.horse_armor;
            ma.llama_decor = ax.llama_decor;
            ma.has_passengers = ax.has_passengers;
            ma.parrot_party = ax.song_playing;
            let pose = mint(6).unwrap_or(0);
            match ty {
                "minecraft:sheep" => {
                    for &ev in &evs {
                        if ev == 10 {
                            e_anim.sheep_timer = 40.0;
                        }
                    }
                    let t = e_anim.sheep_timer;
                    let neck = if t <= 0.0 {
                        0.0
                    } else if t >= 4.0 && t <= 36.0 {
                        1.0
                    } else if t < 4.0 {
                        t / 4.0
                    } else {
                        (40.0 - t) / 4.0
                    };
                    let head = if t > 4.0 && t <= 36.0 {
                        let f = (t - 4.0) / 32.0;
                        pi / 5.0 + 0.21991149 * (f * 28.7).sin()
                    } else if t > 0.0 {
                        pi / 5.0
                    } else {
                        e.pitch.to_radians()
                    };
                    ma.sheep_neck = neck;
                    ma.sheep_head = head;
                    if e_anim.sheep_timer > 0.0 {
                        e_anim.sheep_timer = (e_anim.sheep_timer - dtt).max(0.0);
                    }
                }
                "minecraft:ravager" => {
                    for &ev in &evs {
                        if ev == 4 {
                            e_anim.ravager_attack = 10.0;
                        } else if ev == 39 {
                            e_anim.ravager_stun = 40.0;
                        }
                    }
                    if e_anim.ravager_roar > 0.0 {
                        e_anim.ravager_roar = (e_anim.ravager_roar - dtt).max(0.0);
                    }
                    if e_anim.ravager_attack > 0.0 {
                        e_anim.ravager_attack = (e_anim.ravager_attack - dtt).max(0.0);
                    }
                    if e_anim.ravager_stun > 0.0 {
                        e_anim.ravager_stun = (e_anim.ravager_stun - dtt).max(0.0);
                        if e_anim.ravager_stun <= 0.0 {
                            e_anim.ravager_roar = 20.0;
                        }
                    }
                    ma.ravager_attack = e_anim.ravager_attack;
                    ma.ravager_stun = e_anim.ravager_stun;
                    ma.ravager_roar = e_anim.ravager_roar;
                }
                "minecraft:iron_golem" => {
                    for &ev in &evs {
                        match ev {
                            4 => e_anim.golem_attack = 10.0,
                            11 => e_anim.golem_look_villager = 400.0,
                            34 => e_anim.golem_look_villager = 0.0,
                            _ => {}
                        }
                    }
                    if e_anim.golem_attack > 0.0 {
                        e_anim.golem_attack = (e_anim.golem_attack - dtt).max(0.0);
                    }
                    if e_anim.golem_look_villager > 0.0 {
                        e_anim.golem_look_villager = (e_anim.golem_look_villager - dtt).max(0.0);
                    }
                    ma.golem_attack = e_anim.golem_attack;
                    ma.golem_look_villager = e_anim.golem_look_villager;
                    let frac = if e.health > 0.0 { e.health / 100.0 } else { 1.0 };
                    ma.golem_crack = if frac < 0.25 {
                        3
                    } else if frac < 0.5 {
                        2
                    } else if frac < 0.75 {
                        1
                    } else {
                        0
                    };
                }
                "minecraft:snow_golem" => {
                    ma.snow_pumpkin = mbyte(16).map(|b| b & 16 != 0).unwrap_or(true);
                }
                "minecraft:armor_stand" => {
                    for &ev in &evs {
                        if ev == 32 {
                            e_anim.stand_hit = 0.0;
                        }
                    }
                    if e_anim.stand_hit < 5.0 {
                        e_anim.stand_hit = (e_anim.stand_hit + dtt).min(5.0);
                    }
                    ma.stand_hit = e_anim.stand_hit;
                }
                "minecraft:axolotl" => {
                    ma.axolotl_playing_dead = mbyte(18).unwrap_or(0) != 0;
                }
                "minecraft:boat" | "minecraft:chest_boat" => {
                    let moving = [mbyte(9).unwrap_or(0) != 0, mbyte(10).unwrap_or(0) != 0];
                    for i in 0..2 {
                        if moving[i] {
                            e_anim.boat_phase[i] = (e_anim.boat_phase[i] + (pi / 8.0) * dtt) % std::f32::consts::TAU;
                        } else {
                            e_anim.boat_phase[i] = 0.0;
                        }
                    }
                    ma.boat_paddle_moving = moving;
                    ma.boat_paddle_phase = e_anim.boat_phase;
                }
                "minecraft:ender_dragon" => {
                    let phase = mint(16).unwrap_or(0).clamp(0, 10) as u8;
                    if ma.dragon_latest < 0 {
                        for slot in ma.dragon_hist.iter_mut() {
                            *slot = [e.yaw, e.y as f32];
                        }
                        ma.dragon_latest = 0;
                        e_anim.dragon_acc = 0.0;
                    }
                    e_anim.dragon_acc += dtt;
                    while e_anim.dragon_acc >= 1.0 {
                        e_anim.dragon_acc -= 1.0;
                        let next = ((ma.dragon_latest as i32 + 1) & 63) as i8;
                        ma.dragon_latest = next;
                        ma.dragon_hist[next as usize] = [e.yaw, e.y as f32];
                    }
                    ma.dragon_frac = e_anim.dragon_acc;
                    ma.dragon_phase = phase;
                    let sitting_or_hovering = matches!(phase, 5 | 6 | 7 | 10);
                    let no_ai = mob_flags & 1 != 0;
                    if no_ai {
                        ma.dragon_wing = 0.5;
                    } else if sitting_or_hovering {
                        ma.dragon_wing = (ma.dragon_wing + 0.1 * dtt) % 1.0;
                    } else {
                        let hlen = (e.vx * e.vx + e.vz * e.vz).sqrt() / 20.0;
                        let vy = e.vy / 20.0;
                        let g = (0.2 / (hlen * 10.0 + 1.0) * 2f64.powf(vy)) as f32;
                        ma.dragon_wing = (ma.dragon_wing + g * dtt) % 1.0;
                    }
                    ma.dragon_dying_ticks = if e.dying { (e.death_t * 20.0).min(200.0) } else { 0.0 };
                }
                "minecraft:wither" => {
                    ma.wither_invul = mint(19).unwrap_or(0);
                    ma.wither_overlay = e.health > 0.0 && e.health <= 150.0;
                    let tracked = [mint(16).unwrap_or(0), mint(17).unwrap_or(0), mint(18).unwrap_or(0)];
                    for i in 0..2 {
                        if let Some(&(tx, _ty, tz, eye)) = positions.get(&tracked[i + 1]) {
                            let ang = (e.yaw as f64 + 180.0 * i as f64).to_radians();
                            let hx = e.x + ang.cos() * 1.3;
                            let hy = e.y + 2.2;
                            let hz = e.z + ang.sin() * 1.3;
                            let dx = tx - hx;
                            let dy = eye - hy;
                            let dz = tz - hz;
                            let horiz = (dx * dx + dz * dz).sqrt();
                            let target_yaw = (dz.atan2(dx).to_degrees() - 90.0) as f32;
                            let target_pitch = -(dy.atan2(horiz).to_degrees()) as f32;
                            let mut dyaw = (target_yaw - e_anim.wither_yaw[i]) % 360.0;
                            if dyaw >= 180.0 { dyaw -= 360.0; }
                            if dyaw < -180.0 { dyaw += 360.0; }
                            e_anim.wither_yaw[i] += dyaw.clamp(-10.0 * dtt, 10.0 * dtt);
                            let dpitch = target_pitch - e_anim.wither_pitch[i];
                            e_anim.wither_pitch[i] += dpitch.clamp(-40.0 * dtt, 40.0 * dtt);
                        } else {
                            let mut dyaw = (e.yaw - e_anim.wither_yaw[i]) % 360.0;
                            if dyaw >= 180.0 { dyaw -= 360.0; }
                            if dyaw < -180.0 { dyaw += 360.0; }
                            e_anim.wither_yaw[i] += dyaw.clamp(-10.0 * dtt, 10.0 * dtt);
                        }
                    }
                    ma.wither_head_yaw = e_anim.wither_yaw;
                    ma.wither_head_pitch = e_anim.wither_pitch;
                }
                "minecraft:breeze" => {
                    if pose != e_anim.prev_pose {
                        e_anim.prev_pose = pose;
                        ma.timers[0] = -1.0; // SHOOTING
                        ma.timers[3] = -1.0; // INHALING
                        match pose {
                            16 => ma.timers[0] = 0.0,
                            17 => ma.timers[3] = 0.0,
                            15 => { if ma.timers[1] < 0.0 { ma.timers[1] = 0.0; } }
                            _ => {}
                        }
                    }
                    if pose != 15 && ma.timers[1] >= 0.0 {
                        ma.timers[2] = 0.0; // field_47846 recover animation
                        ma.timers[1] = -1.0;
                    }
                }
                "minecraft:armadillo" => {
                    for &ev in &evs {
                        if ev == 64 {
                            e_anim.arm_peeking = true;
                        }
                    }
                    let state = mint(17).unwrap_or(0);
                    if state != e_anim.prev_state {
                        e_anim.prev_state = state;
                        e_anim.arm_ticks = 0.0;
                    }
                    ma.state = state;
                    match state {
                        0 => {
                            ma.timers[0] = -1.0;
                            ma.timers[1] = -1.0;
                            ma.timers[2] = -1.0;
                        }
                        1 => {
                            ma.timers[2] = -1.0;
                            if ma.timers[0] < 0.0 { ma.timers[0] = 0.0; }
                            ma.timers[1] = -1.0;
                        }
                        2 => {
                            ma.timers[2] = -1.0;
                            ma.timers[0] = -1.0;
                            if e_anim.arm_peeking {
                                ma.timers[1] = -1.0;
                                e_anim.arm_peeking = false;
                            }
                            if e_anim.arm_ticks == 0.0 {
                                ma.timers[1] = 0.0;
                                ma.timers[1] += 50.0 / 20.0;
                            } else if ma.timers[1] < 0.0 {
                                ma.timers[1] = 0.0;
                            }
                        }
                        3 => {
                            if ma.timers[2] < 0.0 { ma.timers[2] = 0.0; }
                            ma.timers[0] = -1.0;
                            ma.timers[1] = -1.0;
                        }
                        _ => {}
                    }
                    ma.rolled_up = match state {
                        1 => e_anim.arm_ticks > 5.0,
                        2 => true,
                        3 => e_anim.arm_ticks < 26.0,
                        _ => false,
                    };
                    e_anim.arm_ticks += dtt;
                }
                "minecraft:bat" => {
                    let roosting = mbyte(16).unwrap_or(0) & 1 != 0;
                    if roosting {
                        ma.timers[0] = -1.0;
                        if ma.timers[1] < 0.0 { ma.timers[1] = 0.0; }
                    } else {
                        ma.timers[1] = -1.0;
                        if ma.timers[0] < 0.0 { ma.timers[0] = 0.0; }
                    }
                }
                "minecraft:camel" => {
                    let last_pose_tick = mlong(19).unwrap_or(0);
                    let is_sitting = last_pose_tick < 0;
                    let dashing = mbyte(18).unwrap_or(0) != 0;
                    let delta = (server_ticks - (last_pose_tick.abs() as f64)) as f32;
                    if e_anim.camel_idle_cooldown <= 0.0 {
                        let r = ((id as u32).wrapping_mul(2654435761) >> 16) % 41;
                        e_anim.camel_idle_cooldown = (80 + r) as f32;
                        ma.timers[0] = 0.0; // IDLING
                    } else {
                        e_anim.camel_idle_cooldown -= dtt;
                    }
                    let should_update = (delta < 0.0) != is_sitting;
                    if should_update {
                        ma.timers[3] = -1.0; // STANDING_TRANSITION
                        ma.timers[4] = -1.0; // DASHING
                        if is_sitting && delta < 40.0 && delta >= 0.0 {
                            if ma.timers[1] < 0.0 { ma.timers[1] = 0.0; } // SITTING_TRANSITION
                            ma.timers[2] = -1.0;
                        } else {
                            ma.timers[1] = -1.0;
                            if ma.timers[2] < 0.0 { ma.timers[2] = 0.0; } // SITTING
                        }
                    } else {
                        ma.timers[1] = -1.0;
                        ma.timers[2] = -1.0;
                        if dashing {
                            if ma.timers[4] < 0.0 { ma.timers[4] = 0.0; }
                        } else {
                            ma.timers[4] = -1.0;
                        }
                        let changing = delta < if is_sitting { 40.0 } else { 52.0 };
                        if changing && delta >= 0.0 {
                            if ma.timers[3] < 0.0 { ma.timers[3] = 0.0; }
                        } else {
                            ma.timers[3] = -1.0;
                        }
                    }
                    ma.camel_delta = delta;
                    ma.camel_dashing = dashing;
                    ma.horse_saddled = mbyte(17).unwrap_or(0) & 4 != 0;
                    // Dash jump cooldown: the server sets dashCooldown=55 when a dash starts;
                    // locally approximate it on the rising edge of the DASHING flag.
                    if !e_anim.camel_jump_init {
                        e_anim.camel_jump_init = true;
                        e_anim.camel_dash_prev = dashing;
                    } else if dashing && !e_anim.camel_dash_prev {
                        e_anim.camel_jump_cd = 55.0;
                    }
                    e_anim.camel_dash_prev = dashing;
                    if e_anim.camel_jump_cd > 0.0 {
                        e_anim.camel_jump_cd = (e_anim.camel_jump_cd - dtt).max(0.0);
                    }
                    ma.camel_jump_cd = e_anim.camel_jump_cd;
                }
                "minecraft:frog" => {
                    if pose != e_anim.prev_pose {
                        e_anim.prev_pose = pose;
                        if pose == 6 { ma.timers[0] = 0.0; } else { ma.timers[0] = -1.0; }
                        if pose == 8 { ma.timers[1] = 0.0; } else { ma.timers[1] = -1.0; }
                        if pose == 9 { ma.timers[2] = 0.0; } else { ma.timers[2] = -1.0; }
                    }
                    let idle_in_water = ax.in_water && e.walk_amp < 0.01;
                    if idle_in_water {
                        if ma.timers[3] < 0.0 { ma.timers[3] = 0.0; }
                    } else {
                        ma.timers[3] = -1.0;
                    }
                }
                "minecraft:sniffer" => {
                    let state = mint(17).unwrap_or(0);
                    if state != e_anim.prev_state {
                        e_anim.prev_state = state;
                        for i in 0..5 {
                            ma.timers[i] = -1.0;
                        }
                        match state {
                            1 => ma.timers[0] = 0.0, // FEELING_HAPPY
                            2 => ma.timers[1] = 0.0, // SCENTING
                            3 => ma.timers[2] = 0.0, // SNIFFING
                            5 => ma.timers[3] = 0.0, // DIGGING
                            6 => ma.timers[4] = 0.0, // RISING
                            _ => {}
                        }
                    }
                    ma.state = state;
                }
                "minecraft:warden" => {
                    for &ev in &evs {
                        match ev {
                            4 => {
                                ma.timers[2] = -1.0; // stop ROARING
                                ma.timers[4] = 0.0; // ATTACKING
                            }
                            61 => e_anim.tendril_units = 10.0,
                            62 => ma.timers[5] = 0.0, // CHARGING_SONIC_BOOM
                            _ => {}
                        }
                    }
                    if pose != e_anim.prev_pose {
                        e_anim.prev_pose = pose;
                        match pose {
                            13 => ma.timers[0] = 0.0, // EMERGING
                            14 => ma.timers[1] = 0.0, // DIGGING
                            11 => ma.timers[2] = 0.0, // ROARING
                            12 => ma.timers[3] = 0.0, // SNIFFING
                            _ => {}
                        }
                    }
                    e_anim.tendril_units = (e_anim.tendril_units - dtt).max(0.0);
                    ma.tendril = (e_anim.tendril_units / 10.0).clamp(0.0, 1.0);
                }
                "minecraft:creeper" => {
                    let speed = mint(16).unwrap_or(-1);
                    e_anim.fuse_ticks = (e_anim.fuse_ticks + speed as f32 * dtt).clamp(0.0, 30.0);
                    ma.fuse = e_anim.fuse_ticks / 28.0;
                    ma.charged = mbyte(17).unwrap_or(0) != 0;
                }
                "minecraft:cat" | "minecraft:ocelot" => {
                    if ty == "minecraft:cat" {
                        let flags = mbyte(17).unwrap_or(0);
                        let tamed = flags & 4 != 0;
                        let in_sleep = mbyte(20).unwrap_or(0) != 0;
                        let head_down = mbyte(21).unwrap_or(0) != 0;
                        ma.cat_sleep = (ma.cat_sleep + if in_sleep { 0.15 * dtt } else { -0.22 * dtt }).clamp(0.0, 1.0);
                        ma.cat_tail_curl = (ma.cat_tail_curl + if in_sleep { 0.08 * dtt } else { -0.13 * dtt }).clamp(0.0, 1.0);
                        ma.cat_head_down = (ma.cat_head_down + if head_down { 0.1 * dtt } else { -0.13 * dtt }).clamp(0.0, 1.0);
                        ma.cat_collar = if tamed { mint(22).unwrap_or(0).clamp(0, 15) as u8 } else { 255 };
                    }
                }
                "minecraft:wolf" => {
                    let flags = mbyte(17).unwrap_or(0);
                    let tamed = flags & 4 != 0;
                    let begging = mbyte(19).unwrap_or(0) != 0;
                    let anger = mint(21).unwrap_or(0);
                    let target = if begging { 1.0 } else { 0.0 };
                    let alpha = 1.0 - 0.6f32.powf(dtt);
                    e_anim.wolf_beg += (target - e_anim.wolf_beg) * alpha;
                    ma.wolf_beg = e_anim.wolf_beg;
                    ma.wolf_angry = anger > 0;
                    ma.wolf_collar = if tamed { mint(20).unwrap_or(14).clamp(0, 15) as u8 } else { 255 };
                    ma.wolf_tail = if anger > 0 { 1.5393804 } else if tamed { 0.55 * pi } else { pi / 5.0 };
                }
                "minecraft:parrot" => {
                    let airborne = !e.on_ground;
                    let acc = if airborne { 4.0 } else { -1.0 } * 0.3 * dtt;
                    e_anim.parrot_max_wing = (e_anim.parrot_max_wing + acc).clamp(0.0, 1.0);
                    if airborne && e_anim.parrot_flap_speed < 1.0 {
                        e_anim.parrot_flap_speed = 1.0;
                    }
                    e_anim.parrot_flap_speed *= 0.9f32.powf(dtt);
                    e_anim.parrot_flap_progress += e_anim.parrot_flap_speed * 2.0 * dtt;
                    ma.parrot_flap = (e_anim.parrot_flap_progress.sin() + 1.0) * e_anim.parrot_max_wing;
                    ma.parrot_air = airborne;
                    ma.parrot_party = ax.song_playing;
                }
                "minecraft:allay" => {
                    let dancing = mbyte(16).unwrap_or(0) != 0;
                    let holding = ax.held != crate::render::HELD_NONE;
                    e_anim.allay_raise_u = (e_anim.allay_raise_u + if holding { dtt } else { -dtt }).clamp(0.0, 5.0);
                    if dancing {
                        e_anim.allay_dance_ticks += dtt;
                        if e_anim.allay_dance_ticks % 55.0 < 15.0 {
                            e_anim.allay_spin_u = (e_anim.allay_spin_u + dtt).min(15.0);
                        } else {
                            e_anim.allay_spin_u = (e_anim.allay_spin_u - dtt).max(0.0);
                        }
                    } else {
                        e_anim.allay_dance_ticks = 0.0;
                        e_anim.allay_spin_u = 0.0;
                    }
                    ma.allay_dancing = dancing;
                    ma.allay_spinning = e_anim.allay_dance_ticks % 55.0 < 15.0;
                    ma.allay_spin = e_anim.allay_spin_u / 15.0;
                    ma.allay_raise = e_anim.allay_raise_u / 5.0;
                }
                "minecraft:vex" => {
                    ma.vex_charging = mbyte(16).unwrap_or(0) & 1 != 0;
                }
                "minecraft:panda" => {
                    let flags = mbyte(22).unwrap_or(0);
                    let sneezing = flags & 2 != 0;
                    let playing = flags & 4 != 0;
                    let sitting = flags & 8 != 0;
                    let lying = flags & 16 != 0;
                    ma.panda_sit = (ma.panda_sit + if sitting { 0.15 * dtt } else { -0.19 * dtt }).clamp(0.0, 1.0);
                    ma.panda_lie = (ma.panda_lie + if lying { 0.15 * dtt } else { -0.19 * dtt }).clamp(0.0, 1.0);
                    ma.panda_roll = (ma.panda_roll + if playing { 0.15 * dtt } else { -0.19 * dtt }).clamp(0.0, 1.0);
                    if playing {
                        e_anim.panda_playing_f = (e_anim.panda_playing_f + dtt).min(33.0);
                    } else {
                        e_anim.panda_playing_f = 0.0;
                    }
                    ma.panda_playing = e_anim.panda_playing_f;
                    ma.panda_sneeze = mint(18).unwrap_or(0);
                    ma.panda_sneezing = sneezing;
                    ma.panda_ask = mint(17).unwrap_or(0);
                    ma.panda_eating = mint(19).unwrap_or(0) > 0;
                    let main = mbyte(20).unwrap_or(0).min(6);
                    let hidden = mbyte(21).unwrap_or(0).min(6);
                    let product = if (main == 4 || main == 5) && main != hidden { 0 } else { main };
                    ma.panda_scared = product == 2 && thunder > 0.0;
                }
                "minecraft:squid" | "minecraft:glow_squid" => {
                    for &ev in &evs {
                        if ev == 19 {
                            e_anim.squid_thrust_timer = 0.0;
                        }
                    }
                    e_anim.squid_thrust_timer += e_anim.squid_thrust_speed * dtt;
                    if e_anim.squid_thrust_timer > std::f32::consts::TAU {
                        e_anim.squid_thrust_timer = std::f32::consts::TAU;
                    }
                    if ax.in_water {
                        if e_anim.squid_thrust_timer < pi {
                            let f = e_anim.squid_thrust_timer / pi;
                            ma.squid_tentacle = (f * f * pi).sin() * pi * 0.25;
                            if f > 0.75 {
                                e_anim.squid_swim_vel = 1.0;
                                e_anim.squid_turning_speed = 1.0;
                            } else {
                                e_anim.squid_turning_speed *= 0.8f32.powf(dtt);
                            }
                        } else {
                            ma.squid_tentacle = 0.0;
                            e_anim.squid_swim_vel *= 0.9f32.powf(dtt);
                            e_anim.squid_turning_speed *= 0.99f32.powf(dtt);
                        }
                        e_anim.squid_roll = (e_anim.squid_roll + pi.to_degrees() * e_anim.squid_turning_speed * 1.5 * dtt) % 360.0;
                        let d = (e.vx * e.vx + e.vz * e.vz).sqrt();
                        let target = -(d as f32).atan2(e.vy as f32).to_degrees();
                        let alpha = 1.0 - 0.9f32.powf(dtt);
                        e_anim.squid_tilt += (target - e_anim.squid_tilt) * alpha;
                    } else {
                        ma.squid_tentacle = e_anim.squid_thrust_timer.sin().abs() * pi * 0.25;
                        let alpha = 1.0 - 0.98f32.powf(dtt);
                        e_anim.squid_tilt += (-90.0 - e_anim.squid_tilt) * alpha;
                    }
                    ma.squid_tilt = e_anim.squid_tilt;
                    ma.squid_roll = e_anim.squid_roll;
                }
                "minecraft:shulker" => {
                    ma.shulker_face = mint(16).unwrap_or(0).clamp(0, 5) as u8;
                }
                "minecraft:horse" | "minecraft:donkey" | "minecraft:mule" | "minecraft:llama" | "minecraft:trader_llama" => {
                    let flags = mbyte(17).unwrap_or(0);
                    ma.horse_saddled = flags & 4 != 0;
                    ma.horse_chest = mbyte(18).unwrap_or(0) != 0;
                    // AbstractHorseEntity.tick animation progresses (eating grass, angry, eating).
                    {
                        let (target, c) = if flags & 16 != 0 { (1.0f32, 0.05f32) } else { (0.0, -0.05) };
                        let kk = -((1.0f32 - 0.4f32).ln());
                        let eq = target + c / kk;
                        e_anim.horse_eat_grass = (eq + (e_anim.horse_eat_grass - eq) * (-kk * dtt).exp()).clamp(0.0, 1.0);
                        if flags & 16 == 0 && e_anim.horse_eat_grass < 0.002 {
                            e_anim.horse_eat_grass = 0.0;
                        }
                    }
                    if flags & 32 != 0 {
                        e_anim.horse_eat_grass = 0.0;
                        let kk = -((1.0f32 - 0.4f32).ln());
                        let eq = 1.0 + 0.05 / kk;
                        e_anim.horse_angry = (eq + (e_anim.horse_angry - eq) * (-kk * dtt).exp()).clamp(0.0, 1.0);
                    } else if e_anim.horse_angry > 0.0 {
                        let p = e_anim.horse_angry;
                        e_anim.horse_angry = (p + ((0.8 * p * p * p - p) * 0.6 - 0.05) * dtt).clamp(0.0, 1.0);
                        if e_anim.horse_angry < 0.002 {
                            e_anim.horse_angry = 0.0;
                        }
                    }
                    {
                        let kk = -((1.0f32 - 0.7f32).ln());
                        let (target, c) = if flags & 64 != 0 { (1.0f32, 0.05f32) } else { (0.0, -0.05) };
                        let eq = target + c / kk;
                        e_anim.horse_eating = (eq + (e_anim.horse_eating - eq) * (-kk * dtt).exp()).clamp(0.0, 1.0);
                        if flags & 64 == 0 && e_anim.horse_eating < 0.002 {
                            e_anim.horse_eating = 0.0;
                        }
                    }
                    // Random tail wag (tickMovement: 1/200 per tick) with the 8-tick wag animation.
                    e_anim.horse_wag_cd -= dtt;
                    if e_anim.horse_tail_wag > 0.0 {
                        e_anim.horse_tail_wag += dtt;
                        if e_anim.horse_tail_wag > 8.0 {
                            e_anim.horse_tail_wag = 0.0;
                        }
                    } else if e_anim.horse_wag_cd <= 0.0 {
                        e_anim.horse_wag_cd = 90.0 + (((id as u32).wrapping_mul(2654435761) >> 16) % 220) as f32;
                        e_anim.horse_tail_wag = 1.0;
                    }
                    ma.horse_eat_grass = e_anim.horse_eat_grass;
                    ma.horse_angry = e_anim.horse_angry;
                    ma.horse_eating = e_anim.horse_eating;
                    ma.horse_tail_wag = e_anim.horse_tail_wag;
                }
                "minecraft:skeleton_horse" | "minecraft:zombie_horse" => {
                    ma.horse_saddled = mbyte(17).unwrap_or(0) & 4 != 0;
                    ma.horse_chest = false;
                }
                "minecraft:pig" => {
                    ma.saddled = mbyte(17).unwrap_or(0) != 0;
                }
                "minecraft:strider" => {
                    ma.saddled = mbyte(19).unwrap_or(0) != 0;
                }
                "minecraft:piglin" => {
                    ma.piglin_charging = mbyte(18).unwrap_or(0) != 0;
                }
                "minecraft:pillager" => {
                    let charging = mbyte(17).unwrap_or(0) != 0;
                    let celebrating = mbyte(16).unwrap_or(0) != 0;
                    ma.illager_state = if charging {
                        5
                    } else if ax.held == crate::render::HELD_CROSSBOW {
                        4
                    } else if ma.attacking {
                        1
                    } else if celebrating {
                        6
                    } else {
                        7
                    };
                }
                "minecraft:vindicator" => {
                    let celebrating = mbyte(16).unwrap_or(0) != 0;
                    ma.illager_state = if ma.attacking { 1 } else if celebrating { 6 } else { 0 };
                }
                "minecraft:evoker" => {
                    let celebrating = mbyte(16).unwrap_or(0) != 0;
                    let spell = mbyte(17).unwrap_or(0);
                    ma.illager_state = if spell > 0 { 2 } else if celebrating { 6 } else { 0 };
                }
                "minecraft:illusioner" => {
                    let spell = mbyte(17).unwrap_or(0);
                    ma.illager_state = if spell > 0 { 2 } else if ma.attacking { 3 } else { 0 };
                }
                _ => {}
            }
        }
    }

    fn animate_remote_players(&mut self, dt: f32) {
        for p in self.remote_players.values_mut() {
            if let Some(info) = self.player_infos.get(&p.uuid) {
                p.slim = info.slim;
                if !info.name.is_empty() {
                    p.name = info.name.clone();
                }
            }
            p.hurt = (p.hurt - dt).max(0.0);
            p.swing = (p.swing - dt).max(0.0);
            // Position/rotation interpolation happens per tick in `tick_entity_interpolation`.
            let mdx = p.x - p.prev_x;
            let mdz = p.z - p.prev_z;
            let moving_now = (mdx * mdx + mdz * mdz).sqrt() > 0.0005;
            let target_amp = if moving_now { 1.0 } else { 0.0 };
            p.walk_amp += (target_amp - p.walk_amp) * (dt * 10.0).min(1.0);
            if p.walk_amp > 0.02 {
                p.walk_phase += dt * 8.0 * p.walk_amp;
                if p.walk_phase > std::f32::consts::TAU * 64.0 {
                    p.walk_phase -= std::f32::consts::TAU * 64.0;
                }
            } else {
                p.walk_amp = 0.0;
            }
        }
    }

    /// Hand id used for right-click item use: main hand (0), or offhand (1) when the selected
    /// main-hand slot is empty (vanilla tries the main hand first, then the offhand).
    fn use_hand_id(&self) -> i32 {
        if self.hotbar[self.selected_slot].is_some() {
            0
        } else if self.offhand_stack().is_some() {
            1
        } else {
            0
        }
    }

    /// Offhand stack (player inventory slot 45 in the player screen handler).
    pub fn offhand_stack(&self) -> Option<ItemStack> {
        let sd = self.inventory.player_slots.get(45)?;
        let it = sd.item?;
        if it.count <= 0 {
            return None;
        }
        let name = self.registry.item_name(it.item_id);
        if name.is_empty() || name == "air" {
            return None;
        }
        Some(ItemStack {
            item: name.to_string(),
            item_id: it.item_id,
            count: it.count.clamp(1, 255) as u8,
            extras: sd.extras.clone(),
        })
    }

    fn hand_item_render(&mut self, s: &ItemStack) -> Option<crate::render::HandItemRender> {
        if let Some(state) = self.registry.default_state(&s.item) {
            if !self.assets.state_model(state, &self.registry).quads.is_empty() {
                return Some(crate::render::HandItemRender { block_state: Some(state as u16), sprite_uv: None, kind: 3 });
            }
        }
        let uv = self.item_uv_with_extras(&s.item, &s.extras)?;
        Some(crate::render::HandItemRender {
            block_state: None,
            sprite_uv: Some(uv),
            kind: hand_item_kind(&s.item),
        })
    }

    /// Vanilla HeldItemRenderer.updateHeldItems: tracks the displayed main/offhand stacks and
    /// advances the equip dip animation (0.4/tick toward the target, with the displayed stack
    /// switching once the dip passes below 0.1); ridden vehicles lower the hands.
    fn tick_hand_equip(&mut self) {
        self.prev_hand_main_equip = self.hand_main_equip;
        self.prev_hand_off_equip = self.hand_off_equip;
        let main_stack = self.hotbar[self.selected_slot].clone();
        let off_stack = self.offhand_stack();
        if stack_eq(&self.hand_main_rendered, &main_stack) {
            self.hand_main_rendered = main_stack.clone();
        }
        if stack_eq(&self.hand_off_rendered, &off_stack) {
            self.hand_off_rendered = off_stack.clone();
        }
        if self.local_riding.is_some() {
            self.hand_main_equip = (self.hand_main_equip - 0.4).clamp(0.0, 1.0);
            self.hand_off_equip = (self.hand_off_equip - 0.4).clamp(0.0, 1.0);
        } else {
            let tm = if stack_eq(&self.hand_main_rendered, &main_stack) { 1.0 } else { 0.0 };
            let to = if stack_eq(&self.hand_off_rendered, &off_stack) { 1.0 } else { 0.0 };
            self.hand_main_equip += (tm - self.hand_main_equip).clamp(-0.4, 0.4);
            self.hand_off_equip += (to - self.hand_off_equip).clamp(-0.4, 0.4);
        }
        if self.hand_main_equip < 0.1 {
            self.hand_main_rendered = main_stack;
        }
        if self.hand_off_equip < 0.1 {
            self.hand_off_rendered = off_stack;
        }
    }

    fn send_player_state_commands(&mut self) {
        let Some(entity_id) = self.join.as_ref().map(|j| j.entity_id) else { return };
        let sprinting = self.player.sprinting;
        if sprinting != self.last_sprinting_sent {
            let mut w = Writer::new();
            w.varint(entity_id).varint(if sprinting { 3 } else { 4 }).varint(0);
            self.send_packet(play_c2s::PLAYER_COMMAND, w.into_inner());
            self.last_sprinting_sent = sprinting;
        }
        let sneaking = self.player.sneaking;
        if sneaking != self.last_sneaking_sent {
            let mut w = Writer::new();
            w.varint(entity_id).varint(if sneaking { 0 } else { 1 }).varint(0);
            self.send_packet(play_c2s::PLAYER_COMMAND, w.into_inner());
            self.last_sneaking_sent = sneaking;
        }
    }

    /// Vanilla sprint dust: a block-texture particle at the feet with velocity opposite to the
    /// player's motion (spawned each tick while sprinting on the ground).
    fn spawn_sprint_particle(&mut self) {
        let bx = self.player.pos.x.floor() as i32;
        let by = (self.player.pos.y - 0.2).floor() as i32;
        let bz = self.player.pos.z.floor() as i32;
        let state = self.get_world_block(bx, by, bz);
        if state == 0 {
            return;
        }
        let baked = self.assets.state_model(state as u32, &self.registry);
        let Some(q) = baked.quads.first() else { return };
        let (mut u0, mut v0, mut u1, mut v1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for uv in &q.uv {
            u0 = u0.min(uv[0]);
            v0 = v0.min(uv[1]);
            u1 = u1.max(uv[0]);
            v1 = v1.max(uv[1]);
        }
        let layer = (q.layer & 0xFFFF) as u16;
        let tint = q.tint.rgb();
        let du = (u1 - u0) / 4.0;
        let dv = (v1 - v0) / 4.0;
        let su = u0 + (u1 - u0 - du) * self.rand_f();
        let sv = v0 + (v1 - v0 - dv) * self.rand_f();
        let rx = self.rand_f();
        let rz = self.rand_f();
        let vx = -self.player.vel.x * 0.45;
        let vz = -self.player.vel.z * 0.45;
        let px = self.player.pos.x + (rx - 0.5) * 0.6;
        let pz = self.player.pos.z + (rz - 0.5) * 0.6;
        let py = self.player.pos.y + 0.1;
        let life = 0.5 + self.rand_f() * 0.25;
        self.particles.push(crate::render::particles::Particle {
            x: px,
            y: py,
            z: pz,
            vx,
            vy: 1.2,
            vz,
            age: 0.0,
            life,
            size: 0.11,
            block_state: state,
            layer,
            uv: [su, sv, su + du, sv + dv],
            shape: 0,
            tint,
            gravity: 12.0,
            drag: 2.0,
            block_atlas: true,
            sprite_key: String::new(),
            sprite_uv: None,
        });
        if self.particles.len() > 4000 {
            let n = self.particles.len() - 4000;
            self.particles.drain(0..n);
        }
    }

    /// Swaps the selected hotbar item with the offhand (vanilla "swap item with offhand", F).
    pub fn swap_offhand(&mut self) {
        if !self.is_in_game() || self.dead || self.game_mode == 3 || !self.player.spawned {
            return;
        }
        let mut w = Writer::new();
        w.varint(6).i64(0).u8(0).varint(0);
        self.send_packet(play_c2s::PLAYER_ACTION, w.into_inner());
    }

    /// Drops one item (`entire_stack == false`) or the whole selected stack (vanilla drop key Q /
    /// Ctrl+Q). Sends PlayerActionC2SPacket DROP_ITEM / DROP_ALL_ITEMS like the vanilla client.
    pub fn drop_selected(&mut self, entire_stack: bool) {
        if !self.is_in_game() || self.dead || self.game_mode == 3 || !self.player.spawned {
            return;
        }
        let Some(stack) = self.hotbar[self.selected_slot].clone() else { return };
        let mut w = Writer::new();
        w.varint(if entire_stack { 3 } else { 4 }).i64(0).u8(0).varint(0);
        self.send_packet(play_c2s::PLAYER_ACTION, w.into_inner());
        let idx = self.selected_slot;
        if self.creative {
            // Creative drops do not consume the hotbar stack; restore the server-side creative
            // slot so the same stack can be dropped again.
            let mut c = Writer::new();
            c.i16(36 + idx as i16).varint(stack.count as i32).varint(stack.item_id).varint(0).varint(0);
            self.send_packet(play_c2s::SET_CREATIVE_SLOT, c.into_inner());
        } else {
            let left = stack.count.saturating_sub(if entire_stack { stack.count } else { 1 });
            self.hotbar[idx] = if left == 0 { None } else { Some(ItemStack { count: left, ..stack }) };
            // Keep the backing player-inventory slot in sync for optimistic hotbar syncs.
            if let Some(slot) = self.inventory.player_slots.get_mut(36 + idx) {
                if let Some(it) = slot.item.as_mut() {
                    it.count = left as i32;
                    if left == 0 {
                        slot.item = None;
                    }
                }
            }
        }
        // Swing the main hand like vanilla `player.swingHand(Hand.MAIN_HAND)`.
        let mut sw = Writer::new();
        sw.varint(0);
        self.send_packet(play_c2s::SWING, sw.into_inner());
        self.swing_anim = 0.35;
    }

    pub fn in_flight_len(&self) -> usize {
        self.in_flight.len()
    }
    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }
    pub fn last_culled_faces(&self) -> usize {
        self.last_mesh_culled_faces
    }
    pub fn ping_ms(&self) -> Option<u32> {
        self.last_ping_ms
    }

    pub fn target_block_name(&self) -> Option<String> {
        let t = self.target?;
        let state = self.get_world_block(t.x, t.y, t.z);
        if state == 0 {
            return None;
        }
        let name = self.registry.state_name(state as u32);
        let key = format!("block.minecraft.{name}");
        Some(
            self.assets
                .lang
                .get(&key)
                .cloned()
                .unwrap_or_else(|| name.replace('_', " ")),
        )
    }

    pub fn should_draw_target(&self) -> bool {
        self.target.is_some() && self.is_in_game() && self.player.spawned && !self.dead
    }
}

fn camera_basis_from_look(eye: Vec3, target: Vec3) -> (Vec3, Vec3, Vec3) {
    let fwd = (target - eye).normalized();
    let right = fwd.cross(v3(0.0, 1.0, 0.0)).normalized();
    let up = right.cross(fwd).normalized();
    (fwd, right, up)
}

fn ib_skip_nbt(r: &mut Reader) -> anyhow::Result<()> {
    skip_network_nbt(r)
}

/// Static 1.21.1 sound-event registry (protocol id -> name), generated from the vanilla data
/// generator's `registries.json`. Sound events are not sent in the configuration registry data.
fn load_sound_events() -> Vec<String> {
    serde_json::from_str::<Vec<String>>(include_str!("../resources/sound_events.json")).unwrap_or_default()
}

/// Static 1.21.1 entity-type registry (protocol id -> name) from the vanilla data generator.
fn load_entity_types() -> Vec<String> {
    serde_json::from_str::<Vec<String>>(include_str!("../resources/entity_types.json")).unwrap_or_default()
}

const POSE_SIT: u8 = 1;
const POSE_SLEEP: u8 = 2;

/// Standard 16 dye colours (RGB 0..255) used for wool, leather and tropical fish tinting.
pub const DYE_COLORS: [[f32; 3]; 16] = [
    [255.0, 255.0, 255.0],
    [216.0, 127.0, 51.0],
    [178.0, 76.0, 216.0],
    [102.0, 153.0, 216.0],
    [229.0, 229.0, 51.0],
    [127.0, 204.0, 25.0],
    [242.0, 127.0, 165.0],
    [76.0, 76.0, 76.0],
    [153.0, 153.0, 153.0],
    [76.0, 127.0, 153.0],
    [127.0, 63.0, 178.0],
    [51.0, 76.0, 178.0],
    [102.0, 76.0, 51.0],
    [102.0, 127.0, 51.0],
    [153.0, 51.0, 51.0],
    [25.0, 25.0, 25.0],
];

const AGEABLE_MOBS: &[&str] = &[
    "minecraft:cow", "minecraft:mooshroom", "minecraft:pig", "minecraft:sheep", "minecraft:goat", "minecraft:chicken",
    "minecraft:wolf", "minecraft:cat", "minecraft:ocelot", "minecraft:fox", "minecraft:rabbit", "minecraft:panda",
    "minecraft:polar_bear", "minecraft:horse", "minecraft:donkey", "minecraft:mule", "minecraft:llama",
    "minecraft:trader_llama", "minecraft:turtle", "minecraft:axolotl", "minecraft:bee", "minecraft:villager",
    "minecraft:zombie_villager", "minecraft:zombie", "minecraft:husk", "minecraft:drowned", "minecraft:piglin",
    "minecraft:hoglin", "minecraft:zoglin", "minecraft:strider", "minecraft:sniffer", "minecraft:camel",
    "minecraft:armadillo",
];

/// Alpha-blends `over` (straight alpha) over `base` in place.
fn blend_over(base: &mut [u8], over: &[u8]) {
    for i in 0..(over.len() / 4).min(base.len() / 4) {
        let a = over[i * 4 + 3] as u32;
        if a == 0 {
            continue;
        }
        let inv = 255 - a;
        for c in 0..3 {
            base[i * 4 + c] = ((over[i * 4 + c] as u32 * a + base[i * 4 + c] as u32 * inv) / 255) as u8;
        }
        base[i * 4 + 3] = base[i * 4 + 3].max(over[i * 4 + 3]);
    }
}

/// Resolved visual parameters for a mob instance (variant skins, poses, scale).
struct MobVisual {
    skin_id: u128,
    skin_id2: u128,
    pose: u8,
    peek: f32,
    body_scale: f32,
    armor_pose: [[f32; 3]; 6],
    puff: u8,
    large: bool,
    cold: bool,
    astand: u8,
    horns: u8,
    subtype: u8,
}

/// Static 1.21.1 particle-type registry (protocol id -> name) from the vanilla data generator.
fn load_particle_types() -> Vec<String> {
    serde_json::from_str::<Vec<String>>(include_str!("../resources/particle_types.json")).unwrap_or_default()
}

/// World-space position of an entity's hand (main or off hand) for held-item rendering.
pub fn hand_position(base: [f32; 3], yaw_deg: f32, height: f32, main: bool) -> [f32; 3] {
    let yaw = yaw_deg.to_radians();
    let right = [-yaw.cos(), 0.0, -yaw.sin()];
    let front = [-yaw.sin(), 0.0, yaw.cos()];
    let side = if main { 1.0 } else { -1.0 };
    [
        base[0] + right[0] * 0.48 * side + front[0] * 0.50,
        base[1] + height,
        base[2] + right[2] * 0.48 * side + front[2] * 0.50,
    ]
}

#[inline]
fn is_item_entity_name(name: &str) -> bool {
    name == "minecraft:item" || name == "item"
}

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mat4_view_bob(tx: f32, ty: f32, rz_deg: f32, rx_deg: f32) -> Mat4 {
    let tr = Mat4 { cols: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [tx, ty, 0.0, 1.0]] };
    let (sz, cz) = rz_deg.to_radians().sin_cos();
    let rz = Mat4 { cols: [[cz, sz, 0.0, 0.0], [-sz, cz, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]] };
    let (sx, cx) = rx_deg.to_radians().sin_cos();
    let rx = Mat4 { cols: [[1.0, 0.0, 0.0, 0.0], [0.0, cx, sx, 0.0], [0.0, -sx, cx, 0.0], [0.0, 0.0, 0.0, 1.0]] };
    tr.mul(rz).mul(rx)
}

fn stack_eq(a: &Option<ItemStack>, b: &Option<ItemStack>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.item == y.item && x.count == y.count && x.extras.visual_key() == y.extras.visual_key()
        }
        _ => false,
    }
}

/// First-person item display family: 0 = item/generated, 1 = item/handheld, 2 = item/handheld_rod.
fn hand_item_kind(name: &str) -> u8 {
    let n = name.strip_prefix("minecraft:").unwrap_or(name);
    if matches!(n, "carrot_on_a_stick" | "fishing_rod" | "warped_fungus_on_a_stick") {
        2
    } else if matches!(
        n,
        "bamboo"
            | "blaze_rod"
            | "bone"
            | "debug_stick"
            | "mace"
            | "wooden_axe"
            | "wooden_hoe"
            | "wooden_pickaxe"
            | "wooden_shovel"
            | "wooden_sword"
            | "stone_axe"
            | "stone_hoe"
            | "stone_pickaxe"
            | "stone_shovel"
            | "stone_sword"
            | "iron_axe"
            | "iron_hoe"
            | "iron_pickaxe"
            | "iron_shovel"
            | "iron_sword"
            | "golden_axe"
            | "golden_hoe"
            | "golden_pickaxe"
            | "golden_shovel"
            | "golden_sword"
            | "diamond_axe"
            | "diamond_hoe"
            | "diamond_pickaxe"
            | "diamond_shovel"
            | "diamond_sword"
            | "netherite_axe"
            | "netherite_hoe"
            | "netherite_pickaxe"
            | "netherite_shovel"
            | "netherite_sword"
    ) {
        1
    } else {
        0
    }
}

/// Vanilla `MathHelper.lerpAngleDegrees`: interpolates between two angles in degrees along the
/// shortest arc.
fn lerp_angle_deg(a: f32, b: f32, t: f32) -> f32 {
    let mut d = (b - a) % 360.0;
    if d >= 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    a + d * t
}

/// Wraps an angle in degrees into (-180, 180].
fn wrap_yaw(mut y: f32) -> f32 {
    while y > 180.0 {
        y -= 360.0;
    }
    while y <= -180.0 {
        y += 360.0;
    }
    y
}

/// Minimal standard base64 decoder (handles padding and ignores whitespace).
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Decodes the Mojang `textures` profile property into (skin URL, slim model flag).
fn parse_textures_property(value: &str) -> Option<(String, bool)> {
    let raw = decode_base64(value.trim())?;
    let json: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let skin = json.get("textures")?.get("SKIN")?;
    let url = skin.get("url")?.as_str()?.to_string();
    let slim = skin
        .get("metadata")
        .and_then(|m| m.get("model"))
        .and_then(|m| m.as_str())
        .map(|m| m == "slim")
        .unwrap_or(false);
    Some((url, slim))
}

#[cfg(test)]
mod smooth_tests {
    use super::lerp_angle_deg;

    #[test]
    fn lerp_angle_deg_shortest_arc() {
        assert!((lerp_angle_deg(0.0, 90.0, 0.25) - 22.5).abs() < 1e-4);
        // Across the -180/180 seam: 170 -> -170 is +20 degrees, not -340.
        let mid = lerp_angle_deg(170.0, -170.0, 0.5);
        assert!((mid - 180.0).abs() < 1e-4, "mid = {mid}");
        assert!((lerp_angle_deg(10.0, 0.0, 1.0)).abs() < 1e-4);
        // Wrapped inputs behave like raw angles.
        assert!((lerp_angle_deg(350.0, 10.0, 0.5) - 360.0).abs() < 1e-4);
    }
}

pub fn _unused_frustum() -> (Vec3, Vec3, [[f32; 4]; 6], bool) {
    let p = frustum_planes(&Mat4::identity());
    (v3(0.0, 0.0, 0.0), v3(1.0, 1.0, 1.0), p, aabb_in_frustum(&p, v3(0.0, 0.0, 0.0), v3(1.0, 1.0, 1.0)))
}
