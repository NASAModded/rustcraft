//! Chunk meshing: hidden-face culling, baked ambient occlusion, texture-atlas UVs,
//! separate opaque / cutout / translucent passes and compact 28-byte vertices.

use crate::world::assets::{Assets, BakedState, ATLAS_SIZE};
use crate::world::chunk::{Chunk, CS};
use crate::world::registry::Registry;
use bytemuck::{Pod, Zeroable};

pub const FACE_DOWN: u8 = 0;
pub const FACE_UP: u8 = 1;
pub const FACE_NORTH: u8 = 2;
pub const FACE_SOUTH: u8 = 3;
pub const FACE_WEST: u8 = 4;
pub const FACE_EAST: u8 = 5;
const FACE_DIRS: [(i32, i32, i32); 6] = [
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
    (-1, 0, 0),
    (1, 0, 0),
];
pub const FLAG_EMISSIVE: u32 = 1 << 20;
pub const FLAG_SWAY: u32 = 1 << 21;
pub const FLAG_FOLIAGE: u32 = 1 << 22;
/// Sample the item-sprite atlas (dynamic `queue.write_texture` updates) instead of the block atlas.
pub const FLAG_ITEM_ATLAS: u32 = 1 << 23;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    /// bits 0..15: atlas layer, 16..19: face, 20..23: flags, 24..27: sky light, 28..31: block light
    pub data: u32,
    /// rgb = texture tint * ambient occlusion, a = unused (255)
    pub color: [u8; 4],
}

#[derive(Default, Debug, Clone)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
    pub fn tri_count(&self) -> usize {
        self.indices.len() / 3
    }
    pub fn byte_len(&self) -> usize {
        self.vertices.len() * std::mem::size_of::<Vertex>() + self.indices.len() * 4
    }
}

#[derive(Default, Debug, Clone)]
pub struct ChunkMesh {
    pub opaque: MeshData,
    pub cutout: MeshData,
    pub water: MeshData,
    pub min_y: i32,
    pub max_y: i32,
    pub visible_faces: usize,
    pub culled_faces: usize,
}

impl ChunkMesh {
    pub fn tri_count(&self) -> usize {
        self.opaque.tri_count() + self.cutout.tri_count() + self.water.tri_count()
    }
    pub fn byte_len(&self) -> usize {
        self.opaque.byte_len() + self.cutout.byte_len() + self.water.byte_len()
    }
}

/// 3x3 neighborhood used for face culling and AO.
pub struct ChunkView<'a> {
    pub center: &'a Chunk,
    /// [(-1,-1),(0,-1),(1,-1),(-1,0),(1,0),(-1,1),(0,1),(1,1)]
    pub neighbors: &'a [Option<&'a Chunk>; 8],
}

impl<'a> ChunkView<'a> {
    #[inline]
    fn neighbor_chunk(&self, dx: i32, dz: i32) -> Option<&'a Chunk> {
        let idx = match (dx, dz) {
            (-1, -1) => 0,
            (0, -1) => 1,
            (1, -1) => 2,
            (-1, 0) => 3,
            (1, 0) => 4,
            (-1, 1) => 5,
            (0, 1) => 6,
            (1, 1) => 7,
            _ => return None,
        };
        self.neighbors[idx]
    }
    #[inline]
    pub fn get(&self, lx: i32, y: i32, lz: i32) -> u16 {
        let dx = if lx < 0 { -1 } else if lx >= CS as i32 { 1 } else { 0 };
        let dz = if lz < 0 { -1 } else if lz >= CS as i32 { 1 } else { 0 };
        let cx_loc = lx - dx * CS as i32;
        let cz_loc = lz - dz * CS as i32;
        if dx == 0 && dz == 0 {
            self.center.get_block(cx_loc, y, cz_loc)
        } else {
            match self.neighbor_chunk(dx, dz) {
                Some(c) => c.get_block(cx_loc, y, cz_loc),
                None => 0,
            }
        }
    }
    /// Returns (sky_light, block_light) nibbles (0..15) at a position in chunk-local space.
    #[inline]
    pub fn light(&self, lx: i32, y: i32, lz: i32) -> (u8, u8) {
        let dx = if lx < 0 { -1 } else if lx >= CS as i32 { 1 } else { 0 };
        let dz = if lz < 0 { -1 } else if lz >= CS as i32 { 1 } else { 0 };
        let cx_loc = lx - dx * CS as i32;
        let cz_loc = lz - dz * CS as i32;
        let c = if dx == 0 && dz == 0 {
            Some(self.center)
        } else {
            self.neighbor_chunk(dx, dz)
        };
        match c {
            Some(c) => (c.sky_light_at(cx_loc, y, cz_loc), c.block_light_at(cx_loc, y, cz_loc)),
            None => (if y >= self.center.min_y + self.center.height { 15 } else { 15 }, 0),
        }
    }
}

