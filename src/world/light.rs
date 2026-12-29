//! Client-side incremental light engine (sky + block light).
//!
//! Vanilla 1.21.1 servers only send `light_update` packets for chunks at the edge of a
//! player's tracking range; block edits near the player are re-lit locally by the client's
//! own sky/block light engines. This module mirrors that for RustCraft's chunk storage so
//! breaking or placing a block immediately updates the light used by chunk meshing.
//!
//! Both layers are max-propagation fields over the chunk nibble arrays:
//! - opacity of a cell = block `filter_light` (0..15); entering a cell costs `max(1, opacity)`;
//! - block light sources = cells with `emit_light > 0` (cell value starts at `emit_light`);
//! - sky light sources = every cell at or above the column's highest light-filtering block
//!   (direct sky, value 15); those propagate outwards decreasing by at least 1 per block.
//!
//! On an edit, a removal pass clears light that may have depended on the old state and a
//! bucketed propagation pass refills from surviving boundary cells and new sources.

use crate::world::chunk::Chunk;
use crate::world::registry::Registry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub type ChunkPos = (i32, i32);
pub type ChunkMap = HashMap<ChunkPos, Arc<Chunk>>;

const DIRS: [(i32, i32, i32); 6] = [
    (1, 0, 0),
    (-1, 0, 0),
    (0, 1, 0),
    (0, -1, 0),
    (0, 0, 1),
    (0, 0, -1),
];

#[inline]
fn chunk_pos(x: i32, z: i32) -> ChunkPos {
    (x.div_euclid(16), z.div_euclid(16))
}

/// Y of the lowest cell that receives direct vertical sky light (15) in this column: one
/// above the highest light-filtering block, or `min_y` when the column is clear.
pub fn column_surface(chunks: &ChunkMap, registry: &Registry, x: i32, z: i32) -> i32 {
    let Some(c) = chunks.get(&chunk_pos(x, z)) else { return 0 };
    let (lx, lz) = (x.rem_euclid(16), z.rem_euclid(16));
    for y in (c.min_y..c.min_y + c.height).rev() {
        let s = c.get_block(lx, y, lz);
        if s != 0 && registry.meta_of_state(s as u32).filter_light > 0 {
            return y + 1;
        }
    }
    c.min_y
}

struct Editor<'a> {
    chunks: &'a mut ChunkMap,
    registry: &'a Registry,
    touched: HashSet<ChunkPos>,
}

impl<'a> Editor<'a> {
    #[inline]
    fn loaded(&self, x: i32, z: i32) -> bool {
        self.chunks.contains_key(&chunk_pos(x, z))
    }
    #[inline]
    fn col_bounds(&self, x: i32, z: i32) -> Option<(i32, i32)> {
        self.chunks.get(&chunk_pos(x, z)).map(|c| (c.min_y, c.min_y + c.height))
    }
    #[inline]
    fn get_block(&self, x: i32, y: i32, z: i32) -> u16 {
        let Some(c) = self.chunks.get(&chunk_pos(x, z)) else { return 0 };
        c.get_block(x.rem_euclid(16), y, z.rem_euclid(16))
    }
    #[inline]
    fn opacity(&self, x: i32, y: i32, z: i32) -> u8 {
        let s = self.get_block(x, y, z);
        if s == 0 {
            0
        } else {
            self.registry.meta_of_state(s as u32).filter_light.min(15)
        }
    }
    #[inline]
    fn emission(&self, x: i32, y: i32, z: i32) -> u8 {
        let s = self.get_block(x, y, z);
        if s == 0 {
            0
        } else {
            self.registry.meta_of_state(s as u32).emit_light.min(15)
        }
    }
    #[inline]
    fn get_light(&self, sky: bool, x: i32, y: i32, z: i32) -> u8 {
        let Some(c) = self.chunks.get(&chunk_pos(x, z)) else { return 0 };
        if y < c.min_y || y >= c.min_y + c.height {
            return 0;
        }
        let (lx, lz) = (x.rem_euclid(16), z.rem_euclid(16));
        if sky {
            c.sky_light_at(lx, y, lz)
        } else {
            c.block_light_at(lx, y, lz)
        }
    }
    #[inline]
    fn set_light(&mut self, sky: bool, x: i32, y: i32, z: i32, value: u8) {
        let pos = chunk_pos(x, z);
        let Some(c) = self.chunks.get_mut(&pos) else { return };
        if y < c.min_y || y >= c.min_y + c.height {
            return;
        }
        let (lx, lz) = (x.rem_euclid(16), z.rem_euclid(16));
        let cur = if sky {
            c.sky_light_at(lx, y, lz)
        } else {
            c.block_light_at(lx, y, lz)
        };
        if cur == value {
            return;
        }
        let c = Arc::make_mut(c);
        if sky {
            c.set_sky_light_at(lx, y, lz, value);
        } else {
            c.set_block_light_at(lx, y, lz, value);
        }
        self.touched.insert(pos);
    }
}

