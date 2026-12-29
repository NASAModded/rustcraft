//! Chunk storage, 1.21.1 "Chunk Data and Update Light" (0x27) decoding and light updates (0x2A).

use crate::mc::proto::Reader;
use crate::nbt::{parse_network_nbt, skip_network_nbt};
use crate::world::signs::{parse_sign_nbt, SignEntity};
use anyhow::{bail, Context, Result};

pub const CS: usize = 16;
pub const SECTION_VOL: usize = 4096;
pub const LIGHT_BYTES: usize = 2048;

pub type LightArray = Box<[u8; LIGHT_BYTES]>;

#[derive(Debug, Clone)]
pub struct Chunk {
    pub cx: i32,
    pub cz: i32,
    pub min_y: i32,
    pub height: i32,
    pub sections: Vec<Option<Box<[u16; SECTION_VOL]>>>,
    /// Sky and block light nibble arrays for every light section, including the section
    /// below min_y and the section above the build limit: index = (y - (min_y - 16)) / 16.
    pub sky_light: Vec<LightArray>,
    pub block_light: Vec<LightArray>,
}

#[inline]
fn light_nibble(arr: &LightArray, lx: i32, rel_y: i32, lz: i32) -> u8 {
    let x = lx.rem_euclid(16) as usize;
    let z = lz.rem_euclid(16) as usize;
    let y = rel_y.rem_euclid(16) as usize;
    let idx = (y << 8) | (z << 4) | x;
    let b = arr[idx >> 1];
    if idx & 1 == 0 { b & 0x0F } else { b >> 4 }
}

#[inline]
fn set_light_nibble(arr: &mut LightArray, lx: i32, rel_y: i32, lz: i32, value: u8) {
    let x = lx.rem_euclid(16) as usize;
    let z = lz.rem_euclid(16) as usize;
    let y = rel_y.rem_euclid(16) as usize;
    let idx = (y << 8) | (z << 4) | x;
    let b = &mut arr[idx >> 1];
    if idx & 1 == 0 {
        *b = (*b & 0xF0) | (value & 0x0F);
    } else {
        *b = (*b & 0x0F) | ((value & 0x0F) << 4);
    }
}

