//! Lightweight client-side particle system: block-break fragments (sampling the block atlas) and
//! coloured procedural sprite particles (smoke, flame, hearts, stars, dust, ...), driven by the
//! server's `level_particles` / `level_event` packets. Particles are drawn as camera-facing quads
//! merged into the world-item mesh.

use crate::render::entities::append_item_billboard;
use crate::render::HandBlockMesh;
use crate::world::mesh::Vertex;

/// Particle shapes for procedural sprites (see `particle_icon`).
pub const SHAPE_SMOKE: u8 = 0;
pub const SHAPE_FLAME: u8 = 1;
pub const SHAPE_HEART: u8 = 2;
pub const SHAPE_STAR: u8 = 3;
pub const SHAPE_DUST: u8 = 4;
pub const SHAPE_NOTE: u8 = 5;

#[derive(Debug, Clone)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub vx: f32,
    pub vy: f32,
    pub vz: f32,
    pub age: f32,
    pub life: f32,
    pub size: f32,
    /// Block state for block-texture fragments (`block_atlas == true`).
    pub block_state: u16,
    /// Texture layer and atlas-space UV sub-rect for block fragments.
    pub layer: u16,
    pub uv: [f32; 4],
    /// Procedural sprite shape + tint (for non-block particles).
    pub shape: u8,
    pub tint: [u8; 3],
    /// Downward acceleration (negative = rises) and velocity drag per second.
    pub gravity: f32,
    pub drag: f32,
    /// Billboard quad; when `block_frag` is false the sprite uses the item atlas.
    pub block_atlas: bool,
    /// Cache key / UV for the procedural sprite (resolved once).
    pub sprite_key: String,
    pub sprite_uv: Option<[f32; 4]>,
}

/// Visual style selected from a particle type name (registry key without namespace).
pub struct ParticleStyle {
    pub shape: u8,
    pub tint: [u8; 3],
    pub size: f32,
    pub life: f32,
    pub gravity: f32,
    pub drag: f32,
    /// Block particles sample the block's texture instead of a procedural sprite.
    pub block: bool,
    pub velocity_scale: f32,
}

