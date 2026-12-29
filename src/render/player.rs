//! Player model geometry for remote players (vanilla-style 64x64 skin layout, slim/wide arms,
//! head pitch/yaw, limb swing, overlay layers and sneaking pose).
//!
//! Model space (before entity rotation): Y up, feet at y=0, front faces -Z, +X is the
//! character's right-hand side. Units are skin pixels (32 px tall); the mesh scales by 15/16
//! and 1/16 to blocks, matching vanilla's humanoid proportions.

use crate::render::vmodel::{mat_vec, rot_matrix};
use crate::render::{HandBlockMesh, HandRender, PlayerRender};
use crate::world::assets::Assets;
use crate::world::mesh::{MeshData, Vertex};
use crate::world::registry::Registry;
use bytemuck::{Pod, Zeroable};

/// Converts any Minecraft skin bitmap (64x64, legacy 64x32, or HD multiples) into a 64x64 RGBA
/// texture that matches the model UV layout used by the player mesh.
pub fn normalize_skin(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 64 * 64 * 4];
    if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
        return out;
    }
    if w == 64 && h == 64 {
        out.copy_from_slice(&rgba[..64 * 64 * 4]);
        return out;
    }
    if w == 64 && h == 32 {
        out[..64 * 32 * 4].copy_from_slice(&rgba[..64 * 32 * 4]);
        return out;
    }
    // Nearest-neighbour resample into 64x64 (handles 128x128 HD skins and odd legacy sizes).
    for y in 0..64u32 {
        for x in 0..64u32 {
            let sx = ((x as u64 * w as u64) / 64) as u32;
            let sy = ((y as u64 * h as u64) / 64) as u32;
            let si = ((sy.min(h - 1) * w + sx.min(w - 1)) * 4) as usize;
            let di = ((y * 64 + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
        }
    }
    out
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PlayerVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    /// (shade, sky*17, block*17, 255) as unorm bytes
    pub light: [u8; 4],
}

#[derive(Default)]
pub struct PlayerMesh {
    pub vertices: Vec<PlayerVertex>,
    pub indices: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Light {
    sky: u8,
    block: u8,
    /// Red damage-flash amount 0..1 (written into the unused 4th light byte).
    flash: f32,
}

fn shade_byte(s: f32) -> u8 {
    (s.clamp(0.0, 1.0) * 255.0) as u8
}

fn rot_x(p: [f32; 3], pivot: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    let x = p[0] - pivot[0];
    let y = p[1] - pivot[1];
    let z = p[2] - pivot[2];
    [pivot[0] + x, pivot[1] + y * c - z * s, pivot[2] + y * s + z * c]
}

fn rot_y(p: [f32; 3], pivot: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    let x = p[0] - pivot[0];
    let y = p[1] - pivot[1];
    let z = p[2] - pivot[2];
    [pivot[0] + x * c + z * s, pivot[1] + y, pivot[2] - x * s + z * c]
}

fn rot_z(p: [f32; 3], pivot: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    let x = p[0] - pivot[0];
    let y = p[1] - pivot[1];
    let z = p[2] - pivot[2];
    [pivot[0] + x * c - y * s, pivot[1] + x * s + y * c, pivot[2] + z]
}

struct PartTransform {
    pivot: [f32; 3],
    rx: f32,
    ry: f32,
    rz: f32,
}

impl PartTransform {
    fn new(pivot: [f32; 3], rx: f32, ry: f32, rz: f32) -> Self {
        Self { pivot, rx, ry, rz }
    }
    fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let p = if self.rx != 0.0 { rot_x(p, self.pivot, self.rx) } else { p };
        let p = if self.ry != 0.0 { rot_y(p, self.pivot, self.ry) } else { p };
        let p = if self.rz != 0.0 { rot_z(p, self.pivot, self.rz) } else { p };
        p
    }
}

struct BoxSpec {
    origin: [f32; 3],
    size: [f32; 3],
    uv: [f32; 2],
    inflate: f32,
    overlay: bool,
    /// Lean around the hips (radians, negative = forward) for the sneaking pose.
    lean: f32,
    /// Flip all V coordinates (used by the first-person arm so the hand is at +Y).
    flip_v: bool,
    /// UV denominator: [texture_w, texture_h] in the units used by `uv` (64, 64 for normalised textures).
    tex: [f32; 2],
}

/// Emits one textured box. `map` converts model pixel space (Y up) into final vertex positions
/// (world space for entities, camera-relative world space for the first-person arm).
#[allow(clippy::too_many_arguments)]
fn add_box(
    out: &mut PlayerMesh,
    b: &BoxSpec,
    transform: &PartTransform,
    light: Light,
    map: &dyn Fn([f32; 3]) -> [f32; 3],
) {
    let x0 = b.origin[0] - b.inflate;
    let y0 = b.origin[1] - b.inflate;
    let z0 = b.origin[2] - b.inflate;
    let x1 = b.origin[0] + b.size[0] + b.inflate;
    let y1 = b.origin[1] + b.size[1] + b.inflate;
    let z1 = b.origin[2] + b.size[2] + b.inflate;
    // Vanilla keeps the UV layout of a cube based on its un-inflated size and only expands the
    // geometry for `inflate` (CubeDeformation), so skin/armor/wool layers stay aligned with the
    // standard texture layout.
    let (w, h, d) = (b.size[0], b.size[1], b.size[2]);
    let (u, v) = (b.uv[0], b.uv[1]);
    // (rect u0,v0, rect w,h in texture pixels, corners in UV order [(u0,v1),(u1,v1),(u1,v0),(u0,v0)], shade)
    let faces: [((f32, f32, f32, f32), [[f32; 3]; 4], f32); 6] = [
        // front (-Z): +X side of the texture (u0) is on the left when viewed from the front
        ((u + d, v + d, w, h), [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]], 0.94),
        // back (+Z)
        ((u + 2.0 * d + w, v + d, w, h), [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]], 0.84),
        // right (+X)
        ((u, v + d, d, h), [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]], 0.80),
        // left (-X)
        ((u + d + w, v + d, d, h), [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]], 0.80),
        // top (+Y)
        ((u + d, v, w, d), [[x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1]], 1.0),
        // bottom (-Y)
        ((u + d + w, v, w, d), [[x0, y0, z0], [x0, y0, z1], [x1, y0, z1], [x1, y0, z0]], 0.56),
    ];
    let tex_u = b.tex[0].max(1.0);
    let tex_v = b.tex[1].max(1.0);
    for ((ru, rv, rw, rh), corners, shade) in faces {
        let base = out.vertices.len() as u32;
        let uv0 = ru / tex_u;
        let uv1 = (ru + rw) / tex_u;
        let mut vv0 = rv / tex_v;
        let mut vv1 = (rv + rh) / tex_v;
        if b.flip_v {
            std::mem::swap(&mut vv0, &mut vv1);
        }
        let uvs = [(uv0, vv1), (uv1, vv1), (uv1, vv0), (uv0, vv0)];
        let shade_val = if b.overlay { shade * 1.0 } else { shade };
        for i in 0..4 {
            let mut p = transform.apply(corners[i]);
            if b.lean != 0.0 {
                p = rot_x(p, [0.0, 12.0, 0.0], b.lean);
            }
            let pb = map(p);
            out.vertices.push(PlayerVertex {
                pos: pb,
                uv: [uvs[i].0, uvs[i].1],
                light: [shade_byte(shade_val), light.sky.saturating_mul(17), light.block.saturating_mul(17), (light.flash.clamp(0.0, 1.0) * 255.0) as u8],
            });
        }
        out.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Output of an entity mesh build: the base layer plus optional armor-layer meshes (each
/// referencing an armor material and layer texture so the renderer can bind the right texture).
#[derive(Default)]
pub struct LayeredMesh {
    pub base: PlayerMesh,
    /// (skin texture id of the armor layer, mesh)
    pub armor: Vec<(u128, PlayerMesh)>,
}

impl PlayerMesh {
    fn new() -> Self {
        Self { vertices: Vec::new(), indices: Vec::new() }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_armor(
    out: &mut LayeredMesh,
    mat: Option<u8>,
    layer: u8,
    origin: [f32; 3],
    size: [f32; 3],
    uv: [f32; 2],
    inflate: f32,
    lean: f32,
    tf: &PartTransform,
    light: Light,
    map: &dyn Fn([f32; 3]) -> [f32; 3],
) {
    let Some(mat) = mat else { return };
    let mut mesh = PlayerMesh::new();
    add_box(&mut mesh, &BoxSpec { origin, size, uv, inflate, overlay: false, lean, flip_v: false, tex: [64.0, 64.0] }, tf, light, map);
    out.armor.push((crate::render::entities::armor_skin_id(mat, layer), mesh));
}

/// Adds vanilla-style armor layers for a humanoid rig: layer 0 (helmet, chestplate + sleeves,
/// boots) and layer 1 (leggings = body + legs) from the 64x32 armor textures.
#[allow(clippy::too_many_arguments)]
fn add_humanoid_armor(
    out: &mut LayeredMesh,
    equip: crate::render::EquipRender,
    light: Light,
    map: &dyn Fn([f32; 3]) -> [f32; 3],
    slim: bool,
    lean: f32,
    leg_r: &PartTransform,
    leg_l: &PartTransform,
    arm_r: &PartTransform,
    arm_l: &PartTransform,
    head: &PartTransform,
    torso: &PartTransform,
) {
    let aw = if slim { 3.0 } else { 4.0 };
    let arm_lox = if slim { -7.0 } else { -8.0 };
    // Layer 0: helmet, chestplate (+arms), boots.
    emit_armor(out, equip.head, 0, [-4.0, 24.0, -4.0], [8.0, 8.0, 8.0], [0.0, 0.0], 1.0, lean, head, light, map);
    emit_armor(out, equip.chest, 0, [-4.0, 12.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0], 1.0, lean, torso, light, map);
    emit_armor(out, equip.chest, 0, [4.0, 12.0, -2.0], [aw, 12.0, 4.0], [40.0, 16.0], 1.0, lean, arm_r, light, map);
    emit_armor(out, equip.chest, 0, [arm_lox, 12.0, -2.0], [aw, 12.0, 4.0], [40.0, 16.0], 1.0, lean, arm_l, light, map);
    emit_armor(out, equip.feet, 0, [0.0, 0.0, -2.0], [4.0, 12.0, 4.0], [0.0, 16.0], 1.0, 0.0, leg_r, light, map);
    emit_armor(out, equip.feet, 0, [-4.0, 0.0, -2.0], [4.0, 12.0, 4.0], [0.0, 16.0], 1.0, 0.0, leg_l, light, map);
    // Layer 1: leggings (body + legs, 0.5 px inflation).
    emit_armor(out, equip.legs, 1, [-4.0, 12.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0], 0.5, lean, torso, light, map);
    emit_armor(out, equip.legs, 1, [0.0, 0.0, -2.0], [4.0, 12.0, 4.0], [0.0, 16.0], 0.5, 0.0, leg_r, light, map);
    emit_armor(out, equip.legs, 1, [-4.0, 0.0, -2.0], [4.0, 12.0, 4.0], [0.0, 16.0], 0.5, 0.0, leg_l, light, map);
}

/// Builds a posed layered mesh (base + armor) for a player (feet at `p.pos`).
pub fn build_player_mesh(p: &PlayerRender) -> LayeredMesh {
    let mut out = LayeredMesh { base: PlayerMesh { vertices: Vec::with_capacity(14 * 6 * 4), indices: Vec::with_capacity(14 * 6 * 6) }, armor: Vec::new() };
    let light = Light { sky: p.light_sky.min(15), block: p.light_block.min(15), flash: p.hurt.clamp(0.0, 1.0) };
    let entity_rot_y = std::f32::consts::PI - p.yaw.to_radians();
    let mut base = p.pos;
    let amp = p.walk_amp.clamp(0.0, 1.2);
    if p.sneaking {
        base[1] -= 0.10;
    }
    let bob = (p.walk_phase * 2.0).sin() * 0.018 * amp;
    base[1] += bob;
    let death_roll = p.death.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2 * 0.95;

    let swing = p.walk_phase.sin() * amp * 0.85;
    let lean = if p.sneaking { -0.42 } else { 0.0 };

    // Model pixel space -> world space: vanilla renders the 32 px humanoid at 15/16 scale
    // (1.875 blocks tall); yaw 0 faces +Z and yaw 90 faces -X.
    let map = move |p: [f32; 3]| -> [f32; 3] {
        const SCALE: f32 = 15.0 / 16.0;
        let mut pb = [p[0] * SCALE / 16.0, p[1] * SCALE / 16.0, p[2] * SCALE / 16.0];
        if death_roll != 0.0 {
            pb = rot_z(pb, [0.0, 0.0, 0.0], death_roll);
        }
        let (s, c) = entity_rot_y.sin_cos();
        let (x, z) = (pb[0], pb[2]);
        pb[0] = x * c + z * s + base[0];
        pb[1] += base[1];
        pb[2] = -x * s + z * c + base[2];
        pb
    };

    // ----- legs (pivot at hips y=12); right leg on +X -----
    let (leg_r, leg_l) = if p.riding {
        // BipedEntityModel.setAngles riding pose: thighs forward, knees out.
        (
            PartTransform::new([2.0, 12.0, 0.0], -1.4137167, (std::f32::consts::PI / 10.0), 0.07853982),
            PartTransform::new([-2.0, 12.0, 0.0], -1.4137167, -(std::f32::consts::PI / 10.0), -0.07853982),
        )
    } else {
        (
            PartTransform::new([2.0, 12.0, 0.0], -swing * 0.8, 0.0, 0.0),
            PartTransform::new([-2.0, 12.0, 0.0], swing * 0.8, 0.0, 0.0),
        )
    };
    let leg_specs = [
        ([0.0, 0.0, -2.0], [0.0, 16.0], 0.0, false, &leg_r),
        ([0.0, 0.0, -2.0], [0.0, 32.0], 0.25, true, &leg_r),
        ([-4.0, 0.0, -2.0], [16.0, 48.0], 0.0, false, &leg_l),
        ([-4.0, 0.0, -2.0], [0.0, 48.0], 0.25, true, &leg_l),
    ];
    for (origin, uv, inflate, overlay, tf) in leg_specs {
        add_box(&mut out.base, &BoxSpec { origin, size: [4.0, 12.0, 4.0], uv, inflate, overlay, lean: 0.0, flip_v: false, tex: [64.0, 64.0] }, tf, light, &map);
    }

    // ----- torso (pivot at hips) -----
    let torso = PartTransform::new([0.0, 12.0, 0.0], 0.0, 0.0, 0.0);
    for (uv, inflate, overlay) in [([16.0, 16.0], 0.0, false), ([16.0, 32.0], 0.25, true)] {
        add_box(&mut out.base, &BoxSpec { origin: [-4.0, 12.0, -2.0], size: [8.0, 12.0, 4.0], uv, inflate, overlay, lean, flip_v: false, tex: [64.0, 64.0] }, &torso, light, &map);
    }

    // ----- arms (pivot at shoulders y=22) -----
    let slim = p.slim;
    let arm_w = if slim { 3.0 } else { 4.0 };
    // Wide: right [4, 8], left [-8, -4]. Slim: right [4, 7], left [-7, -4].
    let r_origin_x = 4.0;
    let l_origin_x = if slim { -7.0 } else { -8.0 };
    let ride_arm = if p.riding { -(std::f32::consts::PI / 5.0) } else { 0.0 };
    let arm_r = PartTransform::new([5.0, 22.0, 0.0], swing + ride_arm, 0.0, 0.06);
    let arm_l = PartTransform::new([-5.0, 22.0, 0.0], -swing + ride_arm, 0.0, -0.06);
    let arm_specs = [
        (r_origin_x, [40.0, 16.0], 0.0, false, &arm_r),
        (r_origin_x, [40.0, 32.0], 0.25, true, &arm_r),
        (l_origin_x, [32.0, 48.0], 0.0, false, &arm_l),
        (l_origin_x, [48.0, 48.0], 0.25, true, &arm_l),
    ];
    for (ox, uv, inflate, overlay, tf) in arm_specs {
        add_box(&mut out.base, &BoxSpec { origin: [ox, 12.0, -2.0], size: [arm_w, 12.0, 4.0], uv, inflate, overlay, lean, flip_v: false, tex: [64.0, 64.0] }, tf, light, &map);
    }

    // ----- head (pivot at neck y=24) -----
    let mut head_rel = p.head_yaw - p.yaw;
    while head_rel > 180.0 {
        head_rel -= 360.0;
    }
    while head_rel < -180.0 {
        head_rel += 360.0;
    }
    let head = PartTransform::new([0.0, 24.0, 0.0], -p.pitch.to_radians(), head_rel.to_radians(), 0.0);
    for (uv, inflate, overlay) in [([0.0, 0.0], 0.0, false), ([32.0, 0.0], 0.5, true)] {
        add_box(&mut out.base, &BoxSpec { origin: [-4.0, 24.0, -4.0], size: [8.0, 8.0, 8.0], uv, inflate, overlay, lean, flip_v: false, tex: [64.0, 64.0] }, &head, light, &map);
    }

    add_humanoid_armor(&mut out, p.equip, light, &map, slim, lean, &leg_r, &leg_l, &arm_r, &arm_l, &head, &torso);
    out
}

fn cam_to_world(v: [f32; 3], cam_pos: [f32; 3], cam_right: [f32; 3], cam_up: [f32; 3], cam_fwd: [f32; 3]) -> [f32; 3] {
    [
        cam_pos[0] + cam_right[0] * v[0] + cam_up[0] * v[1] + cam_fwd[0] * v[2],
        cam_pos[1] + cam_right[1] * v[0] + cam_up[1] * v[1] + cam_fwd[1] * v[2],
        cam_pos[2] + cam_right[2] * v[0] + cam_up[2] * v[1] + cam_fwd[2] * v[2],
    ]
}

/// Affine transform in vanilla camera/view space (blocks; +X right, +Y up, +Z toward the viewer,
/// so the camera looks down -Z). Ops post-multiply like vanilla's `MatrixStack`.
#[derive(Clone, Copy)]
struct ViewXf {
    m: [[f32; 3]; 3],
    t: [f32; 3],
}

impl ViewXf {
    fn identity() -> Self {
        Self { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] }
    }
    fn mul(self, o: ViewXf) -> ViewXf {
        let mut m = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = self.m[i][0] * o.m[0][j] + self.m[i][1] * o.m[1][j] + self.m[i][2] * o.m[2][j];
            }
        }
        let t = [
            self.m[0][0] * o.t[0] + self.m[0][1] * o.t[1] + self.m[0][2] * o.t[2] + self.t[0],
            self.m[1][0] * o.t[0] + self.m[1][1] * o.t[1] + self.m[1][2] * o.t[2] + self.t[1],
            self.m[2][0] * o.t[0] + self.m[2][1] * o.t[1] + self.m[2][2] * o.t[2] + self.t[2],
        ];
        ViewXf { m, t }
    }
    fn translate(self, x: f32, y: f32, z: f32) -> ViewXf {
        self.mul(ViewXf { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [x, y, z] })
    }
    fn rot_x(self, deg: f32) -> ViewXf {
        let (s, c) = deg.to_radians().sin_cos();
        self.mul(ViewXf { m: [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]], t: [0.0; 3] })
    }
    fn rot_y(self, deg: f32) -> ViewXf {
        let (s, c) = deg.to_radians().sin_cos();
        self.mul(ViewXf { m: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]], t: [0.0; 3] })
    }
    fn rot_z(self, deg: f32) -> ViewXf {
        let (s, c) = deg.to_radians().sin_cos();
        self.mul(ViewXf { m: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] })
    }
    fn scale(self, s: f32) -> ViewXf {
        let mut m = self.m;
        for row in m.iter_mut() {
            for v in row.iter_mut() {
                *v *= s;
            }
        }
        ViewXf { m, t: self.t }
    }
    fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * v[0] + self.m[0][1] * v[1] + self.m[0][2] * v[2] + self.t[0],
            self.m[1][0] * v[0] + self.m[1][1] * v[1] + self.m[1][2] * v[2] + self.t[1],
            self.m[2][0] * v[0] + self.m[2][1] * v[1] + self.m[2][2] * v[2] + self.t[2],
        ]
    }
}