impl Chunk {
    pub fn new_empty(cx: i32, cz: i32, min_y: i32, height: i32) -> Self {
        let n = (height / 16).max(1) as usize;
        let light_count = n + 2;
        Self {
            cx,
            cz,
            min_y,
            height,
            sections: vec![None; n],
            sky_light: (0..light_count).map(|_| Box::new([0xFFu8; LIGHT_BYTES])).collect(),
            block_light: (0..light_count).map(|_| Box::new([0x00u8; LIGHT_BYTES])).collect(),
        }
    }
    pub fn section_count(&self) -> usize {
        self.sections.len()
    }
    #[inline]
    pub fn get_block(&self, lx: i32, y: i32, lz: i32) -> u16 {
        if !(0..16).contains(&lx) || !(0..16).contains(&lz) {
            return 0;
        }
        let sy = y - self.min_y;
        if sy < 0 {
            return 0;
        }
        let si = (sy >> 4) as usize;
        if si >= self.sections.len() {
            return 0;
        }
        let Some(sec) = &self.sections[si] else { return 0 };
        let idx = ((sy & 15) as usize) * 256 + (lz as usize) * 16 + lx as usize;
        sec[idx]
    }
    #[inline]
    pub fn set_block_local(&mut self, lx: i32, y: i32, lz: i32, state: u16) -> bool {
        if !(0..16).contains(&lx) || !(0..16).contains(&lz) {
            return false;
        }
        let sy = y - self.min_y;
        if sy < 0 {
            return false;
        }
        let si = (sy >> 4) as usize;
        if si >= self.sections.len() {
            return false;
        }
        let idx = ((sy & 15) as usize) * 256 + (lz as usize) * 16 + lx as usize;
        let sec = self.sections[si].get_or_insert_with(|| Box::new([0u16; SECTION_VOL]));
        sec[idx] = state;
        true
    }
    #[inline]
    pub fn sky_light_at(&self, lx: i32, y: i32, lz: i32) -> u8 {
        if y >= self.min_y + self.height {
            return 15;
        }
        let rel = y - (self.min_y - 16);
        if rel < 0 {
            return 0;
        }
        let si = ((rel >> 4) as usize).min(self.sky_light.len() - 1);
        light_nibble(&self.sky_light[si], lx, rel, lz)
    }
    #[inline]
    pub fn block_light_at(&self, lx: i32, y: i32, lz: i32) -> u8 {
        if y >= self.min_y + self.height {
            return 0;
        }
        let rel = y - (self.min_y - 16);
        if rel < 0 {
            return 0;
        }
        let si = ((rel >> 4) as usize).min(self.block_light.len() - 1);
        light_nibble(&self.block_light[si], lx, rel, lz)
    }
    /// Writes a sky-light nibble (used by the client-side light engine on block edits).
    #[inline]
    pub fn set_sky_light_at(&mut self, lx: i32, y: i32, lz: i32, value: u8) {
        if y >= self.min_y + self.height {
            return;
        }
        let rel = y - (self.min_y - 16);
        if rel < 0 {
            return;
        }
        let si = ((rel >> 4) as usize).min(self.sky_light.len() - 1);
        set_light_nibble(&mut self.sky_light[si], lx, rel, lz, value & 0x0F);
    }
    /// Writes a block-light nibble (used by the client-side light engine on block edits).
    #[inline]
    pub fn set_block_light_at(&mut self, lx: i32, y: i32, lz: i32, value: u8) {
        if y >= self.min_y + self.height {
            return;
        }
        let rel = y - (self.min_y - 16);
        if rel < 0 {
            return;
        }
        let si = ((rel >> 4) as usize).min(self.block_light.len() - 1);
        set_light_nibble(&mut self.block_light[si], lx, rel, lz, value & 0x0F);
    }
    pub fn is_section_empty(&self, si: usize) -> bool {
        self.sections.get(si).map(|s| s.is_none()).unwrap_or(true)
    }
    pub fn max_light_section(&self) -> i32 {
        self.sections.len() as i32
    }
}

fn read_paletted_container(r: &mut Reader, entries: usize, global_bits: u8) -> Result<Vec<u16>> {
    let bits_at = r.pos;
    let bits = r.u8()? as u32;
    if bits > 32 {
        bail!("invalid bits-per-entry {bits} at offset {bits_at}");
    }
    let vals_per_long = if bits == 0 { 0 } else { 64 / bits };
    let mut palette: Vec<u16> = Vec::new();
    let single;
    if bits == 0 {
        single = r.varint()?.clamp(0, u16::MAX as i32) as u16;
    } else {
        single = 0;
        if bits <= 8 {
            let n = r.varint()?;
            if n < 0 || n > 4096 {
                bail!("bad palette size {n}");
            }
            palette.reserve(n as usize);
            for _ in 0..n {
                palette.push(r.varint()?.clamp(0, u16::MAX as i32) as u16);
            }
        }
    }
    // The data array (length 0 for single-valued palettes) is always present.
    let n_longs = r.varint()?;
    if n_longs < 0 || n_longs > 100_000 {
        bail!("bad data array length {n_longs}");
    }
    let mut longs = Vec::with_capacity(n_longs as usize);
    for _ in 0..n_longs {
        longs.push(r.i64()? as u64);
    }
    if bits == 0 {
        return Ok(vec![single; entries]);
    }
    let _ = global_bits;
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if crate::simd::avx2_fma_bmi2() {
            // SAFETY: the CPU supports AVX2, FMA and BMI2 (checked above).
            return Ok(unsafe { unpack_paletted_avx2(bits, entries, vals_per_long, &palette, &longs) });
        }
    }
    Ok(unpack_paletted(bits, entries, vals_per_long, &palette, &longs))
}