/// Maps a vanilla particle type name (e.g. `flame`, `dust`, `block`) to a renderable style.
/// `tint_override` carries the colour for coloured particles (`dust`, `dust_color_transition`).
pub fn particle_style(name: &str, tint_override: Option<[u8; 3]>, scale: f32) -> ParticleStyle {
    let mut s = match name {
        "block" | "block_marker" | "falling_dust" => ParticleStyle { shape: SHAPE_SMOKE, tint: [255, 255, 255], size: 0.11, life: 0.8, gravity: 14.0, drag: 1.5, block: true, velocity_scale: 1.0 },
        "dust" | "dust_color_transition" => ParticleStyle { shape: SHAPE_DUST, tint: [255, 255, 255], size: 0.13, life: 1.0, gravity: 0.4, drag: 0.4, block: false, velocity_scale: 0.4 },
        "flame" | "small_flame" | "lava" | "dripping_lava" | "falling_lava" | "landing_lava" => ParticleStyle { shape: SHAPE_FLAME, tint: [255, 160, 48], size: 0.10, life: 0.9, gravity: -0.8, drag: 0.3, block: false, velocity_scale: 0.15 },
        "soul_fire_flame" | "soul" => ParticleStyle { shape: SHAPE_FLAME, tint: [96, 220, 255], size: 0.10, life: 1.0, gravity: -0.6, drag: 0.4, block: false, velocity_scale: 0.15 },
        "smoke" | "large_smoke" | "campfire_cosy_smoke" | "campfire_signal_smoke" | "white_smoke" => ParticleStyle { shape: SHAPE_SMOKE, tint: [70, 70, 72], size: 0.14, life: 1.4, gravity: -0.7, drag: 0.8, block: false, velocity_scale: 0.2 },
        "poof" | "explosion" => ParticleStyle { shape: SHAPE_SMOKE, tint: [215, 215, 215], size: 0.16, life: 0.8, gravity: 0.0, drag: 1.6, block: false, velocity_scale: 0.6 },
        "explosion_emitter" => ParticleStyle { shape: SHAPE_SMOKE, tint: [245, 245, 245], size: 0.45, life: 1.0, gravity: 0.0, drag: 1.4, block: false, velocity_scale: 1.4 },
        "cloud" | "ash" | "white_ash" | "crimson_spore" | "warped_spore" | "spore_blossom_air" | "sneeze" | "dust_plume" => ParticleStyle { shape: SHAPE_SMOKE, tint: [235, 235, 235], size: 0.16, life: 1.2, gravity: -0.2, drag: 0.6, block: false, velocity_scale: 0.2 },
        "crit" | "enchanted_hit" | "instant_effect" | "effect" => ParticleStyle { shape: SHAPE_STAR, tint: [255, 250, 220], size: 0.11, life: 0.6, gravity: 2.0, drag: 0.8, block: false, velocity_scale: 0.6 },
        "enchant" => ParticleStyle { shape: SHAPE_STAR, tint: [150, 190, 255], size: 0.10, life: 1.2, gravity: 0.2, drag: 0.4, block: false, velocity_scale: 0.5 },
        "portal" | "reverse_portal" | "end_rod" | "dragon_breath" | "glow" | "sculk_soul" | "sculk_charge_pop" => ParticleStyle { shape: SHAPE_STAR, tint: [190, 120, 255], size: 0.12, life: 1.3, gravity: 0.0, drag: 0.3, block: false, velocity_scale: 0.3 },
        "heart" | "damage_indicator" => ParticleStyle { shape: SHAPE_HEART, tint: if name == "heart" { [235, 48, 64] } else { [150, 32, 32] }, size: 0.13, life: 0.9, gravity: -0.6, drag: 0.5, block: false, velocity_scale: 0.2 },
        "happy_villager" | "totem_of_undying" => ParticleStyle { shape: SHAPE_STAR, tint: [110, 230, 110], size: 0.12, life: 1.0, gravity: -0.5, drag: 0.5, block: false, velocity_scale: 0.3 },
        "note" => ParticleStyle { shape: SHAPE_NOTE, tint: [255, 220, 90], size: 0.13, life: 1.0, gravity: -0.5, drag: 0.4, block: false, velocity_scale: 0.15 },
        "sweep_attack" | "gust" | "small_gust" => ParticleStyle { shape: SHAPE_STAR, tint: [240, 240, 255], size: 0.18, life: 0.4, gravity: 0.0, drag: 2.0, block: false, velocity_scale: 1.0 },
        "bubble" | "bubble_pop" | "splash" | "rain" | "dripping_water" | "falling_water" | "dripping_dripstone_water" | "falling_dripstone_water" => ParticleStyle { shape: SHAPE_DUST, tint: [150, 200, 255], size: 0.08, life: 0.7, gravity: 4.0, drag: 1.0, block: false, velocity_scale: 0.4 },
        "lava_drip" => ParticleStyle { shape: SHAPE_DUST, tint: [255, 120, 30], size: 0.08, life: 0.7, gravity: 4.0, drag: 1.0, block: false, velocity_scale: 0.4 },
        "mycelium" | "spore" | "infested" | "witch" | "angry_villager" | "scrape" | "wax_on" | "wax_off" | "electric_spark" | "end_rod_small" | "gust_dust" => ParticleStyle { shape: SHAPE_SMOKE, tint: [200, 200, 205], size: 0.10, life: 0.8, gravity: 0.2, drag: 0.8, block: false, velocity_scale: 0.3 },
        "item" | "item_slime" | "item_cobweb" | "item_snowball" => ParticleStyle { shape: SHAPE_DUST, tint: [225, 225, 225], size: 0.10, life: 0.7, gravity: 8.0, drag: 1.2, block: false, velocity_scale: 0.5 },
        _ => ParticleStyle { shape: SHAPE_SMOKE, tint: [210, 210, 215], size: 0.10, life: 0.8, gravity: 0.3, drag: 1.0, block: false, velocity_scale: 0.5 },
    };
    if let Some(t) = tint_override {
        s.tint = t;
    }
    if name == "dust" || name == "dust_color_transition" {
        s.size = (0.10 + 0.09 * scale).clamp(0.08, 0.5);
    }
    s
}