#[inline]
fn is_skip_same_name(name: &str) -> bool {
    name.contains("glass") || name.contains("leaves") || name.contains("ice") || name.contains("water")
}

/// Per-state data used by the inner meshing loop. Block-name checks (string searches) are done
/// once per distinct state instead of once per block.
struct MeshState<'a> {
    state: &'a BakedState,
    is_foliage: bool,
    skip_same: bool,
}

/// Flat block-state-id -> `MeshState` lookup for the 3x3 chunk neighborhood. Block-state ids
/// are `u16`, so a dense index table is small (128 KiB) and a single array load replaces a
/// SipHash `HashMap` lookup in the hottest parts of the mesher (every block, face-cull
/// neighbour and ambient-occlusion cell).
struct StateTable<'a> {
    index: Vec<u16>,
    models: Vec<MeshState<'a>>,
}

impl<'a> StateTable<'a> {
    const MISSING: u16 = u16::MAX;

    #[inline]
    fn get(&self, state: u16) -> Option<&MeshState<'a>> {
        let idx = self.index[state as usize];
        if idx == Self::MISSING {
            None
        } else {
            self.models.get(idx as usize)
        }
    }

    /// True when `state` is a full opaque cube (hides neighbouring faces and AO samples).
    #[inline]
    fn occludes(&self, state: u16) -> bool {
        state != 0 && self.get(state).map(|m| m.state.is_opaque).unwrap_or(false)
    }
}

fn face_from_quad(q: &crate::world::assets::BakedQuad) -> u8 {
    if let Some(c) = q.cull {
        return c;
    }
    // Derive the facing direction from the geometric normal.
    let a = q.pos[0];
    let b = q.pos[1];
    let c = q.pos[2];
    let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let e2 = [c[0] - b[0], c[1] - b[1], c[2] - b[2]];
    let n = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    let axes = [n[0].abs(), n[1].abs(), n[2].abs()];
    let (axis, sign) = if axes[0] >= axes[1] && axes[0] >= axes[2] {
        (0, n[0])
    } else if axes[1] >= axes[2] {
        (1, n[1])
    } else {
        (2, n[2])
    };
    match (axis, sign >= 0.0) {
        (1, true) => FACE_UP,
        (1, false) => FACE_DOWN,
        (2, true) => FACE_SOUTH,
        (2, false) => FACE_NORTH,
        (0, true) => FACE_EAST,
        _ => FACE_WEST,
    }
}

fn normal_axis(dir: u8) -> usize {
    match dir {
        FACE_DOWN | FACE_UP => 1,
        FACE_NORTH | FACE_SOUTH => 2,
        _ => 0,
    }
}

/// Computes ambient occlusion level and smooth (sky, block) light for one face corner.
#[inline]
fn corner_ao_light(
    view: &ChunkView,
    table: &StateTable,
    lx: i32,
    y: i32,
    lz: i32,
    dir: u8,
    vpos: [f32; 3],
) -> (u8, u8, u8) {
    let n = FACE_DIRS[dir as usize];
    let q = [lx + n.0, y + n.1, lz + n.2];
    let na = normal_axis(dir);
    // Fixed-size tangent axes: no heap allocation per face corner.
    let tangents: [usize; 2] = match na {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    };
    let signs = [
        if vpos[tangents[0]] > 0.5 { 1 } else { -1 },
        if vpos[tangents[1]] > 0.5 { 1 } else { -1 },
    ];
    let cell = |t0: i32, t1: i32| -> [i32; 3] {
        let mut p = q;
        p[tangents[0]] += t0;
        p[tangents[1]] += t1;
        p
    };
    let sample_occ = |p: [i32; 3]| table.occludes(view.get(p[0], p[1], p[2]));
    let c1 = cell(signs[0], 0);
    let c2 = cell(0, signs[1]);
    let c3 = cell(signs[0], signs[1]);
    let o1 = sample_occ(c1);
    let o2 = sample_occ(c2);
    let o3 = sample_occ(c3);
    let ao = if o1 && o2 {
        0
    } else {
        3 - (o1 as u8 + o2 as u8 + o3 as u8)
    };
    // Smooth lighting: average the non-opaque cells around this corner.
    let (mut sky_sum, mut block_sum, mut count) = (0u32, 0u32, 0u32);
    let mut add = |p: [i32; 3], opaque: bool| {
        if !opaque {
            let (s, b) = view.light(p[0], p[1], p[2]);
            sky_sum += s as u32;
            block_sum += b as u32;
            count += 1;
        }
    };
    add(q, false);
    add(c1, o1);
    add(c2, o2);
    add(c3, o3);
    if count == 0 {
        let (s, b) = view.light(q[0], q[1], q[2]);
        return (ao, s, b);
    }
    ((ao), (sky_sum / count) as u8, (block_sum / count) as u8)
}