/// Unpacks `entries` palette indices from the packed long array. Walks the longs and bit
/// offsets sequentially instead of dividing/modulo-ing per entry (the old loop ran one
/// integer division per block, 4096 per section).
#[inline(always)]
fn unpack_paletted(bits: u32, entries: usize, vals_per_long: u32, palette: &[u16], longs: &[u64]) -> Vec<u16> {
    let mask: u64 = if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 };
    let per_long = vals_per_long as usize;
    let mut out = vec![0u16; entries];
    let mut i = 0usize;
    if bits <= 8 {
        // Indirect palette: out-of-range index behaves like the old `palette.get(raw).unwrap_or(0)`
        // and missing data reads raw 0, i.e. `palette[0]` (or 0 for an empty palette).
        let missing = palette.first().copied().unwrap_or(0);
        for &l in longs {
            let mut shift = 0u32;
            for _ in 0..per_long {
                if i >= entries {
                    break;
                }
                let raw = ((l >> shift) & mask) as usize;
                out[i] = palette.get(raw).copied().unwrap_or(0);
                i += 1;
                shift += bits;
            }
            if i >= entries {
                break;
            }
        }
        if i < entries {
            out[i..].fill(missing);
        }
    } else {
        // Direct global palette (state ids): missing entries stay 0, matching raw 0 clamped.
        for &l in longs {
            let mut shift = 0u32;
            for _ in 0..per_long {
                if i >= entries {
                    break;
                }
                out[i] = (((l >> shift) & mask).min(u16::MAX as u64)) as u16;
                i += 1;
                shift += bits;
            }
            if i >= entries {
                break;
            }
        }
    }
    out
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma,bmi2")]
unsafe fn unpack_paletted_avx2(bits: u32, entries: usize, vals_per_long: u32, palette: &[u16], longs: &[u64]) -> Vec<u16> {
    unpack_paletted(bits, entries, vals_per_long, palette, longs)
}

/// Decodes the section byte blob from a level_chunk_with_light packet.
fn decode_sections(data: &[u8], height: i32) -> Result<(Vec<Option<Box<[u16; SECTION_VOL]>>>, usize)> {
    let mut r = Reader::new(data);
    let section_count = (height / 16).max(1) as usize;
    let mut sections: Vec<Option<Box<[u16; SECTION_VOL]>>> = Vec::with_capacity(section_count);
    let mut parsed = 0usize;
    while r.remaining() > 0 && parsed < 64 {
        let _block_count = r.i16()?;
        let blocks = read_paletted_container(&mut r, 4096, 15).context("block states")?;
        let _biomes = read_paletted_container(&mut r, 64, 6).context("biomes")?;
        let non_air = blocks.iter().any(|&b| b != 0);
        if non_air {
            let mut arr = Box::new([0u16; SECTION_VOL]);
            arr.copy_from_slice(&blocks);
            sections.push(Some(arr));
        } else {
            sections.push(None);
        }
        parsed += 1;
    }
    if sections.is_empty() {
        sections.resize_with(section_count, || None);
    }
    Ok((sections, parsed))
}

#[inline]
fn bit_test(words: &[i64], i: usize) -> bool {
    words
        .get(i / 64)
        .map(|w| ((*w as u64) >> (i % 64)) & 1 != 0)
        .unwrap_or(false)
}

fn read_byte_arrays(r: &mut Reader, limit: usize) -> Result<Vec<Vec<u8>>> {
    let n = r.varint()?;
    if n < 0 || n as usize > limit {
        bail!("bad light array count {n}");
    }
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        out.push(r.byte_array()?);
    }
    Ok(out)
}

struct LightMasks {
    inited_sky: Vec<i64>,
    inited_block: Vec<i64>,
    empty_sky: Vec<i64>,
    empty_block: Vec<i64>,
    sky_arrays: Vec<Vec<u8>>,
    block_arrays: Vec<Vec<u8>>,
}

