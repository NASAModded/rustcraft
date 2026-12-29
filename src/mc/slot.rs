//! 1.21.1 ItemStack ("Slot") decoding, including the data-component patch format.
//! We only need item id + count for the HUD/hotbar, but the component lists must be
//! consumed exactly to find the following slots in inventory packets.

use crate::mc::proto::Reader;
use crate::nbt::{component_text, parse_network_nbt, skip_network_nbt};
use anyhow::{bail, Result};

#[derive(Debug, Clone, Copy)]
pub struct SlotItem {
    pub item_id: i32,
    pub count: i32,
}

#[derive(Debug, Clone, Default)]
pub struct WrittenBook {
    pub title: String,
    pub author: String,
    pub generation: i32,
    pub pages: Vec<String>,
    pub resolved: bool,
}

#[derive(Debug, Clone)]
pub enum BookContent {
    Writable { pages: Vec<String> },
    Written(WrittenBook),
}

/// Decoded parts of the 1.21.1 data components the container/book/sign UIs care about.
#[derive(Debug, Clone, Default)]
pub struct SlotExtras {
    /// Plain-text custom item name (component 5), if any.
    pub custom_name: Option<String>,
    /// Writable/written book contents (components 33/34).
    pub book: Option<BookContent>,
    /// Number of banner layers for banner items (component 49).
    pub banner_layers: Option<usize>,
}

/// A full slot including its exact wire encoding (handy for protocol replies) and decoded item.
#[derive(Debug, Clone, Default)]
pub struct SlotData {
    pub item: Option<SlotItem>,
    pub raw: Vec<u8>,
    pub extras: SlotExtras,
}