/// Bucketed max-propagation from `seeds` (existing light cells / restored sources).
/// Dispatches to an AVX2/FMA/BMI2 build of the same loop when the CPU supports it.
#[inline]
fn propagate(ed: &mut Editor, sky: bool, seeds: &[(i32, i32, i32)]) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if crate::simd::avx2_fma_bmi2() {
            // SAFETY: the CPU supports AVX2, FMA and BMI2 (checked above).
            unsafe { propagate_avx2(ed, sky, seeds) };
            return;
        }
    }
    propagate_impl(ed, sky, seeds);
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma,bmi2")]
unsafe fn propagate_avx2(ed: &mut Editor, sky: bool, seeds: &[(i32, i32, i32)]) {
    propagate_impl(ed, sky, seeds);
}

#[inline(always)]
fn propagate_impl(ed: &mut Editor, sky: bool, seeds: &[(i32, i32, i32)]) {
    let mut buckets: [Vec<(i32, i32, i32)>; 16] = std::array::from_fn(|_| Vec::new());
    for &(x, y, z) in seeds {
        if !ed.loaded(x, z) {
            continue;
        }
        let lv = ed.get_light(sky, x, y, z);
        if lv > 0 {
            buckets[lv as usize].push((x, y, z));
        }
    }
    for lvl in (1..=15u8).rev() {
        while let Some((x, y, z)) = buckets[lvl as usize].pop() {
            if ed.get_light(sky, x, y, z) != lvl {
                continue;
            }
            for d in DIRS {
                let (nx, ny, nz) = (x + d.0, y + d.1, z + d.2);
                // One chunk-table lookup per neighbour cell (was: loaded + col_bounds +
                // opacity + get_light, four separate HashMap probes for the same chunk).
                let registry = ed.registry;
                let Some(c) = ed.chunks.get(&chunk_pos(nx, nz)) else { continue };
                if ny < c.min_y || ny >= c.min_y + c.height {
                    continue;
                }
                let (lx, lz) = (nx.rem_euclid(16), nz.rem_euclid(16));
                let state = c.get_block(lx, ny, lz);
                let cost = if state == 0 {
                    1
                } else {
                    registry.meta_of_state(state as u32).filter_light.min(15).max(1)
                };
                if cost >= lvl {
                    continue;
                }
                let cand = lvl - cost;
                let cur = if sky { c.sky_light_at(lx, ny, lz) } else { c.block_light_at(lx, ny, lz) };
                if cand > cur {
                    ed.set_light(sky, nx, ny, nz, cand);
                    buckets[cand as usize].push((nx, ny, nz));
                }
            }
        }
    }
}

fn relight_block(ed: &mut Editor, changed: &[(i32, i32, i32)]) {
    let mut remove_q: VecDeque<((i32, i32, i32), u8)> = VecDeque::new();
    let mut seeds: Vec<(i32, i32, i32)> = Vec::new();
    let mut source_seeds: Vec<((i32, i32, i32), u8)> = Vec::new();

    for &(x, y, z) in changed {
        if !ed.loaded(x, z) {
            continue;
        }
        let old = ed.get_light(false, x, y, z);
        if old > 0 {
            ed.set_light(false, x, y, z, 0);
            remove_q.push_back(((x, y, z), old));
        }
        let e = ed.emission(x, y, z);
        if e > 0 {
            source_seeds.push(((x, y, z), e));
        }
        for d in DIRS {
            seeds.push((x + d.0, y + d.1, z + d.2));
        }
    }

    while let Some(((x, y, z), old)) = remove_q.pop_front() {
        for d in DIRS {
            let (nx, ny, nz) = (x + d.0, y + d.1, z + d.2);
            if !ed.loaded(nx, nz) {
                continue;
            }
            let Some((min_y, top)) = ed.col_bounds(nx, nz) else { continue };
            if ny < min_y || ny >= top {
                continue;
            }
            let lb = ed.get_light(false, nx, ny, nz);
            if lb == 0 {
                continue;
            }
            if lb < old {
                ed.set_light(false, nx, ny, nz, 0);
                remove_q.push_back(((nx, ny, nz), lb));
                let e = ed.emission(nx, ny, nz);
                if e > 0 {
                    source_seeds.push(((nx, ny, nz), e));
                }
                seeds.push((nx, ny, nz));
            } else {
                seeds.push((nx, ny, nz));
            }
        }
    }

    for &((x, y, z), e) in &source_seeds {
        if e > ed.get_light(false, x, y, z) {
            ed.set_light(false, x, y, z, e);
        }
        seeds.push((x, y, z));
    }
    propagate(ed, false, &seeds);
}