/// Maps vanilla view-space coordinates (x right, y up, z back) to world space using the camera
/// basis. View +Z points behind the camera (-cam_fwd). `xy_scale` compensates the fixed 70-degree
/// first-person hand projection when the frame is rendered with a different world FOV.
fn view_to_world(p: [f32; 3], xy_scale: f32, cam_pos: [f32; 3], cam_right: [f32; 3], cam_up: [f32; 3], cam_fwd: [f32; 3]) -> [f32; 3] {
    let x = p[0] * xy_scale;
    let y = p[1] * xy_scale;
    let z = p[2];
    [
        cam_pos[0] + cam_right[0] * x + cam_up[0] * y - cam_fwd[0] * z,
        cam_pos[1] + cam_right[1] * x + cam_up[1] * y - cam_fwd[1] * z,
        cam_pos[2] + cam_right[2] * x + cam_up[2] * y - cam_fwd[2] * z,
    ]
}

/// Vanilla item display transform for first person (from item/generated.json,
/// item/handheld.json, item/handheld_rod.json, block/block.json, and
/// Transformation.apply(leftHanded)): translate(rotation), rotateXYZ, scale, then the item
/// model's own centring translate(-0.5, -0.5, -0.5).
fn item_display_xf(kind: u8, left: bool) -> ViewXf {
    let x = ViewXf::identity();
    match kind {
        3 => x.rot_y(if left { 135.0 } else { 45.0 }).scale(0.40).translate(-0.5, -0.5, -0.5),
        2 => x.translate(0.0, 1.6 / 16.0, 0.8 / 16.0).rot_y(90.0).rot_z(25.0).scale(0.68).translate(-0.5, -0.5, -0.5),
        1 => x
            .translate(if left { -1.13 / 16.0 } else { 1.13 / 16.0 }, 3.2 / 16.0, 1.13 / 16.0)
            .rot_y(-90.0)
            .rot_z(25.0)
            .scale(0.68)
            .translate(-0.5, -0.5, -0.5),
        _ => {
            if left {
                x.translate(-1.13 / 16.0, 3.2 / 16.0, 1.13 / 16.0).rot_y(90.0).rot_z(-25.0).scale(0.68).translate(-0.5, -0.5, -0.5)
            } else {
                x.translate(1.13 / 16.0, 3.2 / 16.0, 1.13 / 16.0).rot_y(-90.0).rot_z(25.0).scale(0.68).translate(-0.5, -0.5, -0.5)
            }
        }
    }
}