fn ao_brightness(level: u8) -> f32 {
    match level {
        0 => 0.50,
        1 => 0.68,
        2 => 0.85,
        _ => 1.0,
    }
}

#[inline]
fn push_quad(
    mesh: &mut MeshData,
    quad: &crate::world::assets::BakedQuad,
    base: [f32; 3],
    face: u8,
    ao: [f32; 4],
    sky: [u8; 4],
    block_light: [u8; 4],
    emissive: bool,
    sway: bool,
    foliage: bool,
) {
    let tint = quad.tint.rgb();
    let base_idx = mesh.vertices.len() as u32;
    let flags = (if emissive { FLAG_EMISSIVE } else { 0 }) | (if sway { FLAG_SWAY } else { 0 }) | (if foliage { FLAG_FOLIAGE } else { 0 });
    let base_data = (quad.layer & 0xFFFF) | ((face as u32) << 16) | flags;
    for i in 0..4 {
        let r = ((tint[0] as f32) * ao[i]).round().clamp(0.0, 255.0) as u8;
        let g = ((tint[1] as f32) * ao[i]).round().clamp(0.0, 255.0) as u8;
        let b = ((tint[2] as f32) * ao[i]).round().clamp(0.0, 255.0) as u8;
        let data = base_data | ((sky[i].min(15) as u32) << 24) | ((block_light[i].min(15) as u32) << 28);
        mesh.vertices.push(Vertex {
            pos: [base[0] + quad.pos[i][0], base[1] + quad.pos[i][1], base[2] + quad.pos[i][2]],
            uv: quad.uv[i],
            data,
            color: [r, g, b, 255],
        });
    }
    mesh.indices.extend_from_slice(&[base_idx, base_idx + 1, base_idx + 2, base_idx, base_idx + 2, base_idx + 3]);
}

/// Builds the mesh for `view.center`. All block states in the 3x3 neighborhood are baked on demand.
/// Dispatches to an AVX2/FMA/BMI2 build of the same code when the CPU supports it.
pub fn mesh_chunk(view: &ChunkView, assets: &Assets, registry: &Registry) -> ChunkMesh {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if crate::simd::avx2_fma_bmi2() {
            // SAFETY: the CPU supports AVX2, FMA and BMI2 (checked above).
            return unsafe { mesh_chunk_avx2(view, assets, registry) };
        }
    }
    mesh_chunk_impl(view, assets, registry)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma,bmi2")]
unsafe fn mesh_chunk_avx2(view: &ChunkView, assets: &Assets, registry: &Registry) -> ChunkMesh {
    mesh_chunk_impl(view, assets, registry)
}

