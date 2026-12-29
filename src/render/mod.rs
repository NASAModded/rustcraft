//! Shared render bridge and sky/environment palette computation.

pub mod entities;
pub mod particles;
pub mod player;
pub mod poses;
pub mod renderer;
pub mod vanim;
pub mod vmodel;

use crate::world::mesh::ChunkMesh;
use crate::world::mesher::ChunkPos;
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
pub struct SkyEnv {
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub sun_dir: [f32; 3],
    pub sun_color: [f32; 3], // direct light colour * intensity
    pub ambient: [f32; 3],   // ambient light colour * intensity
    pub fog_color: [f32; 3],
    pub daylight: f32,
    pub cloud_cover: f32,
    pub star_visibility: f32,
}

fn lin(hex: u32) -> [f32; 3] {
    let c = |v: u32| {
        let s = (v & 0xff) as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    [c(hex >> 16), c(hex >> 8), c(hex)]
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `day_time` is the Minecraft time-of-day in ticks (0 = sunrise, 6000 = noon, 18000 = midnight).
pub fn sky_env(day_time: i64) -> SkyEnv {
    let t = day_time.rem_euclid(24000) as f32 / 24000.0;
    let a = t * std::f32::consts::TAU;
    // Sun travels from +X (east, sunrise) through +Y (noon) to -X (west, sunset).
    let elev = a.sin();
    let sun = crate::math::v3(a.cos(), elev, 0.34).normalized();
    let daylight = smoothstep(-0.10, 0.22, elev);
    // Golden-hour warmth only close to the horizon: at 15°+ sun elevation the sky is already
    // blue, so mornings/afternoons do not pick up a lavender/pink cast.
    let warm = 1.0 - smoothstep(0.02, 0.34, elev.abs());
    let star_visibility = 1.0 - smoothstep(-0.25, 0.02, elev);

    let day_zen = lin(0x3f7de0);
    let day_hor = lin(0xa9d7ff);
    let set_zen = lin(0x36477f);
    let set_hor = lin(0xff9c62);
    let night_zen = lin(0x040817);
    let night_hor = lin(0x0f1a36);

    let mut zenith = mix3(night_zen, day_zen, daylight);
    let mut horizon = mix3(night_hor, day_hor, daylight);
    // Warm twilight colour holds on for a while after sunset / before sunrise, giving the
    // vanilla deep-blue-zenith to orange-horizon sunset gradient instead of a hard dark cut.
    let twilight_gate = smoothstep(-0.30, -0.02, elev);
    zenith = mix3(zenith, set_zen, warm * 0.48 * twilight_gate);
    horizon = mix3(horizon, set_hor, warm * 0.72 * twilight_gate);

    let day_sun = [1.0f32, 0.94, 0.84];
    let set_sun = [1.0f32, 0.58, 0.32];
    let _night_sun = [0.10f32, 0.14, 0.26];
    let sun_col = mix3(day_sun, set_sun, warm * 0.9);
    let sun_intensity = mix3([0.12, 0.16, 0.26], [1.02, 1.0, 0.98], daylight);
    let sun_color = [
        sun_col[0] * sun_intensity[0],
        sun_col[1] * sun_intensity[1],
        sun_col[2] * sun_intensity[2],
    ];
    let ambient_day = [0.50f32, 0.56, 0.68];
    let ambient_set = [0.43f32, 0.39, 0.50];
    let ambient_night = [0.10f32, 0.13, 0.23];
    let amb = mix3(ambient_day, ambient_set, warm * 0.6);
    let ambient = mix3(ambient_night, amb, daylight);
    let fog_color = mix3(horizon, zenith, 0.12);

    SkyEnv {
        zenith,
        horizon,
        sun_dir: [sun.x, sun.y, sun.z],
        sun_color,
        ambient,
        fog_color,
        daylight,
        cloud_cover: 0.52,
        star_visibility,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameData {
    pub view_proj: [[f32; 4]; 4],
    pub cam_pos: [f32; 3],
    pub cam_fwd: [f32; 3],
    pub cam_right: [f32; 3],
    pub cam_up: [f32; 3],
    pub tan_half_fov: f32,
    pub aspect: f32,
    pub time: f32,
    pub env: SkyEnv,
    pub fog_start: f32,
    pub fog_end: f32,
    pub underwater: bool,
}

impl Default for FrameData {
    fn default() -> Self {
        Self {
            view_proj: crate::math::Mat4::identity().cols,
            cam_pos: [8.0, 80.0, 8.0],
            cam_fwd: [0.0, 0.0, -1.0],
            cam_right: [1.0, 0.0, 0.0],
            cam_up: [0.0, 1.0, 0.0],
            tan_half_fov: 0.7,
            aspect: 16.0 / 9.0,
            time: 0.0,
            env: sky_env(2500),
            fog_start: 80.0,
            fog_end: 150.0,
            underwater: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RenderSettings {
    pub clouds: bool,
    pub hd_clouds: bool,
    pub advanced_lighting: bool,
    pub fog: bool,
    pub water_effects: bool,
    pub smooth_lighting: bool,
    pub show_sky: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            clouds: true,
            hd_clouds: false,
            advanced_lighting: false,
            fog: true,
            water_effects: true,
            smooth_lighting: true,
            show_sky: true,
        }
    }
}

pub enum GpuMeshOp {
    Upsert { pos: ChunkPos, mesh: Arc<ChunkMesh> },
    Remove(ChunkPos),
    Clear,
}

/// Armor worn by an entity, as indices into `entities::ARMOR_MATS` (None = empty slot).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EquipRender {
    pub head: Option<u8>,
    pub chest: Option<u8>,
    pub legs: Option<u8>,
    pub feet: Option<u8>,
}

/// Item held in an entity's hand, as either a block state (drawn as a small cube from the
/// block atlas) or an item-atlas sprite rect.
#[derive(Debug, Clone, Copy, Default)]
pub struct HeldItemRender {
    pub block_state: Option<u16>,
    pub sprite_uv: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlayerRender {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub head_yaw: f32,
    /// 0 = default wide (Steve), 1 = default slim (Alex), otherwise the player UUID.
    pub skin_id: u128,
    pub slim: bool,
    pub sneaking: bool,
    pub walk_phase: f32,
    pub walk_amp: f32,
    pub light_sky: u8,
    pub light_block: u8,
    pub is_self: bool,
    pub equip: EquipRender,
    pub held: Option<HeldItemRender>,
    pub off_held: Option<HeldItemRender>,
    /// Red damage-flash amount 0..1.
    pub hurt: f32,
    /// Death tilt progress 0..1 (0 = upright).
    pub death: f32,
    /// The player is riding a vehicle (legs/arms in the sitting-astride pose).
    pub riding: bool,
}

/// A 64x64 RGBA skin texture uploaded from the game thread to the renderer.
#[derive(Clone)]
pub struct SkinUpload {
    pub id: u128,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// When true and larger than 64 px, upload at the native size (large mob textures whose UVs
    /// are expressed in native pixel units) instead of normalising to the 64x64 skin layout.
    pub native: bool,
}

/// A first-person held item: either a block cube (`block_state`, block/block.json item display
/// transform) or a flat item sprite (`sprite_uv` in the dynamic item atlas) classified by its
/// vanilla item-model display transform family (`kind`).
#[derive(Debug, Clone, Copy, Default)]
pub struct HandItemRender {
    pub block_state: Option<u16>,
    pub sprite_uv: Option<[f32; 4]>,
    /// 0 = item/generated, 1 = item/handheld, 2 = item/handheld_rod, 3 = block cube.
    pub kind: u8,
}

/// First-person view-model state: the empty-hand arm and the held items (vanilla
/// `HeldItemRenderer`: `renderArmHoldingItem` / `renderFirstPersonItem`).
#[derive(Debug, Clone, Default)]
pub struct HandRender {
    /// Hand-swing progress 0..1 (`getHandSwingProgress`).
    pub swing_main: f32,
    pub swing_off: f32,
    /// Vanilla equip-dip factor passed to `applyEquipOffset` (0 = fully raised, 1 = lowered).
    pub equip_main: f32,
    pub equip_off: f32,
    pub light_sky: u8,
    pub light_block: u8,
    /// Vanilla renders the first-person hand with a fixed 70 degree FOV projection regardless of
    /// the world FOV setting / sprint FOV boost. Since RustCraft uses one projection for the whole
    /// frame, hand x/y are pre-scaled by tan(fov/2) / tan(35 deg) to compensate.
    pub fov_scale: f32,
    /// Main hand is empty: render the right arm (`renderArmHoldingItem`).
    pub arm_main: bool,
    pub main_item: Option<HandItemRender>,
    pub off_item: Option<HandItemRender>,
}

/// Atlas-textured mesh for the block held in the first-person hand.
#[derive(Clone, Default)]
pub struct HandBlockMesh {
    pub opaque: crate::world::mesh::MeshData,
    pub cutout: crate::world::mesh::MeshData,
}

/// A non-player mob (zombie/skeleton family, creeper, ...) rendered with the box-model pipeline.
#[derive(Debug, Clone, Copy, Default)]
pub struct MobRender {
    pub pos: [f32; 3],
    /// Body yaw in vanilla degrees (0 = +Z south).
    pub yaw: f32,
    pub head_yaw: f32,
    pub pitch: f32,
    /// Index into `entities::MOB_DEFS`.
    pub kind: u16,
    pub walk_phase: f32,
    pub walk_amp: f32,
    pub light_sky: u8,
    pub light_block: u8,
    /// Skin-texture id reserved for this mob's texture (see `entities::mob_skin_id`).
    pub skin_id: u128,
    /// Second texture layer (e.g. sheep wool), 0 when unused.
    pub skin_id2: u128,
    pub equip: EquipRender,
    pub held: Option<HeldItemRender>,
    pub off_held: Option<HeldItemRender>,
    pub hurt: f32,
    pub death: f32,
    /// Size multiplier from entity metadata (slime/magma cube size).
    pub size: f32,
    /// Entity age in seconds (drives idle animations such as wing flaps and tail swish).
    pub age: f32,
    /// Extra scale multiplier (e.g. 0.5 for baby mobs).
    pub body_scale: f32,
    /// Pose flags: bit 0 = sitting, bit 1 = sleeping / resting.
    pub pose: u8,
    /// Shulker peek amount 0..1 (0 = closed shell).
    pub peek: f32,
    /// Armor-stand part rotations in degrees: [head, body, left arm, right arm, left leg, right leg].
    pub armor_pose: [[f32; 3]; 6],
    /// Pufferfish puff state 0 (small) .. 2 (big).
    pub puff: u8,
    /// Tropical fish uses the large body model.
    pub large: bool,
    /// Strider is in its cold (shivering) variant.
    pub cold: bool,
    /// Armour-stand flags byte (1 small, 4 show arms, 8 no base plate, 16 marker).
    pub astand: u8,
    /// Goat horns present: bit 0 = left, bit 1 = right.
    pub horns: u8,
    /// Variant subtype (boat wood type 0..8).
    pub subtype: u8,
    /// Per-entity animation state (triggers, keyframe timers, poses).
    pub anim: MobAnim,
}

/// Held-item categories that select vanilla entity arm poses.
pub const HELD_NONE: u8 = 0;
pub const HELD_ITEM: u8 = 1;
pub const HELD_BOW: u8 = 2;
pub const HELD_CROSSBOW: u8 = 3;

/// Per-entity animation state captured on the game thread and consumed by `poses::pose_mob`
/// and the mob-mesh builder.
#[derive(Debug, Clone, Copy)]
pub struct MobAnim {
    /// Keyframe animation timers in seconds; negative = stopped.
    pub timers: [f32; 6],
    /// Warden tendril pitch 0..1 (decays after an ear-twitch status).
    pub tendril: f32,
    /// Armadillo state (0 idle, 1 rolling, 2 scared, 3 unrolling) / sniffer state.
    pub state: i32,
    /// Armadillo: curled into its ball.
    pub rolled_up: bool,
    /// Camel: ticks since the last pose metadata change.
    pub camel_delta: f32,
    pub camel_dashing: bool,
    /// Creeper: client fuse time 0..1+ (currentFuseTime / (30 - 2)).
    pub fuse: f32,
    pub in_water: bool,
    pub on_ground: bool,
    pub attacking: bool,
    pub left_handed: bool,
    pub vex_charging: bool,
    pub allay_dancing: bool,
    pub allay_spinning: bool,
    pub allay_spin: f32,
    pub allay_raise: f32,
    /// Parrot: wing-flap animation progress `(sin(flap) + 1) * maxWingDeviation`.
    pub parrot_flap: f32,
    pub parrot_air: bool,
    pub panda_sit: f32,
    pub panda_lie: f32,
    pub panda_roll: f32,
    pub panda_playing: f32,
    pub panda_sneeze: i32,
    pub panda_sneezing: bool,
    pub panda_ask: i32,
    pub panda_eating: bool,
    pub cat_sleep: f32,
    pub cat_tail_curl: f32,
    pub cat_head_down: f32,
    /// Collar colour 0..15, or 255 when the animal has no collar.
    pub cat_collar: u8,
    pub wolf_collar: u8,
    pub wolf_beg: f32,
    pub wolf_tail: f32,
    pub wolf_angry: bool,
    pub wolf_armor: bool,
    pub horse_saddled: bool,
    pub horse_chest: bool,
    /// Horse armor material: 0 none, 1 leather, 2 iron, 3 gold, 4 diamond.
    pub horse_armor: u8,
    /// Llama carpet: 255 none, 0..15 dye colour, 16 trader llama decor.
    pub llama_decor: u8,
    /// Pig / strider saddle flag.
    pub saddled: bool,
    pub charged: bool,
    /// Held item category (main/off hand): see `HELD_*`.
    pub held_kind: u8,
    pub off_held_kind: u8,
    /// Illager render state: 0 crossed, 1 attacking, 2 spellcasting, 3 bow, 4 crossbow
    /// hold, 5 crossbow charge, 6 celebrating, 7 neutral.
    pub illager_state: u8,
    pub piglin_charging: bool,
    /// Hand swing progress 0..1 (arm swing animation).
    pub swing: f32,
    /// Shulker attached face direction id 0..5, 255 none.
    pub shulker_face: u8,
    pub squid_tilt: f32,
    pub squid_roll: f32,
    pub squid_tentacle: f32,
    /// Ender dragon wing phase (cycles).
    pub dragon_wing: f32,
    // ---------- extended animation state ----------
    /// Entity has at least one passenger (reins / saddle straps visible).
    pub has_passengers: bool,
    /// Parrot is dancing to a nearby jukebox song.
    pub parrot_party: bool,
    /// Ender dragon segment history: [yaw, y] sampled per tick, and the ring index of the newest
    /// sample (`-1` before initialization).
    pub dragon_hist: [[f32; 2]; 64],
    pub dragon_latest: i8,
    /// Fraction of a tick elapsed since the newest dragon sample.
    pub dragon_frac: f32,
    /// Ender dragon phase type id (0 holding, 3 landing, 4 takeoff, 5-7 sitting, 9 dying, 10 hover).
    pub dragon_phase: u8,
    /// Ticks since the dragon started dying (0..200).
    pub dragon_dying_ticks: f32,
    /// Wither: spawn invulnerability timer (INVUL_TIMER metadata).
    pub wither_invul: i32,
    /// Wither: health <= max/2 (armor swirl overlay).
    pub wither_overlay: bool,
    /// Wither side heads: absolute yaw / pitch in degrees, index 0 = right_head, 1 = left_head.
    pub wither_head_yaw: [f32; 2],
    pub wither_head_pitch: [f32; 2],
    /// Ravager attack / stun / roar timers in ticks remaining.
    pub ravager_attack: f32,
    pub ravager_stun: f32,
    pub ravager_roar: f32,
    /// Iron golem attack / look-at-villager timers in ticks remaining, and crack level 0..3.
    pub golem_attack: f32,
    pub golem_look_villager: f32,
    pub golem_crack: u8,
    /// Snow golem wears its carved pumpkin.
    pub snow_pumpkin: bool,
    /// Horse family animation progresses (0..1) and tail wag ticks (0..8).
    pub horse_eat_grass: f32,
    pub horse_angry: f32,
    pub horse_eating: f32,
    pub horse_tail_wag: f32,
    /// Sheep grazing: neck angle 0..1 and head pitch in radians.
    pub sheep_neck: f32,
    pub sheep_head: f32,
    /// Panda worried variant during a thunderstorm.
    pub panda_scared: bool,
    /// Axolotl playing dead.
    pub axolotl_playing_dead: bool,
    /// Boat paddle phases (radians) and moving flags [left, right].
    pub boat_paddle_phase: [f32; 2],
    pub boat_paddle_moving: [bool; 2],
    /// Armor stand hit shake: ticks since the last hit (5 = inactive).
    pub stand_hit: f32,
    /// Camel dash jump cooldown in ticks (head tilt while > 0).
    pub camel_jump_cd: f32,
}

impl Default for MobAnim {
    fn default() -> Self {
        Self {
            timers: [-1.0; 6],
            tendril: 0.0,
            state: 0,
            rolled_up: false,
            camel_delta: 0.0,
            camel_dashing: false,
            fuse: 0.0,
            in_water: false,
            on_ground: true,
            attacking: false,
            left_handed: false,
            vex_charging: false,
            allay_dancing: false,
            allay_spinning: false,
            allay_spin: 0.0,
            allay_raise: 0.0,
            parrot_flap: 0.0,
            parrot_air: false,
            panda_sit: 0.0,
            panda_lie: 0.0,
            panda_roll: 0.0,
            panda_playing: 0.0,
            panda_sneeze: 0,
            panda_sneezing: false,
            panda_ask: 0,
            panda_eating: false,
            cat_sleep: 0.0,
            cat_tail_curl: 0.0,
            cat_head_down: 0.0,
            cat_collar: 255,
            wolf_collar: 255,
            wolf_beg: 0.0,
            wolf_tail: 0.0,
            wolf_angry: false,
            wolf_armor: false,
            horse_saddled: false,
            horse_chest: false,
            horse_armor: 0,
            llama_decor: 255,
            saddled: false,
            charged: false,
            held_kind: HELD_NONE,
            off_held_kind: HELD_NONE,
            illager_state: 0,
            piglin_charging: false,
            swing: 0.0,
            shulker_face: 255,
            squid_tilt: 0.0,
            squid_roll: 0.0,
            squid_tentacle: 0.0,
            dragon_wing: 0.0,
            has_passengers: false,
            parrot_party: false,
            dragon_hist: [[0.0; 2]; 64],
            dragon_latest: -1,
            dragon_frac: 0.0,
            dragon_phase: 0,
            dragon_dying_ticks: 0.0,
            wither_invul: 0,
            wither_overlay: false,
            wither_head_yaw: [0.0; 2],
            wither_head_pitch: [0.0; 2],
            ravager_attack: 0.0,
            ravager_stun: 0.0,
            ravager_roar: 0.0,
            golem_attack: 0.0,
            golem_look_villager: 0.0,
            golem_crack: 0,
            snow_pumpkin: true,
            horse_eat_grass: 0.0,
            horse_angry: 0.0,
            horse_eating: 0.0,
            horse_tail_wag: 0.0,
            sheep_neck: 0.0,
            sheep_head: 0.0,
            panda_scared: false,
            axolotl_playing_dead: false,
            boat_paddle_phase: [0.0; 2],
            boat_paddle_moving: [false; 2],
            stand_hit: 5.0,
            camel_jump_cd: 0.0,
        }
    }
}

/// A 32x32 RGBA item sprite to be written into the renderer's dynamic item atlas.
#[derive(Clone)]
pub struct ItemTileUpload {
    pub slot: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct RenderFeedback {
    pub total_chunks: usize,
    pub visible_chunks: usize,
    pub culled_chunks: usize,
    pub draw_calls: usize,
    pub triangles: usize,
    pub opaque_triangles: usize,
    pub cutout_triangles: usize,
    pub water_triangles: usize,
    pub player_triangles: usize,
    pub players_visible: usize,
    pub target_w: u32,
    pub target_h: u32,
    pub gpu_mesh_mb: f32,
    pub scene_time_ms: f32,
    pub has_rendered: bool,
}

/// Sign / hanging-sign text as sent to the renderer each frame.
#[derive(Debug, Clone)]
pub struct SignRenderData {
    /// Block minimum corner in world space.
    pub pos: [f32; 3],
    /// Vanilla `AbstractSignBlock.getRotationDegrees(state)`.
    pub rotation_deg: f32,
    pub hanging: bool,
    pub wall: bool,
    pub front: [String; 4],
    pub back: [String; 4],
    pub front_color: [u8; 3],
    pub back_color: [u8; 3],
    pub front_glow: bool,
    pub back_glow: bool,
    /// Combined sky/block light brightness 0..1.
    pub light: f32,
}

pub struct RenderBridge {
    pub frame: FrameData,
    pub mesh_ops: Vec<GpuMeshOp>,
    pub render_scale: f32,
    pub settings: RenderSettings,
    pub feedback: RenderFeedback,
    pub players: Vec<PlayerRender>,
    pub mobs: Vec<MobRender>,
    pub skin_uploads: Vec<SkinUpload>,
    pub hand: Option<HandRender>,
    pub hand_block: Option<HandBlockMesh>,
    pub world_items: Option<HandBlockMesh>,
    pub item_tile_uploads: Vec<ItemTileUpload>,
    /// Fresh 2048x2048 atlas RGBA (e.g. after applying a server resource pack); the renderer
    /// recreates the atlas texture and scene bind group from it.
    pub atlas_reload: Option<Vec<u8>>,
    pub screen_dimensions: [f32; 2],
    /// Sign block-entity text for the in-world text renderer.
    pub signs: Vec<SignRenderData>,
}

impl Default for RenderBridge {
    fn default() -> Self {
        Self {
            frame: FrameData::default(),
            mesh_ops: Vec::new(),
            render_scale: 1.0,
            settings: RenderSettings::default(),
            feedback: RenderFeedback::default(),
            players: Vec::new(),
            mobs: Vec::new(),
            skin_uploads: Vec::new(),
            hand: None,
            hand_block: None,
            world_items: None,
            item_tile_uploads: Vec::new(),
            atlas_reload: None,
            screen_dimensions: [1280.0, 720.0],
            signs: Vec::new(),
        }
    }
}