/// Vanilla `HeldItemRenderer.renderFirstPersonItem` item chain for the default (not using item)
/// branch: swing translate, `applyEquipOffset`, `applySwingOffset`, then the item display transform.
fn first_person_item_xf(hand: &HandRender, main: bool, kind: u8) -> ViewXf {
    let side = if main { 1.0f32 } else { -1.0f32 };
    let swing = if main { hand.swing_main } else { hand.swing_off }.clamp(0.0, 1.0);
    let equip = if main { hand.equip_main } else { hand.equip_off };
    let g0 = swing.sqrt();
    let n = -0.4 * (g0 * std::f32::consts::PI).sin();
    let m = 0.2 * (g0 * 2.0 * std::f32::consts::PI).sin();
    let o = -0.2 * (swing * std::f32::consts::PI).sin();
    let mut x = ViewXf::identity().translate(side * n, m, o);
    // applyEquipOffset
    x = x.translate(side * 0.56, -0.52 + equip * -0.6, -0.72);
    // applySwingOffset
    let f = (swing * swing * std::f32::consts::PI).sin();
    x = x.rot_y(side * (45.0 + f * -20.0));
    let g = (g0 * std::f32::consts::PI).sin();
    x = x.rot_z(side * g * -20.0);
    x = x.rot_x(g * -80.0);
    x = x.rot_y(side * -45.0);
    x.mul(item_display_xf(kind, !main))
}

/// Vanilla `HeldItemRenderer.renderArmHoldingItem` chain for the empty right hand.
fn first_person_arm_xf(hand: &HandRender) -> ViewXf {
    let swing = hand.swing_main.clamp(0.0, 1.0);
    let equip = hand.equip_main;
    let g = swing.sqrt();
    let h = -0.3 * (g * std::f32::consts::PI).sin();
    let i = 0.4 * (g * 2.0 * std::f32::consts::PI).sin();
    let j = -0.4 * (swing * std::f32::consts::PI).sin();
    let mut x = ViewXf::identity().translate(h + 0.64000005, i - 0.6 + equip * -0.6, j - 0.71999997);
    x = x.rot_y(45.0);
    let k = (swing * swing * std::f32::consts::PI).sin();
    let l = (g * std::f32::consts::PI).sin();
    x = x.rot_y(l * 70.0);
    x = x.rot_z(k * -20.0);
    x = x.translate(-1.0, 3.6, 3.5);
    x = x.rot_z(120.0);
    x = x.rot_x(200.0);
    x = x.rot_y(-135.0);
    x.translate(5.6, 0.0, 0.0)
}

fn shade_from_normal(n: [f32; 3]) -> f32 {
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
    let (nx, ny, nz) = (n[0] / l, n[1] / l, n[2] / l);
    if ny > 0.5 {
        1.0
    } else if ny < -0.5 {
        0.56
    } else if nx.abs() >= nz.abs() {
        0.80
    } else if nz < 0.0 {
        0.94
    } else {
        0.84
    }
}