/// Generates a 32x32 RGBA icon for a procedural particle sprite (white/grey shape masked by
/// alpha; the tint is applied through the vertex colour).
pub fn particle_icon(shape: u8, tint: [u8; 3]) -> Vec<u8> {
    const S: i32 = 32;
    let mut out = vec![0u8; (S * S * 4) as usize];
    let mut put = |x: i32, y: i32, a: f32| {
        if x < 0 || y < 0 || x >= S || y >= S || a <= 0.0 {
            return;
        }
        let i = ((y * S + x) * 4) as usize;
        let shade = 1.0 - 0.18 * ((x + y) as f32 / (2.0 * S as f32));
        out[i] = (tint[0] as f32 * shade).min(255.0) as u8;
        out[i + 1] = (tint[1] as f32 * shade).min(255.0) as u8;
        out[i + 2] = (tint[2] as f32 * shade).min(255.0) as u8;
        out[i + 3] = (a * 255.0) as u8;
    };
    for y in 0..S {
        for x in 0..S {
            let u = (x as f32 + 0.5) / S as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / S as f32 * 2.0 - 1.0;
            match shape {
                SHAPE_SMOKE => {
                    let r = (u * u + v * v).sqrt();
                    let a = (1.0 - r / 0.85).clamp(0.0, 1.0);
                    put(x, y, (a * 1.4).min(1.0) * 0.92);
                }
                SHAPE_FLAME => {
                    // Teardrop: wider at the bottom, pointed at the top.
                    let w = (1.0 - (v + 0.25).abs() * 0.9).clamp(0.0, 1.0) * (0.55 + 0.35 * (v + 1.0) * 0.5);
                    let a = (w - u.abs() * 1.1).clamp(0.0, 1.0) * 2.2;
                    let core = (0.45 - u.abs() * 1.4 - (v + 0.2).abs() * 0.5).clamp(0.0, 1.0);
                    put(x, y, (a * 0.9 + core * 0.4).min(1.0));
                }
                SHAPE_HEART => {
                    let hx = u * 1.25;
                    let hy = -v * 1.25 + 0.25;
                    let d = (hx * hx + hy * hy - 0.55).powi(3) - hx * hx * hy * hy * hy;
                    put(x, y, if d < 0.0 { 1.0 } else { 0.0 });
                }
                SHAPE_STAR => {
                    let a = u.atan2(v);
                    let r = (u * u + v * v).sqrt();
                    let star = 0.42 + 0.22 * ((a * 4.0).cos());
                    let fade = (1.0 - r / star).clamp(0.0, 1.0);
                    put(x, y, if r < star { (0.35 + fade * 1.6).min(1.0) } else { 0.0 });
                }
                SHAPE_NOTE => {
                    // Simple note: round head bottom-left + stem + flag.
                    let head = ((u + 0.3) * (u + 0.3) + (v - 0.45) * (v - 0.45)).sqrt();
                    let in_head = head < 0.36;
                    let in_stem = (u - 0.1).abs() < 0.09 && v > -0.55 && v < 0.5;
                    let in_flag = v > -0.55 && v < -0.05 && (u - 0.1).abs() < (v + 0.55) * 0.9 + 0.15 && u > 0.05;
                    put(x, y, if in_head || in_stem || in_flag { 1.0 } else { 0.0 });
                }
                _ => {
                    // SHAPE_DUST: soft round puff with a brighter centre.
                    let r = (u * u + v * v).sqrt();
                    let a = (1.0 - r / 0.75).clamp(0.0, 1.0);
                    put(x, y, (a * a * 1.5).min(1.0) * 0.9);
                }
            }
        }
    }
    out
}

/// Appends a camera-facing quad sampling the block atlas (used for block-fragment particles).
#[allow(clippy::too_many_arguments)]
pub fn append_atlas_billboard(layer: u16, uv: [f32; 4], center: [f32; 3], half: f32, cam_right: [f32; 3], cam_up: [f32; 3], sky: u8, block_l: u8, out: &mut HandBlockMesh) {
    let data = (layer as u32 & 0xFFFF) | (1u32 << 16) | ((sky.min(15) as u32) << 24) | ((block_l.min(15) as u32) << 28);
    let target = &mut out.cutout;
    let base = target.vertices.len() as u32;
    let signs = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let uvs = [(uv[0], uv[3]), (uv[2], uv[3]), (uv[2], uv[1]), (uv[0], uv[1])];
    for i in 0..4 {
        let (sx, sy) = signs[i];
        let p = [center[0] + (cam_right[0] * sx + cam_up[0] * sy) * half, center[1] + (cam_right[1] * sx + cam_up[1] * sy) * half, center[2] + (cam_right[2] * sx + cam_up[2] * sy) * half];
        target.vertices.push(Vertex { pos: p, uv: [uvs[i].0, uvs[i].1], data, color: [255, 255, 255, 255] });
    }
    target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Builds the particle draw batch: block fragments use the atlas, sprite particles use their
/// resolved item-atlas UV. Particles shrink and fade (sprites fade via a shrinking quad).
#[allow(clippy::too_many_arguments)]
pub fn build_particle_mesh(particles: &[Particle], cam_right: [f32; 3], cam_up: [f32; 3], out: &mut HandBlockMesh) {
    for p in particles.iter() {
        let t = (p.age / p.life.max(0.01)).clamp(0.0, 1.0);
        let half = p.size * (1.0 - 0.55 * t * t) * 0.64;
        let center = [p.x, p.y + 0.06, p.z];
        if p.block_atlas {
            append_atlas_billboard(p.layer, p.uv, center, half.max(0.01), cam_right, cam_up, 15, 15, out);
        } else if let Some(uv) = p.sprite_uv {
            append_item_billboard(uv, center, half.max(0.01), cam_right, cam_up, 15, 15, out);
        }
    }
}