#[inline(always)]
fn mesh_chunk_impl(view: &ChunkView, assets: &Assets, registry: &Registry) -> ChunkMesh {
    // Collect every state id that can appear in this neighborhood in a 65536-bit bitset
    // (u16 states), so the 3x3 neighborhood is scanned with no hashing or per-block allocation.
    let mut present = [0u64; 1024];
    let mut collect = |c: &Chunk| {
        for sec in c.sections.iter().flatten() {
            for &s in sec.iter() {
                if s != 0 {
                    present[(s >> 6) as usize] |= 1u64 << (s & 63);
                }
            }
        }
    };
    collect(view.center);
    for n in view.neighbors.iter().flatten() {
        collect(n);
    }
    let mut needed: Vec<u16> = Vec::new();
    for (w, &word) in present.iter().enumerate() {
        let mut bits = word;
        while bits != 0 {
            let t = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            needed.push((w * 64 + t) as u16);
        }
    }
    // Pre-bake every state that can appear in this neighborhood, then use lock-free reads.
    assets.ensure_states(needed.iter().copied(), registry);
    let states = assets.read_states();
    // Build the flat state table once for this neighborhood: every hash-map lookup and
    // block-name search below is replaced by an array index / precomputed flag.
    let mut index = vec![StateTable::MISSING; 65536];
    let mut models: Vec<MeshState> = Vec::with_capacity(needed.len());
    for &s in &needed {
        let Some(m) = states.get(&(s as u32)) else { continue };
        let name = registry.block_name(m.block);
        let is_foliage = !m.is_cross && (name.contains("leaves") || name.contains("vine") || name.contains("azalea"));
        index[s as usize] = models.len() as u16;
        models.push(MeshState { state: m, is_foliage, skip_same: is_skip_same_name(name) });
    }
    let table = StateTable { index, models };

    let mut mesh = ChunkMesh {
        min_y: i32::MAX,
        max_y: i32::MIN,
        ..Default::default()
    };

    let cx = view.center.cx * CS as i32;
    let cz = view.center.cz * CS as i32;
    let min_y = view.center.min_y;

    for (si, sec_opt) in view.center.sections.iter().enumerate() {
        let Some(sec) = sec_opt else { continue };
        let y_base = min_y + (si as i32) * 16;
        for ly in 0..16i32 {
            let y = y_base + ly;
            for lz in 0..16i32 {
                for lx in 0..16i32 {
                    let idx = (ly as usize) * 256 + (lz as usize) * 16 + lx as usize;
                    let state = sec[idx];
                    if state == 0 {
                        continue;
                    }
                    let Some(ms) = table.get(state) else { continue };
                    let model = ms.state;
                    if model.quads.is_empty() {
                        continue;
                    }
                    let block_base = [cx as f32 + lx as f32, y as f32, cz as f32 + lz as f32];
                    let is_water = model.is_water;
                    let is_opaque = model.is_opaque;
                    let is_cross = model.is_cross;
                    let emissive = model.emissive;
                    let is_foliage = ms.is_foliage;
                    let skip_same = ms.skip_same;
                    for quad in &model.quads {
                        let face = face_from_quad(quad);
                        let cull_check = quad.cull.is_some();
                        let mut visible = true;
                        if let Some(c) = quad.cull {
                            let d = FACE_DIRS[c as usize];
                            let nb = view.get(lx + d.0, y + d.1, lz + d.2);
                            if nb != 0 {
                                if table.occludes(nb) {
                                    visible = false;
                                } else if is_water {
                                    if nb == state {
                                        visible = false;
                                    }
                                } else if !is_opaque && skip_same {
                                    if table.get(nb).map(|nbm| nbm.state.block == model.block).unwrap_or(false) {
                                        visible = false;
                                    }
                                }
                            }
                        }
                        if !visible {
                            mesh.culled_faces += 1;
                            continue;
                        }
                        mesh.visible_faces += 1;
                        mesh.min_y = mesh.min_y.min(y);
                        mesh.max_y = mesh.max_y.max(y + 1);
                        let mut ao = [1.0f32; 4];
                        let mut sky = [15u8; 4];
                        let mut block_light = [0u8; 4];
                        if cull_check && !is_water && !is_cross {
                            for i in 0..4 {
                                let (lvl, s, b) = corner_ao_light(view, &table, lx, y, lz, face, quad.pos[i]);
                                ao[i] = ao_brightness(lvl);
                                sky[i] = s;
                                block_light[i] = b;
                            }
                        } else {
                            // Plants / water / un-culled overlay planes use the cell in front of them.
                            let (s, b) = if let Some(c) = quad.cull {
                                let d = FACE_DIRS[c as usize];
                                view.light(lx + d.0, y + d.1, lz + d.2)
                            } else {
                                view.light(lx, y, lz)
                            };
                            sky = [s; 4];
                            block_light = [b; 4];
                        }
                        let sway = is_cross;
                        if is_water {
                            push_quad(&mut mesh.water, quad, block_base, face, ao, sky, block_light, false, false, false);
                        } else if is_opaque {
                            push_quad(&mut mesh.opaque, quad, block_base, face, ao, sky, block_light, emissive, sway, is_foliage);
                        } else {
                            push_quad(&mut mesh.cutout, quad, block_base, face, ao, sky, block_light, emissive, sway, is_foliage);
                        }
                    }
                }
            }
        }
    }
    if mesh.min_y == i32::MAX {
        mesh.min_y = 0;
        mesh.max_y = 0;
    }
    mesh
}

pub fn _atlas_size() -> u32 {
    ATLAS_SIZE
}