/// Emits one vanilla `ModelPart.Cuboid` (pixel offsets relative to the part pivot, Y-down model
/// space) transformed by a camera-space matrix, into world-space player vertices. Follows
/// `ModelPart.Cuboid`'s quad/UV layout exactly.
#[allow(clippy::too_many_arguments)]
fn emit_view_cuboid(
    out: &mut PlayerMesh,
    xf: &ViewXf,
    x: f32,
    y: f32,
    z: f32,
    sx: f32,
    sy: f32,
    sz: f32,
    extra: f32,
    u: f32,
    v: f32,
    tex_w: f32,
    tex_h: f32,
    light: Light,
    xy_scale: f32,
    cam_pos: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    cam_fwd: [f32; 3],
) {
    let (x0, y0, z0) = (x - extra, y - extra, z - extra);
    let (x1, y1, z1) = (x + sx + extra, y + sy + extra, z + sz + extra);
    let verts = [
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y1, z0],
        [x0, y1, z0],
        [x0, y0, z1],
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
    ];
    let (j, k, l, m, n, o) = (u, u + sz, u + sz + sx, u + sz + sx + sx, u + sz + sx + sz, u + sz + sx + sz + sx);
    let (p, q, r) = (v, v + sz, v + sz + sy);
    // (vertex indices, u1, v1, u2, v2) as in vanilla's Cuboid constructor.
    let faces: [([usize; 4], f32, f32, f32, f32); 6] = [
        ([5, 4, 0, 1], k, p, l, q),
        ([2, 3, 7, 6], l, q, m, p),
        ([0, 4, 7, 3], j, q, k, r),
        ([1, 0, 3, 2], k, q, l, r),
        ([5, 1, 2, 6], l, q, n, r),
        ([4, 5, 6, 7], n, q, o, r),
    ];
    let to_world = |vi: usize| -> [f32; 3] {
        let v = verts[vi];
        let p = xf.apply([v[0] / 16.0, v[1] / 16.0, v[2] / 16.0]);
        view_to_world(p, xy_scale, cam_pos, cam_right, cam_up, cam_fwd)
    };
    for (idx, u1, v1, u2, v2) in faces {
        let base = out.vertices.len() as u32;
        let wpos = [to_world(idx[0]), to_world(idx[1]), to_world(idx[2]), to_world(idx[3])];
        // World-space normal from the transformed quad edges (for directional shading).
        let e1 = [wpos[1][0] - wpos[0][0], wpos[1][1] - wpos[0][1], wpos[1][2] - wpos[0][2]];
        let e2 = [wpos[2][0] - wpos[0][0], wpos[2][1] - wpos[0][1], wpos[2][2] - wpos[0][2]];
        let normal = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let shade = shade_from_normal(normal);
        // Vanilla Quad UV assignment: vertex 0 = (u2, v1), 1 = (u1, v1), 2 = (u1, v2), 3 = (u2, v2).
        let uvs = [(u2 / tex_w, v1 / tex_h), (u1 / tex_w, v1 / tex_h), (u1 / tex_w, v2 / tex_h), (u2 / tex_w, v2 / tex_h)];
        for i in 0..4 {
            out.vertices.push(PlayerVertex {
                pos: wpos[i],
                uv: [uvs[i].0, uvs[i].1],
                light: [shade_byte(shade), light.sky.saturating_mul(17), light.block.saturating_mul(17), (light.flash.clamp(0.0, 1.0) * 255.0) as u8],
            });
        }
        out.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Builds the vanilla first-person empty right arm (`HeldItemRenderer.renderArmHoldingItem` +
/// `PlayerEntityRenderer.renderRightArm`) in world space. Returns an empty mesh when the main hand
/// holds an item (vanilla only draws the arm for an empty hand).
pub fn build_hand_mesh(
    hand: &HandRender,
    cam_pos: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    cam_fwd: [f32; 3],
) -> PlayerMesh {
    let mut out = PlayerMesh { vertices: Vec::with_capacity(4 * 6 * 4), indices: Vec::with_capacity(4 * 6 * 6) };
    if !hand.arm_main {
        return out;
    }
    let light = Light { sky: hand.light_sky.min(15), block: hand.light_block.min(15), flash: 0.0 };
    let xy_scale = if hand.fov_scale > 0.01 { hand.fov_scale } else { 1.0 };
    // Right arm ModelPart pivot (-5, 2, 0) px (wide-arm Steve model).
    let xf = first_person_arm_xf(hand).translate(-5.0 / 16.0, 2.0 / 16.0, 0.0);
    // Arm: cuboid (-3,-2,-2, 4,12,4) at UV (40,16); sleeve: same box dilated by 0.25 at (40,32).
    emit_view_cuboid(
        &mut out, &xf, -3.0, -2.0, -2.0, 4.0, 12.0, 4.0, 0.0, 40.0, 16.0, 64.0, 64.0, light,
        xy_scale, cam_pos, cam_right, cam_up, cam_fwd,
    );
    emit_view_cuboid(
        &mut out, &xf, -3.0, -2.0, -2.0, 4.0, 12.0, 4.0, 0.25, 40.0, 32.0, 64.0, 64.0, light,
        xy_scale, cam_pos, cam_right, cam_up, cam_fwd,
    );
    out
}

/// Renderer-level setup transform (the subclass part of `EntityRenderer.setupTransforms`,
/// after the body yaw) in RustCraft's model-pixel space (Y up, X flipped, feet at the origin):
/// a 3x3 rotation `m` and translation `t`. Built by chaining `translate` / `rot_*` in the same
/// order as vanilla's `MatrixStack` calls; translations are given in blocks (16 px).
#[derive(Clone, Copy, Debug)]
pub struct SetupXf {
    pub m: [[f32; 3]; 3],
    pub t: [f32; 3],
}

impl SetupXf {
    pub fn identity() -> Self {
        Self { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] }
    }
    /// Post-multiplies a translation (blocks -> model pixels).
    pub fn translate(mut self, x: f32, y: f32, z: f32) -> Self {
        let d = [x * 16.0, y * 16.0, z * 16.0];
        let md = [
            self.m[0][0] * d[0] + self.m[0][1] * d[1] + self.m[0][2] * d[2],
            self.m[1][0] * d[0] + self.m[1][1] * d[1] + self.m[1][2] * d[2],
            self.m[2][0] * d[0] + self.m[2][1] * d[1] + self.m[2][2] * d[2],
        ];
        for i in 0..3 {
            self.t[i] += md[i];
        }
        self
    }
    fn post(mut self, r: [[f32; 3]; 3]) -> Self {
        let mut o = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                o[i][j] = self.m[i][0] * r[0][j] + self.m[i][1] * r[1][j] + self.m[i][2] * r[2][j];
            }
        }
        self.m = o;
        self
    }
    /// Rotation about +X in degrees (`RotationAxis.POSITIVE_X.rotationDegrees`).
    pub fn rot_x(self, deg: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        self.post([[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]])
    }
    pub fn rot_y(self, deg: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        self.post([[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]])
    }
    pub fn rot_z(self, deg: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        self.post([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]])
    }
    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * v[0] + self.m[0][1] * v[1] + self.m[0][2] * v[2] + self.t[0],
            self.m[1][0] * v[0] + self.m[1][1] * v[1] + self.m[1][2] * v[2] + self.t[1],
            self.m[2][0] * v[0] + self.m[2][1] * v[1] + self.m[2][2] * v[2] + self.t[2],
        ]
    }
}

/// Entity model-pixel space (RustCraft Y-up, feet at y=24.016 px) -> world space, matching the
/// vanilla living-entity transform: setup transform, per-axis scale, flip, yaw rotation
/// `180 - yaw`, and the optional death roll. `y_offset` is a world-space vertical offset
/// (vehicles sit 0.375 blocks up).
#[allow(clippy::too_many_arguments)]
fn mob_map_ext(
    base: [f32; 3],
    yaw_deg: f32,
    scale: f32,
    death: f32,
    y_offset: f32,
    ground_zero: bool,
    pre_scale: [f32; 3],
    setup: Option<SetupXf>,
) -> impl Fn([f32; 3]) -> [f32; 3] {
    let rot_y_world = std::f32::consts::PI - yaw_deg.to_radians();
    let (s, c) = rot_y_world.sin_cos();
    let roll = death.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2 * 0.95;
    move |q: [f32; 3]| -> [f32; 3] {
        let q = if let Some(xf) = setup { xf.apply(q) } else { q };
        let qy = if ground_zero { q[1] - crate::render::vmodel::GROUND_Y } else { q[1] };
        let mut pb = [
            q[0] * pre_scale[0] * scale / 16.0,
            qy * pre_scale[1] * scale / 16.0,
            q[2] * pre_scale[2] * scale / 16.0,
        ];
        if roll != 0.0 {
            pb = rot_z(pb, [0.0, 0.0, 0.0], roll);
        }
        let (x, z) = (pb[0], pb[2]);
        [
            x * c + z * s + base[0],
            pb[1] + base[1] + y_offset,
            -x * s + z * c + base[2],
        ]
    }
}

/// Effective uniform model scale for a mob: vanilla renderer scale × entity scale (baby 0.5,
/// slime size, ...). The model-space geometry itself is identical to vanilla's.
fn mob_baby(layer: &str, m: &crate::render::MobRender) -> Option<crate::render::vmodel::BabyXf> {
    if m.body_scale > 0.99 {
        return None;
    }
    let base = layer.split('#').next().unwrap_or(layer);
    crate::render::poses::baby_spec(base)
}

fn mob_scale(def: &crate::render::entities::MobDef, m: &crate::render::MobRender, layer: &str) -> f32 {
    let mut s = def.scale;
    // Model families with a vanilla AnimalModel child transform do their own baby scaling;
    // everything else uses the entity's baby scale factor (0.5) uniformly.
    if mob_baby(layer, m).is_none() {
        s *= m.body_scale.clamp(0.1, 4.0);
    }
    if matches!(layer, "slime#main" | "magma_cube#main") {
        s *= m.size.max(1.0);
    }
    s
}