fn read_light_payload(r: &mut Reader) -> Result<LightMasks> {
    let inited_sky = r.long_array()?;
    let inited_block = r.long_array()?;
    let empty_sky = r.long_array()?;
    let empty_block = r.long_array()?;
    let sky_arrays = read_byte_arrays(r, 64)?;
    let block_arrays = read_byte_arrays(r, 64)?;
    Ok(LightMasks { inited_sky, inited_block, empty_sky, empty_block, sky_arrays, block_arrays })
}

fn apply_light(chunk: &mut Chunk, masks: LightMasks, full_chunk_defaults: bool) -> Result<()> {
    let count = chunk.sky_light.len();
    let mut sky_iter = masks.sky_arrays.iter();
    let mut block_iter = masks.block_arrays.iter();
    for i in 0..count {
        let has_sky = bit_test(&masks.inited_sky, i);
        let empty_sky = bit_test(&masks.empty_sky, i);
        if has_sky {
            if let Some(bytes) = sky_iter.next() {
                let arr = &mut chunk.sky_light[i];
                let n = bytes.len().min(LIGHT_BYTES);
                arr[..n].copy_from_slice(&bytes[..n]);
                if n < LIGHT_BYTES {
                    for b in arr[n..].iter_mut() {
                        *b = 0;
                    }
                }
            }
        } else if empty_sky {
            chunk.sky_light[i].fill(0);
        } else if full_chunk_defaults {
            chunk.sky_light[i].fill(0xFF);
        }
        let has_block = bit_test(&masks.inited_block, i);
        let empty_block = bit_test(&masks.empty_block, i);
        if has_block {
            if let Some(bytes) = block_iter.next() {
                let arr = &mut chunk.block_light[i];
                let n = bytes.len().min(LIGHT_BYTES);
                arr[..n].copy_from_slice(&bytes[..n]);
                if n < LIGHT_BYTES {
                    for b in arr[n..].iter_mut() {
                        *b = 0;
                    }
                }
            }
        } else if empty_block {
            chunk.block_light[i].fill(0);
        } else if full_chunk_defaults {
            chunk.block_light[i].fill(0);
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct DecodedChunk {
    pub chunk: Chunk,
    pub parsed_sections: usize,
    pub light_ok: bool,
    pub leftover_bytes: usize,
    /// Sign block entities decoded from the chunk's block-entity list (world coordinates).
    pub signs: Vec<((i32, i32, i32), SignEntity)>,
}

/// Decode `level_chunk_with_light` payload (after packet id).
pub fn decode_chunk_packet(data: &[u8], min_y: i32, height: i32) -> Result<DecodedChunk> {
    let mut r = Reader::new(data);
    let cx = r.i32()?;
    let cz = r.i32()?;
    skip_network_nbt(&mut r).context("heightmaps")?;
    let data_size = r.varint()?;
    if data_size < 0 || data_size as usize > 8 * 1024 * 1024 {
        bail!("bad chunk data size {data_size}");
    }
    let sec_data = r.bytes(data_size as usize)?;
    let (sections, parsed_sections) = decode_sections(sec_data, height)?;
    let mut chunk = Chunk::new_empty(cx, cz, min_y, height);
    for (i, sec) in sections.into_iter().enumerate() {
        if i < chunk.sections.len() {
            chunk.sections[i] = sec;
        }
    }
    // Block entities: keep sign text, skip everything else.
    let mut signs: Vec<((i32, i32, i32), SignEntity)> = Vec::new();
    let mut light_ok = false;
    let mut leftover = 0usize;
    if let Ok(n_be) = r.varint() {
        let mut be_ok = n_be >= 0 && n_be < 100_000;
        for _ in 0..n_be.max(0) {
            let (Ok(local_xz), Ok(be_y), Ok(type_id)) = (r.u8(), r.i16(), r.varint()) else {
                be_ok = false;
                break;
            };
            if type_id == 7 || type_id == 8 {
                // minecraft:sign (7) / minecraft:hanging_sign (8) in the 1.21.1 block_entity_type registry.
                match parse_network_nbt(&mut r) {
                    Ok(nbt) => {
                        let lx = ((local_xz >> 4) & 15) as i32;
                        let lz = (local_xz & 15) as i32;
                        let pos = (cx * 16 + lx, be_y as i32, cz * 16 + lz);
                        signs.push((pos, parse_sign_nbt(&nbt, type_id == 8)));
                    }
                    Err(_) => {
                        be_ok = false;
                        break;
                    }
                }
            } else if skip_network_nbt(&mut r).is_err() {
                be_ok = false;
                break;
            }
        }
        if be_ok {
            let before = r.pos;
            match read_light_payload(&mut r).and_then(|m| apply_light(&mut chunk, m, true)) {
                Ok(()) => {
                    light_ok = true;
                    leftover = r.remaining();
                }
                Err(e) => {
                    log::debug!("chunk ({cx},{cz}) light decode failed: {e:#}");
                    leftover = data.len().saturating_sub(before);
                }
            }
        }
    }
    Ok(DecodedChunk {
        chunk,
        parsed_sections,
        light_ok,
        leftover_bytes: leftover,
        signs,
    })
}

/// Decode an `update_light` (0x2A) payload (after packet id) and apply it to `chunk`.
pub fn decode_light_update(data: &[u8], chunk: &mut Chunk) -> Result<()> {
    let mut r = Reader::new(data);
    let _chunk_x = r.varint()?;
    let _chunk_z = r.varint()?;
    let masks = read_light_payload(&mut r)?;
    apply_light(chunk, masks, false)
}

/// Parse "Chunk Delta Update" (0x49 section_blocks_update, a.k.a. multi_block_change).
pub fn decode_section_blocks_update(data: &[u8]) -> Result<Vec<(i32, i32, i32, u16)>> {
    let mut r = Reader::new(data);
    let packed = r.i64()? as u64;
    // 1.21.1 SectionPos.asLong: x in the top 22 bits, z in bits 20..41, y in the low 20 bits
    // (all signed). Verified against vanilla 1.21.1 server traffic, e.g. section (0, 4, 6)
    // is sent as 0x0000000000600004.
    let sx = sign_extend(((packed >> 42) & 0x3FFFFF) as i64, 22) as i32;
    let sz = sign_extend(((packed >> 20) & 0x3FFFFF) as i64, 22) as i32;
    let sy = sign_extend((packed & 0xFFFFF) as i64, 20) as i32;
    let n = r.varint()?;
    let mut out = Vec::new();
    for _ in 0..n.max(0) {
        // Each record is a VarInt/VarLong: block-state id in the upper bits, the local
        // position in the low 12 bits as (x << 8) | (z << 4) | y (vanilla BlockPos.asShort).
        let raw = r.varint()? as u32 as u64;
        let state = raw >> 12;
        let local = raw & 0xFFF;
        let lx = ((local >> 8) & 0xF) as i32;
        let lz = ((local >> 4) & 0xF) as i32;
        let ly = (local & 0xF) as i32;
        let x = sx * 16 + lx;
        let y = sy * 16 + ly;
        let z = sz * 16 + lz;
        if state <= u16::MAX as u64 {
            out.push((x, y, z, state as u16));
        }
    }
    Ok(out)
}

fn sign_extend(v: i64, bits: u32) -> i64 {
    (v << (64 - bits)) >> (64 - bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_vanilla_section_blocks_update() {
        // Captured from a vanilla 1.21.1 server: /fill 2 67 106 5 67 107 gold_block
        // Section (0, 4, 6) packed as 0x0000000000600004; records use (x<<8)|(z<<4)|y locals.
        let bytes: [u8; 21] = [
            0x00, 0x00, 0x00, 0x00, 0x00, 0x60, 0x00, 0x04, 0x03, 0xa3, 0xeb, 0x8a, 0x04, 0xa3, 0xe7, 0x8a,
            0x04, 0xa3, 0xe9, 0x8a, 0x04,
        ];
        let changes = decode_section_blocks_update(&bytes).unwrap();
        assert_eq!(
            changes,
            vec![
                (5, 67, 106, 2091),
                (3, 67, 106, 2091),
                (4, 67, 106, 2091),
            ]
        );
    }
}