impl SlotData {
    pub fn empty() -> Self {
        Self { item: None, raw: vec![0], extras: SlotExtras::default() }
    }
    pub fn custom_name(&self) -> Option<&str> {
        self.extras.custom_name.as_deref()
    }
    pub fn book(&self) -> Option<&BookContent> {
        self.extras.book.as_ref()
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

/// Skips a `RegistryEntryList` (holder set): either a tag (`0` + identifier) or a list
/// (`count + 1` followed by reference entries as raw registry ids).
fn skip_registry_entry_list(r: &mut Reader) -> Result<()> {
    let n = r.varint()?;
    if n == 0 {
        let _ = r.string()?;
    } else {
        if n < 0 || n > 65536 {
            bail!("bad registry entry list size {n}");
        }
        for _ in 0..(n - 1) {
            let _ = r.varint()?;
        }
    }
    Ok(())
}

fn skip_slot_inner(r: &mut Reader, depth: usize) -> Result<(Option<SlotItem>, SlotExtras)> {
    if depth > 12 {
        bail!("slot nesting too deep");
    }
    let count = r.varint()?;
    if count <= 0 {
        return Ok((None, SlotExtras::default()));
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
    let mut extras = SlotExtras::default();
    for _ in 0..added {
        skip_component(r, depth, &mut extras)?;
    }
    for _ in 0..removed {
        let _ = r.varint()?;
    }
    Ok((Some(SlotItem { item_id, count }), extras))
}

/// Skips a single component payload (used by trade offers' ComponentPredicate lists).
pub fn skip_component_payload(r: &mut Reader, depth: usize) -> Result<()> {
    let mut scratch = SlotExtras::default();
    skip_component(r, depth, &mut scratch)
}

fn skip_component(r: &mut Reader, depth: usize, extras: &mut SlotExtras) -> Result<()> {
    let ty = r.varint()?;
    match ty {
        0 => skip_network_nbt(r)?,                      // custom_data
        1 => { let _ = r.varint()?; }                   // max_stack_size
        2 => { let _ = r.varint()?; }                   // max_damage
        3 => { let _ = r.varint()?; }                   // damage
        4 => { let _ = r.bool()?; }                     // unbreakable
        5 => {
            // custom_name
            let n = parse_network_nbt(r)?;
            extras.custom_name = Some(crate::mc::status::strip_formatting(&component_text(&n)));
        }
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
            // can_place_on / can_break: list of BlockPredicate + showInTooltip flag.
            for _ in 0..array_len(r)? {
                if r.bool()? {
                    skip_registry_entry_list(r)?;
                }
                if r.bool()? {
                    // optional StatePredicate: list of property conditions
                    for _ in 0..array_len(r)? {
                        let _ = r.string()?; // property name
                        if r.bool()? {
                            let _ = r.string()?; // exact value
                        } else {
                            opt_string(r)?; // min
                            opt_string(r)?; // max
                        }
                    }
                }
                if r.bool()? {
                    skip_network_nbt(r)?; // NbtPredicate
                }
            }
            let _ = r.bool()?; // showInTooltip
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
        22 => {                                         // tool: rules, default speed, damage per block
            for _ in 0..array_len(r)? {
                skip_registry_entry_list(r)?;           // blocks
                if r.bool()? {
                    let _ = r.f32()?;                   // optional mining speed
                }
                if r.bool()? {
                    let _ = r.bool()?;                  // optional correctForDrops
                }
            }
            let _ = r.f32()?;                           // defaultMiningSpeed
            let _ = r.varint()?;                        // damagePerBlock
        }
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
            if r.bool()? { let _ = r.varint()?; }       // optional potion (registry entry)
            if r.bool()? { let _ = r.i32()?; }          // optional custom color
            for _ in 0..array_len(r)? {                 // custom effects
                let _ = r.varint()?;
                skip_effect_detail(r, 0)?;
            }
        }
        32 => {                                         // suspicious_stew_effects
            for _ in 0..array_len(r)? {
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
        }
        33 => {
            // writable_book_content
            let mut pages = Vec::new();
            for _ in 0..array_len(r)? {
                let page = r.string()?;
                opt_string(r)?;
                pages.push(page);
            }
            extras.book = Some(BookContent::Writable { pages });
        }
        34 => {
            // written_book_content
            let title = r.string()?;
            opt_string(r)?;
            let author = r.string()?;
            let generation = r.varint()?;
            let mut pages = Vec::new();
            for _ in 0..array_len(r)? {
                let page = parse_network_nbt(r)?;
                if r.bool()? {
                    skip_network_nbt(r)?;
                }
                pages.push(crate::mc::status::strip_formatting(&component_text(&page)));
            }
            let resolved = r.bool()?;
            extras.book = Some(BookContent::Written(WrittenBook {
                title: crate::mc::status::strip_formatting(&title),
                author: crate::mc::status::strip_formatting(&author),
                generation,
                pages,
                resolved,
            }));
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
        49 => {
            // banner_patterns: layers of (pattern holder, dye colour)
            let n = array_len(r)?;
            for _ in 0..n {
                let _ = r.varint()?;
                let _ = r.varint()?;
            }
            extras.banner_layers = Some(n);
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
    Ok(skip_slot_inner(r, 0)?.0)
}

/// Reads a slot and also retains the exact bytes consumed from the packet.
pub fn read_slot_raw(r: &mut Reader) -> Result<SlotData> {
    let start = r.pos;
    let (item, extras) = skip_slot_inner(r, 0)?;
    let raw = r.data[start..r.pos].to_vec();
    Ok(SlotData { item, raw, extras })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mc::proto::{Reader, Writer};

    #[test]
    fn skips_potion_contents_patch() {
        let mut w = Writer::new();
        // Slot 1: 1x potion with a potion_contents patch (component 31).
        w.varint(1).varint(999);
        w.varint(1).varint(0); // added = 1, removed = 0
        w.varint(31); // potion_contents
        w.bool(true).varint(1); // potion registry entry
        w.bool(false); // no custom colour
        w.varint(0); // no custom effects
        // Slot 2: empty. If potion_contents consumed too many bytes this reads garbage.
        w.varint(0);
        let bytes = w.into_inner();
        let mut r = Reader::new(&bytes);
        let a = read_slot_raw(&mut r).unwrap();
        assert_eq!(a.item.unwrap().item_id, 999);
        let b = read_slot_raw(&mut r).unwrap();
        assert!(b.is_empty());
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn skips_tool_and_block_predicate_components() {
        let mut w = Writer::new();
        // Slot 1: custom tool component (22) with one rule.
        w.varint(1).varint(1000).varint(1).varint(0);
        w.varint(22);
        w.varint(1); // one rule
        w.varint(2).varint(5); // entry list: one block (raw id 5)
        w.bool(true).f32(4.0); // optional speed
        w.bool(false); // optional correctForDrops
        w.f32(1.0); // defaultMiningSpeed
        w.varint(1); // damagePerBlock
        // Slot 2: can_place_on (10) with one tag-based predicate.
        w.varint(1).varint(1001).varint(1).varint(0);
        w.varint(10);
        w.varint(1); // one predicate
        w.bool(true).varint(0).string("minecraft:stone"); // blocks: tag
        w.bool(false); // no state predicate
        w.bool(false); // no nbt predicate
        w.bool(false); // showInTooltip
        // Slot 3: empty.
        w.varint(0);
        let bytes = w.into_inner();
        let mut r = Reader::new(&bytes);
        assert_eq!(read_slot_raw(&mut r).unwrap().item.unwrap().item_id, 1000);
        assert_eq!(read_slot_raw(&mut r).unwrap().item.unwrap().item_id, 1001);
        assert!(read_slot_raw(&mut r).unwrap().is_empty());
        assert_eq!(r.remaining(), 0);
    }
}