fn relight_sky(ed: &mut Editor, changed: &[(i32, i32, i32)], cols: &HashMap<(i32, i32), (i32, i32)>) {
    let mut remove_q: VecDeque<((i32, i32, i32), u8)> = VecDeque::new();
    let mut seeds: Vec<(i32, i32, i32)> = Vec::new();
    let mut direct_sources: Vec<(i32, i32, i32)> = Vec::new();

    for &(x, y, z) in changed {
        if !ed.loaded(x, z) {
            continue;
        }
        let old = ed.get_light(true, x, y, z);
        if old > 0 {
            ed.set_light(true, x, y, z, 0);
            remove_q.push_back(((x, y, z), old));
        }
        for d in DIRS {
            seeds.push((x + d.0, y + d.1, z + d.2));
        }
    }

    for (&(x, z), &(old_s, new_s)) in cols {
        let Some((min_y, top)) = ed.col_bounds(x, z) else { continue };
        if new_s > old_s {
            // These cells lost direct sky access.
            let lo = old_s.max(min_y);
            let hi = new_s.min(top);
            for y in lo..hi {
                let old = ed.get_light(true, x, y, z);
                if old > 0 {
                    ed.set_light(true, x, y, z, 0);
                    remove_q.push_back(((x, y, z), old));
                }
            }
        } else if new_s < old_s {
            // A blocker was removed: these cells become direct-sky sources.
            let lo = new_s.max(min_y);
            let hi = old_s.min(top);
            for y in lo..hi {
                direct_sources.push((x, y, z));
            }
        }
    }

    while let Some(((x, y, z), old)) = remove_q.pop_front() {
        for d in DIRS {
            let (nx, ny, nz) = (x + d.0, y + d.1, z + d.2);
            if !ed.loaded(nx, nz) {
                continue;
            }
            let Some((min_y, top)) = ed.col_bounds(nx, nz) else { continue };
            if ny < min_y || ny >= top {
                continue;
            }
            let lb = ed.get_light(true, nx, ny, nz);
            if lb == 0 {
                continue;
            }
            if lb < old {
                ed.set_light(true, nx, ny, nz, 0);
                remove_q.push_back(((nx, ny, nz), lb));
                seeds.push((nx, ny, nz));
            } else {
                seeds.push((nx, ny, nz));
            }
        }
    }

    for (x, y, z) in direct_sources {
        if ed.get_light(true, x, y, z) < 15 {
            ed.set_light(true, x, y, z, 15);
        }
        seeds.push((x, y, z));
    }

    // Changed cells that remain in the direct-sky zone (e.g. air -> glass / torch) are 15 again.
    for &(x, y, z) in changed {
        if !ed.loaded(x, z) {
            continue;
        }
        let Some(&(_, new_s)) = cols.get(&(x, z)) else { continue };
        let Some((_, top)) = ed.col_bounds(x, z) else { continue };
        if y >= new_s && y < top && ed.opacity(x, y, z) == 0 {
            if ed.get_light(true, x, y, z) < 15 {
                ed.set_light(true, x, y, z, 15);
            }
            seeds.push((x, y, z));
        }
    }

    propagate(ed, true, &seeds);
}

