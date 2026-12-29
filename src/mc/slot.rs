//! 1.21.1 ItemStack ("Slot") decoding, including the data-component patch format.
//! We only need item id + count for the HUD/hotbar, but the component lists must be
//! consumed exactly to find the following slots in inventory packets.

use crate::mc::proto::Reader;
use crate::nbt::skip_network_nbt;
use anyhow::{bail, Result};

#[derive(Debug, Clone, Copy)]
pub struct SlotItem {
    pub item_id: i32,
    pub count: i32,
}

/// A full slot including its exact wire encoding (handy for protocol replies) and decoded item.
#[derive(Debug, Clone, Default)]
pub struct SlotData {
    pub item: Option<SlotItem>,
    pub raw: Vec<u8>,
}

impl SlotData {
    pub fn empty() -> Self {
        Self { item: None, raw: vec![0] }
    }
    pub fn is_empty(&self) -> bool {
        self.item.is_none()
    }
    pub fn count(&self) -> i32 {
        self.item.map(|i| i.count).unwrap_or(0)
    }
    pub fn item_id(&self) -> i32 {
        self.item.map(|i| i.item_id).unwrap_or(-1)
    }
}

fn opt_string(r: &mut Reader) -> Result<()> {
    if r.bool()? {
        let _ = r.string()?;
    }
    Ok(())
}

fn array_len(r: &mut Reader) -> Result<usize> {
    let n = r.varint()?;
    if n < 0 || n > 4096 {
        bail!("bad array length {n}");
    }
    Ok(n as usize)
}

fn skip_effect_detail(r: &mut Reader, depth: usize) -> Result<()> {
    if depth > 8 {
        bail!("effect nesting");
    }
    let _amp = r.varint()?;
    let _duration = r.varint()?;
    let _ambient = r.bool()?;
    let _particles = r.bool()?;
    let _icon = r.bool()?;
    if r.bool()? {
        skip_effect_detail(r, depth + 1)?;
    }
    Ok(())
}

fn skip_firework_explosion(r: &mut Reader) -> Result<()> {
    let _shape = r.varint()?;
    for _ in 0..array_len(r)? {
        let _ = r.i32()?;
    }
    for _ in 0..array_len(r)? {
        let _ = r.i32()?;
    }
    let _trail = r.bool()?;
    let _twinkle = r.bool()?;
    Ok(())
}

fn skip_holder_sound(r: &mut Reader) -> Result<()> {
    let id = r.varint()?;
    if id == 0 {
        let _name = r.string()?;
        if r.bool()? {
            let _ = r.f32()?;
        }
    }
    Ok(())
}

fn skip_slot_inner(r: &mut Reader, depth: usize) -> Result<Option<SlotItem>> {
    if depth > 12 {
        bail!("slot nesting too deep");
    }
    let count = r.varint()?;
    if count <= 0 {
        return Ok(None);
    }
    let item_id = r.varint()?;
    // DataComponentPatch wire layout (1.21.1): added count, removed count, added entries,
    // removed component ids.
    let added = r.varint()?;
    if added < 0 || added > 256 {
        bail!("bad component count {added}");
    }
    let removed = r.varint()?;
    if removed < 0 || removed > 256 {
        bail!("bad removed component count {removed}");
    }
    for _ in 0..added {
        skip_component(r, depth)?;
    }
    for _ in 0..removed {
        let _ = r.varint()?;
    }
    Ok(Some(SlotItem { item_id, count }))
}