/// Vanilla `LivingEntityRenderer.getHandSwingProgress` equivalent (arm swing progress 0..1).
fn wrap_head_rel(m: &crate::render::MobRender) -> f32 {
    let mut head_rel = m.head_yaw - m.yaw;
    while head_rel > 180.0 {
        head_rel -= 360.0;
    }
    while head_rel < -180.0 {
        head_rel += 360.0;
    }
    head_rel
}

/// `PandaEntityRenderer.setupTransforms` (playing somersault, sitting, lying on back).
fn panda_setup(m: &crate::render::MobRender) -> SetupXf {
    let a = &m.anim;
    let mut xf = SetupXf::identity();
    let pf = a.panda_playing.max(0.0);
    if pf > 0.0 {
        let j = pf.floor() as i32;
        let k = j + 1;
        let frac = pf - j as f32;
        let baby = m.body_scale < 0.99;
        let mm = if baby { 0.3 } else { 0.8 };
        let angle = |f: f32, g: f32, kk: i32, lim: f32| -> f32 { if kk < lim as i32 { f + (g - f) * frac } else { f } };
        if j < 8 {
            let n = 90.0 * j as f32 / 7.0;
            let o = 90.0 * k as f32 / 7.0;
            let p = angle(n, o, k, 8.0);
            xf = xf.translate(0.0, (mm + 0.2) * (p / 90.0), 0.0).rot_x(-p);
        } else if j < 16 {
            let n = (j as f32 - 8.0) / 7.0;
            let o = 90.0 + 90.0 * n;
            let q = 90.0 + 90.0 * (k as f32 - 8.0) / 7.0;
            let p = angle(o, q, k, 16.0);
            xf = xf.translate(0.0, mm + 0.2 + (mm - 0.2) * (p - 90.0) / 90.0, 0.0).rot_x(-p);
        } else if j < 24 {
            let n = (j as f32 - 16.0) / 7.0;
            let o = 180.0 + 90.0 * n;
            let q = 180.0 + 90.0 * (k as f32 - 16.0) / 7.0;
            let p = angle(o, q, k, 24.0);
            xf = xf.translate(0.0, mm + mm * (270.0 - p) / 90.0, 0.0).rot_x(-p);
        } else if j < 32 {
            let n = (j as f32 - 24.0) / 7.0;
            let o = 270.0 + 90.0 * n;
            let q = 270.0 + 90.0 * (k as f32 - 24.0) / 7.0;
            let p = angle(o, q, k, 32.0);
            xf = xf.translate(0.0, mm * ((360.0 - p) / 90.0), 0.0).rot_x(-p);
        }
    }
    let r = a.panda_sit.clamp(0.0, 1.0);
    if r > 0.0 {
        xf = xf.translate(0.0, 0.8 * r, 0.0).rot_x(m.pitch + 90.0 * r).translate(0.0, -r, 0.0);
        if a.panda_scared {
            let ang_deg = (m.age * 20.0 * 1.25).cos() * std::f32::consts::PI * 0.05;
            xf = xf.rot_y(ang_deg);
            if m.body_scale < 0.99 {
                xf = xf.translate(0.0, 0.8, 0.55);
            }
        }
    }
    let l = a.panda_lie.clamp(0.0, 1.0);
    if l > 0.0 {
        let lift = if m.body_scale < 0.99 { 0.5 } else { 1.3 };
        xf = xf.translate(0.0, lift * l, 0.0).rot_x(m.pitch + 180.0 * l);
    }
    xf
}

/// `ShulkerEntityRenderer.setupTransforms`: rotate the model so its base sits against the
/// attached block face (direction ids: 0 down, 1 up, 2 north, 3 south, 4 west, 5 east).
fn shulker_setup(face: u8) -> SetupXf {
    // Room for the attached face is the opposite direction: rotate its quaternion about (0,0.5,0).
    let xf = SetupXf::identity().translate(0.0, 0.5, 0.0);
    let xf = match face {
        0 => xf,                   // attached to floor (facing down): default orientation
        1 => xf.rot_x(180.0),      // attached to ceiling: upside down
        2 => xf.rot_x(90.0),       // attached to north wall
        3 => xf.rot_x(-90.0),      // attached to south wall
        4 => xf.rot_z(-90.0),      // attached to west wall
        5 => xf.rot_z(90.0),       // attached to east wall
        _ => xf,
    };
    xf.translate(0.0, -0.5, 0.0)
}

use crate::render::entities::{
    collar_skin_id, EXTRA_BREEZE_EYES, EXTRA_CREEPER_ARMOR, EXTRA_DRAGON_EYES, EXTRA_HORSE_ARMOR_BASE, EXTRA_IRON_CRACK_BASE,
    EXTRA_LLAMA_DECOR_BASE, EXTRA_PIG_SADDLE, EXTRA_SNOW_PUMPKIN, EXTRA_STRIDER_SADDLE, EXTRA_TRADER_LLAMA_DECOR,
    EXTRA_WITHER_ARMOR, EXTRA_WOLF_ARMOR,
};

/// Appends a vanilla feature-layer mesh (collar, saddle, armor overlay, ...) posed identically
/// to the base model.
#[allow(clippy::too_many_arguments)]
fn push_feature_layer(
    out: &mut LayeredMesh,
    def: &crate::render::entities::MobDef,
    m: &crate::render::MobRender,
    pose_layer: &str,
    model_layer: &str,
    skin: u128,
    baby: Option<&crate::render::vmodel::BabyXf>,
    map: &dyn Fn([f32; 3]) -> [f32; 3],
) {
    let Some(model) = crate::render::vmodel::model(model_layer) else {
        return;
    };
    let mut pose = crate::render::vmodel::VPose::new(model);
    crate::render::poses::pose_mob(pose_layer, def, &mut pose, m, wrap_head_rel(m));
    let mut mesh = PlayerMesh::new();
    crate::render::vmodel::emit_into_baby(&mut mesh, &pose, baby, m.light_sky, m.light_block, m.hurt, map);
    if !mesh.indices.is_empty() {
        out.armor.push((skin, mesh));
    }
}