/// Re-lights after the block states at `changed` were edited. `old_surfaces` maps each
/// affected column `(x, z)` to its `column_surface` before the edit. Returns every chunk
/// whose light arrays were modified (callers should remesh those chunks and their neighbours).
pub fn relight_edits(
    chunks: &mut ChunkMap,
    registry: &Registry,
    changed: &[(i32, i32, i32)],
    old_surfaces: &HashMap<(i32, i32), i32>,
) -> HashSet<ChunkPos> {
    let mut cols: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    for &(x, _, z) in changed {
        if !chunks.contains_key(&chunk_pos(x, z)) || cols.contains_key(&(x, z)) {
            continue;
        }
        let new_s = column_surface(chunks, registry, x, z);
        let old_s = old_surfaces.get(&(x, z)).copied().unwrap_or(new_s);
        cols.insert((x, z), (old_s, new_s));
    }
    if cols.is_empty() {
        return HashSet::new();
    }
    let mut ed = Editor { chunks, registry, touched: HashSet::new() };
    relight_block(&mut ed, changed);
    relight_sky(&mut ed, changed, &cols);
    ed.touched
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::chunk::Chunk;

    fn sky_map() -> ChunkMap {
        let mut c = Chunk::new_empty(0, 0, 0, 64);
        for arr in c.sky_light.iter_mut() {
            arr.fill(0xFF);
        }
        let mut m = ChunkMap::new();
        m.insert((0, 0), Arc::new(c));
        m
    }

    fn dark_map() -> ChunkMap {
        let mut c = Chunk::new_empty(0, 0, 0, 64);
        for arr in c.sky_light.iter_mut() {
            arr.fill(0x00);
        }
        for arr in c.block_light.iter_mut() {
            arr.fill(0x00);
        }
        let mut m = ChunkMap::new();
        m.insert((0, 0), Arc::new(c));
        m
    }

    fn edit(map: &mut ChunkMap, reg: &Registry, edits: &[(i32, i32, i32, u16)]) {
        let mut cols = HashMap::new();
        for &(x, _, z, _) in edits {
            cols.entry((x, z)).or_insert_with(|| column_surface(map, reg, x, z));
        }
        let mut positions = Vec::new();
        for &(x, y, z, state) in edits {
            let c = Arc::make_mut(map.get_mut(&(x.div_euclid(16), z.div_euclid(16))).unwrap());
            c.set_block_local(x.rem_euclid(16), y, z.rem_euclid(16), state);
            positions.push((x, y, z));
        }
        relight_edits(map, reg, &positions, &cols);
    }

    fn light(map: &ChunkMap, sky: bool, x: i32, y: i32, z: i32) -> u8 {
        let c = &map[&(x.div_euclid(16), z.div_euclid(16))];
        let (lx, lz) = (x.rem_euclid(16), z.rem_euclid(16));
        if sky {
            c.sky_light_at(lx, y, lz)
        } else {
            c.block_light_at(lx, y, lz)
        }
    }

    #[test]
    fn roof_shadow_and_breaking_it_relights_shaft() {
        let reg = Registry::load().unwrap();
        let stone = reg.default_state("stone").unwrap() as u16;
        let mut map = sky_map();
        // 5x5 stone roof at y=30 over x,z in 6..=10.
        let edits: Vec<(i32, i32, i32, u16)> = (6..=10)
            .flat_map(|x| (6..=10).map(move |z| (x, 30, z, stone)))
            .collect();
        edit(&mut map, &reg, &edits);

        assert_eq!(light(&map, true, 8, 30, 8), 0, "roof cell is opaque");
        assert_eq!(light(&map, true, 8, 29, 8), 12, "under centre of 5x5 roof: 3 steps from open column");
        assert_eq!(light(&map, true, 6, 29, 8), 14, "under roof edge");
        assert_eq!(light(&map, true, 5, 29, 8), 15, "open column beside roof");
        assert_eq!(light(&map, true, 8, 5, 8), 12, "shaft shadow persists to the ground");

        // Break one roof block in the centre: the column below becomes a direct-sky shaft.
        edit(&mut map, &reg, &[(8, 30, 8, 0)]);
        assert_eq!(light(&map, true, 8, 30, 8), 15);
        assert_eq!(light(&map, true, 8, 29, 8), 15);
        assert_eq!(light(&map, true, 8, 1, 8), 15);
        assert_eq!(light(&map, true, 7, 29, 8), 14, "adjacent covered cell brightens from new shaft");
        assert_eq!(light(&map, true, 7, 30, 8), 0, "neighbouring roof block stays opaque");
    }

    #[test]
    fn block_light_spreads_through_air_and_is_blocked_by_opaque_blocks() {
        let reg = Registry::load().unwrap();
        let glowstone = reg.default_state("glowstone").unwrap() as u16;
        let stone = reg.default_state("stone").unwrap() as u16;
        let mut map = dark_map();
        edit(&mut map, &reg, &[(8, 20, 8, glowstone)]);
        assert_eq!(light(&map, false, 8, 20, 8), 15);
        assert_eq!(light(&map, false, 9, 20, 8), 14);
        assert_eq!(light(&map, false, 10, 20, 8), 13);
        assert_eq!(light(&map, false, 8, 19, 8), 14);
        assert_eq!(light(&map, false, 8, 18, 8), 13);
        assert_eq!(light(&map, true, 9, 20, 8), 0, "dark chunk has no sky light");

        // An opaque block placed next to the source blocks light beyond it.
        edit(&mut map, &reg, &[(9, 20, 8, stone)]);
        assert_eq!(light(&map, false, 9, 20, 8), 0);
        assert_eq!(light(&map, false, 10, 20, 8), 11, "light detours around the stone block");

        // Removing the source extinguishes the whole field.
        edit(&mut map, &reg, &[(8, 20, 8, 0)]);
        assert_eq!(light(&map, false, 8, 20, 8), 0);
        assert_eq!(light(&map, false, 10, 20, 8), 0);
        assert_eq!(light(&map, false, 8, 17, 8), 0);
    }

    #[test]
    fn torch_emission_and_removal() {
        let reg = Registry::load().unwrap();
        let torch = reg.default_state("torch").unwrap() as u16;
        let mut map = dark_map();
        edit(&mut map, &reg, &[(4, 20, 4, torch)]);
        assert_eq!(light(&map, false, 4, 20, 4), 14);
        assert_eq!(light(&map, false, 5, 20, 4), 13);
        assert_eq!(light(&map, false, 4, 15, 4), 9);
        // Replace torch with air: light fully disappears.
        edit(&mut map, &reg, &[(4, 20, 4, 0)]);
        assert_eq!(light(&map, false, 4, 20, 4), 0);
        assert_eq!(light(&map, false, 5, 20, 4), 0);
    }

    #[test]
    fn transparent_and_filtering_blocks_in_sky_column() {
        let reg = Registry::load().unwrap();
        let glass = reg.default_state("glass").unwrap() as u16;
        let water = reg.default_state("water").unwrap() as u16;
        let mut map = sky_map();

        // Glass has filter_light 0: direct sky passes through unchanged.
        edit(&mut map, &reg, &[(8, 20, 8, glass)]);
        assert_eq!(light(&map, true, 8, 20, 8), 15);
        assert_eq!(light(&map, true, 8, 19, 8), 15);

        // A 3x3 pool of water (filter_light 1) at y=20 shades the cells below it.
        let water_edits: Vec<(i32, i32, i32, u16)> = (7..=9)
            .flat_map(|x| (7..=9).map(move |z| (x, 20, z, water)))
            .collect();
        edit(&mut map, &reg, &water_edits);
        assert_eq!(light(&map, true, 8, 21, 8), 15, "air above water stays direct sky");
        assert_eq!(light(&map, true, 8, 20, 8), 14, "water attenuates by 1");
        assert_eq!(light(&map, true, 8, 19, 8), 13, "below the pool center attenuates further");
        assert_eq!(light(&map, true, 6, 19, 8), 15, "neighbouring open column unaffected");

        // Removing the water restores direct sky.
        let clear_edits: Vec<(i32, i32, i32, u16)> = (7..=9)
            .flat_map(|x| (7..=9).map(move |z| (x, 20, z, 0)))
            .collect();
        edit(&mut map, &reg, &clear_edits);
        assert_eq!(light(&map, true, 8, 20, 8), 15);
        assert_eq!(light(&map, true, 8, 19, 8), 15);
    }

    #[test]
    fn enclosed_dark_room_and_window() {
        let reg = Registry::load().unwrap();
        let stone = reg.default_state("stone").unwrap() as u16;
        // Solid stone box x,z 3..=7, y 19..=23 with a 3x3x3 air room carved inside
        // (x,z 4..=6, y 20..=22).
        let mut map = sky_map();
        let mut edits = Vec::new();
        for x in 3..=7 {
            for z in 3..=7 {
                for y in 19..=23 {
                    let inside = (4..=6).contains(&x) && (4..=6).contains(&z) && (20..=22).contains(&y);
                    edits.push((x, y, z, if inside { 0 } else { stone }));
                }
            }
        }
        edit(&mut map, &reg, &edits);
        // Room interior should be pitch dark (sky and block light 0).
        assert_eq!(light(&map, true, 5, 21, 5), 0);
        assert_eq!(light(&map, false, 5, 21, 5), 0);

        // Break a shaft through the roof at x=5,z=5 (roof block at y=23).
        edit(&mut map, &reg, &[(5, 23, 5, 0)]);
        assert_eq!(light(&map, true, 5, 21, 5), 15, "opened shaft floods the room with sky light");
        assert_eq!(light(&map, true, 4, 21, 5), 14);
        assert_eq!(light(&map, true, 4, 21, 4), 13);

        // Plug the shaft again: the room goes dark again.
        edit(&mut map, &reg, &[(5, 23, 5, stone)]);
        assert_eq!(light(&map, true, 5, 21, 5), 0);
        assert_eq!(light(&map, true, 4, 21, 5), 0);
    }
}