fn skip_component(r: &mut Reader, depth: usize) -> Result<()> {
    let ty = r.varint()?;
    match ty {
        0 => skip_network_nbt(r)?,                      // custom_data
        1 => { let _ = r.varint()?; }                   // max_stack_size
        2 => { let _ = r.varint()?; }                   // max_damage
        3 => { let _ = r.varint()?; }                   // damage
        4 => { let _ = r.bool()?; }                     // unbreakable
        5 => skip_network_nbt(r)?,                      // custom_name
        6 => skip_network_nbt(r)?,                      // item_name
        7 => {                                          // lore
            for _ in 0..array_len(r)? {
                if r.bool()? {
                    skip_network_nbt(r)?;
                }
            }
        }
        8 => { let _ = r.varint()?; }                   // rarity
        9 | 23 => {                                     // enchantments / stored_enchantments
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
            let _ = r.bool()?;
        }
        10 | 11 => {
            // can_place_on / can_break -> ItemBlockPredicate list; rare, unsupported.
            bail!("block predicate component not supported");
        }
        12 => {                                         // attribute_modifiers
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                let _ = r.string()?;
                let _ = r.f64()?;
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
            let _ = r.bool()?;
        }
        13 => { let _ = r.varint()?; }                  // custom_model_data
        14 | 15 | 17 | 21 => {}                         // unit components
        16 => { let _ = r.varint()?; }                  // repair_cost
        18 => { let _ = r.bool()?; }                    // glint override
        19 => skip_network_nbt(r)?,                     // intangible_projectile
        20 => {                                         // food
            let _ = r.varint()?;
            let _ = r.f32()?;
            let _ = r.bool()?;
            let _ = r.f32()?;
            let _ = skip_slot_inner(r, depth + 1)?;
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                let _ = r.f32()?;
            }
        }
        22 => bail!("tool component not supported"),
        24 => { let _ = r.i32()?; let _ = r.bool()?; }  // dyed_color
        25 => { let _ = r.i32()?; }                     // map_color
        26 => { let _ = r.varint()?; }                  // map_id
        27 => skip_network_nbt(r)?,                     // map_decorations
        28 => { let _ = r.varint()?; }                  // map_post_processing
        29 | 30 | 52 => {                               // charged_projectiles / bundle / container
            for _ in 0..array_len(r)? {
                let _ = skip_slot_inner(r, depth + 1)?;
            }
        }
        31 => {                                         // potion_contents
            if r.bool()? { let _ = r.varint()?; }
            if r.bool()? { let _ = r.i32()?; }
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                skip_effect_detail(r, 0)?;
            }
            opt_string(r)?;
        }
        32 => {                                         // suspicious_stew_effects
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
        }
        33 => {                                         // writable_book_content
            for _ in 0..array_len(r)? {
                let _ = r.string()?;
                opt_string(r)?;
            }
        }
        34 => {                                         // written_book_content
            let _ = r.string()?;
            opt_string(r)?;
            let _ = r.string()?;
            let _ = r.varint()?;
            for _ in 0..array_len(r)? {
                skip_network_nbt(r)?;
                if r.bool()? { skip_network_nbt(r)?; }
            }
            let _ = r.bool()?;
        }
        35 => {                                         // armor trim: material, pattern, show tooltip
            let _ = r.varint()?;
            let _ = r.varint()?;
            let _ = r.bool()?;
        }
        36 | 37 | 38 | 39 | 43 | 55 | 56 => skip_network_nbt(r)?,
        40 => { let _ = r.varint()?; }                  // instrument (goat horn): holder registry id
        41 => { let _ = r.varint()?; }                  // ominous_bottle_amplifier
        42 => {                                         // jukebox_playable: Either(holder id | song key) + show tooltip
            if r.bool()? {
                let _ = r.varint()?;
            } else {
                let _ = r.string()?;
            }
            let _ = r.bool()?;
        }
        44 => {                                         // lodestone_tracker
            if r.bool()? {
                let _ = r.string()?;
                let _ = r.i64()?;
            }
            let _ = r.bool()?;
        }
        45 => skip_firework_explosion(r)?,
        46 => {                                         // fireworks
            let _ = r.varint()?;
            for _ in 0..array_len(r)? {
                skip_firework_explosion(r)?;
            }
        }
        47 => {                                         // profile
            opt_string(r)?;
            if r.bool()? { let _ = r.uuid()?; }
            for _ in 0..array_len(r)? {
                let _ = r.string()?;
                let _ = r.string()?;
                opt_string(r)?;
            }
        }
        48 => { let _ = r.string()?; }                  // note_block_sound
        49 => {                                         // banner_patterns: layers of (pattern holder, dye colour)
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
        }
        50 => { let _ = r.varint()?; }                  // base_color
        51 => {                                         // pot_decorations
            for _ in 0..array_len(r)? { let _ = r.varint()?; }
        }
        53 => {                                         // block_state
            for _ in 0..array_len(r)? {
                let _ = r.string()?;
                let _ = r.string()?;
            }
        }
        54 => {                                         // bees
            for _ in 0..array_len(r)? {
                skip_network_nbt(r)?;
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
        }
        _ => bail!("unknown data component type {ty}"),
    }
    let _ = skip_holder_sound;
    Ok(())
}

pub fn read_slot(r: &mut Reader) -> Result<Option<SlotItem>> {
    skip_slot_inner(r, 0)
}

/// Reads a slot and also retains the exact bytes consumed from the packet.
pub fn read_slot_raw(r: &mut Reader) -> Result<SlotData> {
    let start = r.pos;
    let item = skip_slot_inner(r, 0)?;
    let raw = r.data[start..r.pos].to_vec();
    Ok(SlotData { item, raw })
}