/// Builds a mob mesh from its exact vanilla model layer (geometry + texture mapping), applying
/// the pose/animation rules in `poses::pose_mob` and the vanilla renderer transforms/features.
pub fn build_mob_mesh(m: &crate::render::MobRender) -> LayeredMesh {
    let Some(def) = crate::render::entities::MOB_DEFS.get(m.kind as usize) else {
        return LayeredMesh::default();
    };
    let layer = crate::render::poses::mob_layer(def, m);
    let Some(model) = crate::render::vmodel::model(layer) else {
        return LayeredMesh::default();
    };
    let base = layer.split('#').next().unwrap_or(layer);
    if base == "ender_dragon" {
        let mut out = LayeredMesh::default();
        build_dragon_mesh(&mut out, m);
        return out;
    }
    let mut pose = crate::render::vmodel::VPose::new(model);
    let head_rel = wrap_head_rel(m);
    crate::render::poses::pose_mob(layer, def, &mut pose, m, head_rel);
    let scale = mob_scale(def, m, layer);
    let baby = mob_baby(layer, m);
    let mut pre_scale = [1.0f32; 3];
    let mut setup: Option<SetupXf> = None;
    let age_ticks = m.age * 20.0;
    match base {
        "creeper" => {
            // CreeperEntityRenderer.scale: fuse swell.
            let g = m.anim.fuse;
            let h = 1.0 + (g * 100.0).sin() * g * 0.01;
            let mut gc = g.clamp(0.0, 1.0);
            gc *= gc;
            gc *= gc;
            let i = (1.0 + gc * 0.4) * h;
            let j = (1.0 + gc * 0.1) / h;
            pre_scale = [i, j, i];
        }
        "cat" => {
            let sl = m.anim.cat_sleep.clamp(0.0, 1.0);
            if sl > 0.0 {
                setup = Some(SetupXf::identity().translate(0.4 * sl, 0.15 * sl, 0.1 * sl).rot_z(90.0 * sl));
            }
        }
        "panda" => {
            setup = Some(panda_setup(m));
        }
        "squid" | "glow_squid" => {
            setup = Some(
                SetupXf::identity()
                    .translate(0.0, 0.5, 0.0)
                    .rot_x(m.anim.squid_tilt)
                    .rot_y(m.anim.squid_roll)
                    .translate(0.0, -1.2, 0.0),
            );
        }
        "shulker" => {
            if m.anim.shulker_face <= 5 {
                setup = Some(shulker_setup(m.anim.shulker_face));
            }
        }
        "tropical_fish_small" | "tropical_fish_large" => {
            // TropicalFishEntityRenderer.setupTransforms: swim yaw wiggle + flopping out of water.
            let mut xf = SetupXf::identity().rot_y(4.3 * (0.6 * age_ticks).sin());
            if !m.anim.in_water {
                xf = xf.translate(0.2, 0.1, 0.0).rot_z(90.0);
            }
            setup = Some(xf);
        }
        "pufferfish_small" | "pufferfish_medium" | "pufferfish_big" => {
            // PufferfishEntityRenderer.setupTransforms: vertical bob.
            setup = Some(SetupXf::identity().translate(0.0, (age_ticks * 0.05).cos() * 0.08, 0.0));
        }
        "salmon" => {
            // SalmonEntityRenderer.setupTransforms.
            let (j, k) = if m.anim.in_water { (1.0f32, 1.0f32) } else { (1.3, 1.7) };
            let l = j * 4.3 * (k * 0.6 * age_ticks).sin();
            let mut xf = SetupXf::identity().rot_y(l).translate(0.0, 0.0, -0.4);
            if !m.anim.in_water {
                xf = xf.translate(0.2, 0.1, 0.0);
            }
            setup = Some(xf);
        }
        "iron_golem" => {
            // IronGolemEntityRenderer.setupTransforms: walk sway.
            if m.walk_amp >= 0.01 {
                let k = m.walk_phase + 6.0;
                let l = ((k % 13.0 - 6.5).abs() - 3.25) / 3.25;
                setup = Some(SetupXf::identity().rot_z(6.5 * l));
            }
        }
        "armor_stand" => {
            // ArmorStandRenderer.setupTransforms: hit shake.
            let j = m.anim.stand_hit;
            if j < 5.0 {
                setup = Some(SetupXf::identity().rot_y((j / 1.5 * std::f32::consts::PI).sin() * 3.0));
            }
        }
        "wither" => {
            // WitherEntityRenderer.scale: grows out of the spawn invulnerability.
            let i = m.anim.wither_invul;
            if i > 0 {
                let g = 2.0 - (i as f32) / 220.0 * 0.5;
                let mul = g / 2.0;
                pre_scale = [mul, mul, mul];
            }
        }
        _ => {}
    }
    // Boat paddles (BoatEntityModel.setPaddleAngle).
    if pose.idx("left_paddle").is_some() {
        apply_boat_paddles(&mut pose, m);
    }
    let map = mob_map_ext(
        m.pos,
        m.yaw + def.yaw_off,
        scale,
        m.death,
        def.y_offset,
        def.flags & crate::render::entities::FLAG_GROUND_ZERO != 0,
        pre_scale,
        setup,
    );
    let mut out = LayeredMesh::default();
    let baby_ref = baby.as_ref();
    crate::render::vmodel::emit_into_baby(&mut out.base, &pose, baby_ref, m.light_sky, m.light_block, m.hurt, &map);
    // Vanilla armor layers for biped-like mobs: each worn piece renders its slot's parts on the
    // outer (helmet/chest/boots, layer_1) or inner (leggings, layer_2) armor model.
    if !def.armor_prefix.is_empty() {
        let slots: [(Option<u8>, u8, &str, &str); 4] = [
            (m.equip.head, 0, "outer", "head"),
            (m.equip.chest, 0, "outer", "chest"),
            (m.equip.legs, 1, "inner", "legs"),
            (m.equip.feet, 0, "outer", "feet"),
        ];
        for (mat, layer0, kind, slot) in slots {
            let Some(mat) = mat else { continue };
            let key = format!("{}#{}_armor", def.armor_prefix, kind);
            let Some(amodel) = crate::render::vmodel::model(&key) else { continue };
            let mut apose = crate::render::vmodel::VPose::new(amodel);
            crate::render::poses::pose_mob(layer, def, &mut apose, m, head_rel);
            for i in 0..amodel.parts.len() {
                let name = amodel.parts[i].name.as_str();
                let show = match slot {
                    "head" => name == "head" || name == "hat",
                    "chest" => name == "body" || name == "right_arm" || name == "left_arm",
                    "legs" => name == "body" || name == "right_leg" || name == "left_leg",
                    _ => name == "right_leg" || name == "left_leg",
                };
                apose.vis[i] = show || i == amodel.root;
            }
            let mut mesh = PlayerMesh::new();
            crate::render::vmodel::emit_into_baby(&mut mesh, &apose, baby_ref, m.light_sky, m.light_block, m.hurt, &map);
            if !mesh.indices.is_empty() {
                out.armor.push((crate::render::entities::armor_skin_id_v(mat, layer0), mesh));
            }
        }
    }
    // Vanilla feature layers (collars, charged-creepers, saddles, horse armor, llama carpets…).
    match base {
        "creeper" if m.anim.charged => {
            push_feature_layer(&mut out, def, m, layer, "creeper#armor", EXTRA_CREEPER_ARMOR, baby_ref, &map);
            // Energy swirl scroll (tiled 2x2 texture; UVs halved + shifted).
            let f = age_ticks;
            let off = (f * 0.01) % 1.0;
            if let Some((_, mesh)) = out.armor.last_mut() {
                scroll_uv(mesh, off, off);
            }
        }
        "breeze" => {
            // Emissive eyes layer (breeze_eyes.png), rendered from the eyes part only.
            if let Some(eyes) = build_eyes_layer(layer, def, m, head_rel, &["root", "body", "head", "eyes"], &map) {
                out.armor.push((EXTRA_BREEZE_EYES, eyes));
            }
        }
        "iron_golem" => {
            if m.anim.golem_crack > 0 {
                let kind = EXTRA_IRON_CRACK_BASE + (m.anim.golem_crack.clamp(1, 3) - 1) as u128;
                push_feature_layer(&mut out, def, m, layer, layer, kind, baby_ref, &map);
            }
        }
        "snow_golem" => {
            if m.anim.snow_pumpkin {
                emit_pumpkin_layer(&mut out, &pose, m, &map);
            }
        }
        "wolf" => {
            if m.anim.wolf_armor {
                push_feature_layer(&mut out, def, m, layer, "wolf_armor#main", EXTRA_WOLF_ARMOR, baby_ref, &map);
            }
            if m.anim.wolf_collar < 16 {
                push_feature_layer(&mut out, def, m, layer, "wolf#main", collar_skin_id(false, m.anim.wolf_collar), baby_ref, &map);
            }
        }
        "cat" if m.anim.cat_collar < 16 => {
            push_feature_layer(&mut out, def, m, "cat#collar", "cat#collar", collar_skin_id(true, m.anim.cat_collar), baby_ref, &map);
        }
        "pig" if m.anim.saddled => {
            push_feature_layer(&mut out, def, m, layer, "pig#saddle", EXTRA_PIG_SADDLE, baby_ref, &map);
        }
        "strider" if m.anim.saddled => {
            push_feature_layer(&mut out, def, m, layer, "strider#saddle", EXTRA_STRIDER_SADDLE, baby_ref, &map);
        }
        "wither" if m.anim.wither_overlay => {
            push_feature_layer(&mut out, def, m, layer, "wither#armor", EXTRA_WITHER_ARMOR, baby_ref, &map);
            let f = age_ticks;
            let ox = ((f * 0.02).cos() * 3.0) % 1.0;
            let oy = (f * 0.01) % 1.0;
            if let Some((_, mesh)) = out.armor.last_mut() {
                scroll_uv(mesh, ox, oy);
            }
        }
        "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" if m.anim.horse_armor > 0 => {
            let kind = EXTRA_HORSE_ARMOR_BASE + (m.anim.horse_armor.clamp(1, 4) - 1) as u128;
            push_feature_layer(&mut out, def, m, layer, "horse_armor#main", kind, baby_ref, &map);
        }
        "llama" | "trader_llama" => {
            if m.anim.llama_decor < 16 {
                let kind = EXTRA_LLAMA_DECOR_BASE + m.anim.llama_decor as u128;
                push_feature_layer(&mut out, def, m, layer, "llama#decor", kind, baby_ref, &map);
            } else if m.anim.llama_decor == 16 {
                push_feature_layer(&mut out, def, m, layer, "llama#decor", EXTRA_TRADER_LLAMA_DECOR, baby_ref, &map);
            }
        }
        _ => {}
    }
    out
}

fn clamped_lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Shifts UVs for energy-swirl layers (textures are uploaded 2x2 tiled, UVs are scaled by 0.5).
fn scroll_uv(mesh: &mut PlayerMesh, ox: f32, oy: f32) {
    for v in mesh.vertices.iter_mut() {
        v.uv = [(v.uv[0] + ox) * 0.5, (v.uv[1] + oy) * 0.5];
    }
}

/// BoatEntityModel.setPaddleAngle for both paddles (phases are already continuous radians).
fn apply_boat_paddles(pose: &mut crate::render::vmodel::VPose, m: &crate::render::MobRender) {
    const PI: f32 = std::f32::consts::PI;
    for (sigma, name) in [(0usize, "left_paddle"), (1usize, "right_paddle")] {
        let Some(i) = pose.idx(name) else { continue };
        let f = m.anim.boat_paddle_phase[sigma];
        let pitch = clamped_lerp(-PI / 3.0, -PI / 12.0, ((-f).sin() + 1.0) / 2.0);
        let mut yaw = clamped_lerp(-PI / 4.0, PI / 4.0, ((-f + 1.0).sin() + 1.0) / 2.0);
        if sigma == 1 {
            yaw = PI - yaw;
        }
        pose.rot[i][0] = pitch;
        pose.rot[i][1] = yaw;
    }
}

/// Builds an emissive feature layer: the same model/pose with only the listed parts visible.
fn build_eyes_layer(
    layer: &str,
    def: &crate::render::entities::MobDef,
    m: &crate::render::MobRender,
    head_rel: f32,
    keep: &[&str],
    map: &dyn Fn([f32; 3]) -> [f32; 3],
) -> Option<PlayerMesh> {
    let model = crate::render::vmodel::model(layer)?;
    let mut pose = crate::render::vmodel::VPose::new(model);
    crate::render::poses::pose_mob(layer, def, &mut pose, m, head_rel);
    for i in 0..model.parts.len() {
        pose.vis[i] = keep.contains(&model.parts[i].name.as_str());
        pose.hidden[i] = false;
    }
    let mut mesh = PlayerMesh::new();
    crate::render::vmodel::emit_into_baby(&mut mesh, &pose, None, m.light_sky, m.light_block, m.hurt, map);
    if mesh.indices.is_empty() { None } else { Some(mesh) }
}

/// SnowGolemPumpkinFeatureRenderer: a 0.625-scaled carved-pumpkin block attached to the head
/// (composited 48x16 texture: front | side | top).
fn emit_pumpkin_layer(
    out: &mut LayeredMesh,
    pose: &crate::render::vmodel::VPose,
    m: &crate::render::MobRender,
    map: &dyn Fn([f32; 3]) -> [f32; 3],
) {
    let Some(head) = pose.idx("head") else { return };
    let hr = pose.rot[head];
    let off = pose.off[head];
    let pv = pose.model.parts[head].pivot;
    let center = [pv[0] + off[0], pv[1] + off[1], pv[2] + off[2]];
    let rm = rot_matrix(hr[0], hr[1], hr[2]);
    let y0 = -10.5f32;
    let y1 = -0.5f32;
    let e = 5.0f32;
    // (tile index, 4 corners in head-local px, face normal)
    let faces: [(f32, [[f32; 3]; 4], [f32; 3]); 6] = [
        // front (-Z): carved face
        (0.0, [[-e, y0, -e], [e, y0, -e], [e, y1, -e], [-e, y1, -e]], [0.0, 0.0, -1.0]),
        // back (+Z): side
        (1.0, [[e, y0, e], [-e, y0, e], [-e, y1, e], [e, y1, e]], [0.0, 0.0, 1.0]),
        // right (+X): side
        (1.0, [[e, y0, -e], [e, y0, e], [e, y1, e], [e, y1, -e]], [1.0, 0.0, 0.0]),
        // left (-X): side
        (1.0, [[-e, y0, e], [-e, y0, -e], [-e, y1, -e], [-e, y1, e]], [-1.0, 0.0, 0.0]),
        // top (-Y): top
        (2.0, [[-e, y0, e], [e, y0, e], [e, y0, -e], [-e, y0, -e]], [0.0, -1.0, 0.0]),
        // bottom (+Y): top
        (2.0, [[-e, y1, -e], [e, y1, -e], [e, y1, e], [-e, y1, e]], [0.0, 1.0, 0.0]),
    ];
    let uvs = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut mesh = PlayerMesh::new();
    for (tile, corners, nrm) in faces {
        let nw = mat_vec(&rm, nrm);
        let (nx, ny, nz) = (-nw[0], -nw[1], nw[2]);
        let shade: f32 = if ny > 0.5 {
            1.0
        } else if ny < -0.5 {
            0.56
        } else if nx.abs() >= nz.abs() {
            0.80
        } else if nz < 0.0 {
            0.94
        } else {
            0.84
        };
        let base = mesh.vertices.len() as u32;
        for k in 0..4 {
            let loc = corners[k];
            let r = mat_vec(&rm, loc);
            let q3 = [-r[0] - center[0], crate::render::vmodel::GROUND_Y - (r[1] + center[1]), r[2] + center[2]];
            mesh.vertices.push(PlayerVertex {
                pos: map(q3),
                uv: [(tile + uvs[k][0]) / 3.0, uvs[k][1]],
                light: [
                    (shade.clamp(0.0, 1.0) * 255.0) as u8,
                    m.light_sky.min(15) * 17,
                    m.light_block.min(15) * 17,
                    (m.hurt.clamp(0.0, 1.0) * 255.0) as u8,
                ],
            });
        }
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    if !mesh.indices.is_empty() {
        out.armor.push((EXTRA_SNOW_PUMPKIN, mesh));
    }
}

/// Ender Dragon custom renderer (EnderDragonEntityRenderer + DragonEntityModel): outer body
/// transform, repeated neck/tail segment chain, head, wings and limbs, plus the emissive eye
/// overlay layer.
fn build_dragon_mesh(out: &mut LayeredMesh, m: &crate::render::MobRender) {
    let Some(model) = crate::render::vmodel::model("ender_dragon#main") else { return };
    let dp = crate::render::poses::dragon_pose(m);
    let (sh, ch) = dp.root_yaw.to_radians().sin_cos();
    let (sx, cx) = dp.root_pitch_deg.to_radians().sin_cos();
    let (sb, cb) = (dp.bob_g * 2.0).to_radians().sin_cos();
    let (sr, cr) = dp.body_roll.sin_cos();
    let gb = dp.bob_g;
    let gy = crate::render::vmodel::GROUND_Y;
    let base = m.pos;
    // Full vanilla transform chain, applied in Y-up model-space pixels:
    //   Ry(-h) * Rx(j*10) * T(0,0,1) * S(-1,-1,1) * T(0,-1.501,0)
    //   * T(0,g-2,-3) * Rx(g*2) [* T(0,1,0) * Rz(-l*1.5) * T(0,-1,0) for body/wings/legs]
    // * scale(-1,-1,1) * translate(0,-1.501,0). Our q3 coordinates are the flipped model
    // space, so the model-space transforms are applied to the recovered Y-up point.
    let finish = move |v: [f32; 3]| -> [f32; 3] {
        // T(0, g-2, -3) * Rx(g*2) in pixels.
        let x0 = v[0];
        let y0 = v[1] * cb - v[2] * sb;
        let z0 = v[1] * sb + v[2] * cb;
        let p = [x0, y0 + (gb - 2.0) * 16.0, z0 - 48.0];
        // T(0,0,1) * S(-1,-1,1) * T(0,-1.501,0)
        let ax = -p[0];
        let ay = gy - p[1];
        let az = p[2] + 16.0;
        // Rx(j * 10 degrees)
        let y2 = ay * cx - az * sx;
        let z2 = ay * sx + az * cx;
        // Ry(-h)
        let x3 = ax * ch - z2 * sh;
        let z3 = ax * sh + z2 * ch;
        [base[0] + x3 / 16.0, base[1] + y2 / 16.0, base[2] + z3 / 16.0]
    };
    // emit_part hands us q3 = (-vx, GROUND_Y - vy, vz); recover the Y-up model point v.
    let map_plain = move |q: [f32; 3]| finish([-q[0], gy - q[1], q[2]]);
    let map_body = move |q: [f32; 3]| {
        let v = [-q[0], gy - q[1], q[2]];
        // T(0,1,0) * Rz(-l*1.5) * T(0,-1,0) around the body pivot, in model pixels.
        let y = v[1] - 16.0;
        let xr = v[0] * cr - y * sr;
        let yr = v[0] * sr + y * cr;
        finish([xr, yr + 16.0, v[2]])
    };
    let emit_dragon = |dst: &mut PlayerMesh| {
        let mut pose = crate::render::vmodel::VPose::new(model);
        let sky = m.light_sky;
        let blk = m.light_block;
        let flash = m.hurt;
        let set_part = |pose: &mut crate::render::vmodel::VPose, name: &str, rot: [f32; 3]| {
            if let Some(i) = pose.idx(name) {
                pose.rot[i] = rot;
            }
        };
        set_part(&mut pose, "head/jaw", [dp.jaw_pitch, 0.0, 0.0]);
        set_part(&mut pose, "left_wing", [dp.wing_pitch, -dp.wing_yaw, dp.wing_roll]);
        set_part(&mut pose, "left_wing/left_wing_tip", [0.0, 0.0, dp.wing_tip_roll]);
        set_part(&mut pose, "right_wing", [dp.wing_pitch, dp.wing_yaw, -dp.wing_roll]);
        set_part(&mut pose, "right_wing/right_wing_tip", [0.0, 0.0, -dp.wing_tip_roll]);
        for side in ["left", "right"] {
            set_part(&mut pose, &format!("{side}_front_leg"), dp.front_leg);
            set_part(&mut pose, &format!("{side}_front_leg/{side}_front_leg_tip"), dp.front_tip);
            set_part(&mut pose, &format!("{side}_front_leg/{side}_front_leg_tip/{side}_front_foot"), dp.front_foot);
            set_part(&mut pose, &format!("{side}_hind_leg"), dp.hind_leg);
            set_part(&mut pose, &format!("{side}_hind_leg/{side}_hind_leg_tip"), dp.hind_tip);
            set_part(&mut pose, &format!("{side}_hind_leg/{side}_hind_leg_tip/{side}_hind_foot"), dp.hind_foot);
        }
        for name in ["body", "left_wing", "right_wing", "left_front_leg", "right_front_leg", "left_hind_leg", "right_hind_leg"] {
            if let Some(i) = pose.idx(name) {
                crate::render::vmodel::emit_subtree(dst, &pose, i, sky, blk, flash, &map_body);
            }
        }
        let neck = pose.idx("neck");
        let head = pose.idx("head");
        if let Some(ni) = neck {
            for (rot, piv) in dp.neck.iter() {
                pose.rot[ni] = *rot;
                let rest = pose.model.parts[ni].pivot;
                pose.off[ni] = [piv[0] - rest[0], piv[1] - rest[1], piv[2] - rest[2]];
                crate::render::vmodel::emit_subtree(dst, &pose, ni, sky, blk, flash, &map_plain);
            }
        }
        if let Some(hi) = head {
            pose.rot[hi] = dp.head.0;
            let rest = pose.model.parts[hi].pivot;
            pose.off[hi] = [dp.head.1[0] - rest[0], dp.head.1[1] - rest[1], dp.head.1[2] - rest[2]];
            crate::render::vmodel::emit_subtree(dst, &pose, hi, sky, blk, flash, &map_plain);
        }
        if let Some(ni) = neck {
            for (rot, piv) in dp.tail.iter() {
                pose.rot[ni] = *rot;
                let rest = pose.model.parts[ni].pivot;
                pose.off[ni] = [piv[0] - rest[0], piv[1] - rest[1], piv[2] - rest[2]];
                crate::render::vmodel::emit_subtree(dst, &pose, ni, sky, blk, flash, &map_plain);
            }
        }
    };
    emit_dragon(&mut out.base);
    let mut eyes = PlayerMesh::new();
    emit_dragon(&mut eyes);
    if !eyes.indices.is_empty() {
        out.armor.push((EXTRA_DRAGON_EYES, eyes));
    }
}

/// Builds the overlay texture layer for mobs that have one (sheep wool: the vanilla `sheep#fur`
/// model layer posed identically to the base model; breeze wind shell). Empty when the mob has
/// no overlay.
pub fn build_mob_overlay_mesh(m: &crate::render::MobRender) -> PlayerMesh {
    let Some(def) = crate::render::entities::MOB_DEFS.get(m.kind as usize) else {
        return PlayerMesh::new();
    };
    if def.overlay_layer.is_empty() || def.overlay_texture.is_empty() {
        return PlayerMesh::new();
    }
    let Some(model) = crate::render::vmodel::model(def.overlay_layer) else {
        return PlayerMesh::new();
    };
    let mut pose = crate::render::vmodel::VPose::new(model);
    let mut head_rel = m.head_yaw - m.yaw;
    while head_rel > 180.0 {
        head_rel -= 360.0;
    }
    while head_rel < -180.0 {
        head_rel += 360.0;
    }
    // Overlay layers are keyed on the base layer id (`sheep#fur` -> "sheep").
    crate::render::poses::pose_mob(def.overlay_layer, def, &mut pose, m, head_rel);
    let base_layer = def.layer.split('#').next().unwrap_or(def.layer);
    let baby = mob_baby(base_layer, m);
    let scale = mob_scale(def, m, base_layer);
    let map = mob_map_ext(
        m.pos,
        m.yaw + def.yaw_off,
        scale,
        m.death,
        def.y_offset,
        def.flags & crate::render::entities::FLAG_GROUND_ZERO != 0,
        [1.0; 3],
        None,
    );
    let mut out = PlayerMesh::new();
    crate::render::vmodel::emit_into_baby(&mut out, &pose, baby.as_ref(), m.light_sky, m.light_block, m.hurt, &map);
    out
}

/// Builds the first-person held-item geometry for both hands (vanilla
/// `HeldItemRenderer.renderFirstPersonItem`): block items as the block model cube textured from
/// the block atlas, other items as flat item-model quads textured from the dynamic item atlas.
/// Output vertices are in world space.
pub fn build_first_person_item_mesh(
    assets: &Assets,
    registry: &Registry,
    hand: &HandRender,
    cam_pos: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    cam_fwd: [f32; 3],
) -> Option<HandBlockMesh> {
    let mut out = HandBlockMesh::default();
    let sky = hand.light_sky.min(15) as u32;
    let light_block = hand.light_block.min(15) as u32;
    let xy_scale = if hand.fov_scale > 0.01 { hand.fov_scale } else { 1.0 };
    for (main, item) in [(true, hand.main_item), (false, hand.off_item)] {
        let Some(item) = item else { continue };
        let xf = first_person_item_xf(hand, main, item.kind);
        if let Some(state) = item.block_state {
            let baked = assets.state_model(state as u32, registry);
            for q in &baked.quads {
                let e1 = [q.pos[1][0] - q.pos[0][0], q.pos[1][1] - q.pos[0][1], q.pos[1][2] - q.pos[0][2]];
                let e2 = [q.pos[2][0] - q.pos[0][0], q.pos[2][1] - q.pos[0][1], q.pos[2][2] - q.pos[0][2]];
                let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
                let face: u8 = if n[1].abs() >= n[0].abs() && n[1].abs() >= n[2].abs() {
                    if n[1] > 0.0 { 1 } else { 0 }
                } else if n[0].abs() >= n[2].abs() {
                    if n[0] > 0.0 { 5 } else { 4 }
                } else if n[2] > 0.0 {
                    3
                } else {
                    2
                };
                let tint = q.tint.rgb();
                let data = (q.layer & 0xFFFF) | ((face as u32) << 16) | (sky << 24) | (light_block << 28);
                let target: &mut MeshData = if baked.is_opaque { &mut out.opaque } else { &mut out.cutout };
                let base = target.vertices.len() as u32;
                for i in 0..4 {
                    let v = xf.apply(q.pos[i]);
                    let w = view_to_world(v, xy_scale, cam_pos, cam_right, cam_up, cam_fwd);
                    target.vertices.push(Vertex { pos: w, uv: q.uv[i], data, color: [tint[0], tint[1], tint[2], 255] });
                }
                target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        } else if let Some([u0, v0, u1, v1]) = item.sprite_uv {
            // Extruded generated item model: the sprite is a 1/16-block-thick 3D plate in the XY
            // plane at z = 0.5 (centred by the -0.5 translation in the item display transform),
            // like vanilla's generated item geometry, instead of a paper-thin single quad.
            let data = (1u32 << 16) | crate::world::mesh::FLAG_ITEM_ATLAS | (sky << 24) | (light_block << 28);
            let target = &mut out.cutout;
            let t = 1.0 / 16.0;
            let zf = 0.5 + t * 0.5;
            let zb = 0.5 - t * 0.5;
            let eu = (u1 - u0) * 0.06;
            let ev = (v1 - v0) * 0.06;
            let mut push_quad = |pts: [[f32; 3]; 4], uvs: [[f32; 2]; 4], shade: u8| {
                let base = target.vertices.len() as u32;
                for i in 0..4 {
                    let v = xf.apply(pts[i]);
                    let w = view_to_world(v, xy_scale, cam_pos, cam_right, cam_up, cam_fwd);
                    target.vertices.push(Vertex { pos: w, uv: uvs[i], data, color: [shade, shade, shade, 255] });
                }
                target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            };
            // Front (+Z camera side) and back.
            push_quad(
                [[0.0, 0.0, zf], [1.0, 0.0, zf], [1.0, 1.0, zf], [0.0, 1.0, zf]],
                [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
                255,
            );
            push_quad(
                [[1.0, 0.0, zb], [0.0, 0.0, zb], [0.0, 1.0, zb], [1.0, 1.0, zb]],
                [[u1, v1], [u0, v1], [u0, v0], [u1, v0]],
                235,
            );
            // Edge strips sample the sprite's border pixels so the plate has real thickness.
            push_quad(
                [[0.0, 0.0, zf], [1.0, 0.0, zf], [1.0, 0.0, zb], [0.0, 0.0, zb]],
                [[u0, v1], [u1, v1], [u1, v1 - ev], [u0, v1 - ev]],
                205,
            );
            push_quad(
                [[0.0, 1.0, zb], [1.0, 1.0, zb], [1.0, 1.0, zf], [0.0, 1.0, zf]],
                [[u0, v0 + ev], [u1, v0 + ev], [u1, v0], [u0, v0]],
                225,
            );
            push_quad(
                [[0.0, 0.0, zb], [0.0, 0.0, zf], [0.0, 1.0, zf], [0.0, 1.0, zb]],
                [[u0 + eu, v1], [u0, v1], [u0, v0], [u0 + eu, v0]],
                195,
            );
            push_quad(
                [[1.0, 0.0, zf], [1.0, 0.0, zb], [1.0, 1.0, zb], [1.0, 1.0, zf]],
                [[u1, v1], [u1 - eu, v1], [u1 - eu, v0], [u1, v0]],
                185,
            );
        }
    }
    if out.opaque.indices.is_empty() && out.cutout.indices.is_empty() {
        None
    } else {
        Some(out)
    }
}
