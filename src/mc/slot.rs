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
/// Vanilla 1.21.1 potion colours indexed by potion registry protocol id.
const POTION_COLORS: [[u8; 3]; 46] = [
    [0x38, 0x5d, 0xc6], [0x38, 0x5d, 0xc6], [0x38, 0x5d, 0xc6], [0x00, 0xb0, 0x0f],
    [0x1f, 0x1f, 0xa1], [0x1f, 0x1f, 0xa1], [0x6e, 0x75, 0x7f], [0x6e, 0x75, 0x7f],
    [0xa2, 0xbd, 0x9f], [0xa2, 0xbd, 0x9f], [0xa2, 0xbd, 0x9f], [0x7d, 0x92, 0x4f],
    [0x7d, 0x92, 0x4f], [0x7c, 0xaf, 0xc6], [0x7c, 0xaf, 0xc6], [0x7c, 0xaf, 0xc6],
    [0x5a, 0x6c, 0x81], [0x5a, 0x6c, 0x81], [0x5a, 0x6c, 0x81], [0x75, 0x63, 0x83],
    [0x75, 0x63, 0x83], [0x75, 0x63, 0x83], [0xb3, 0xcc, 0x1f], [0xb3, 0xcc, 0x1f],
    [0xf8, 0x24, 0x23], [0xf8, 0x24, 0x23], [0x43, 0x0a, 0x09], [0x43, 0x0a, 0x09],
    [0x4e, 0x93, 0x31], [0x4e, 0x93, 0x31], [0x4e, 0x93, 0x31], [0xcd, 0x5c, 0xab],
    [0xcd, 0x5c, 0xab], [0xcd, 0x5c, 0xab], [0x93, 0x24, 0x23], [0x93, 0x24, 0x23],
    [0x93, 0x24, 0x23], [0x48, 0x4d, 0x48], [0x48, 0x4d, 0x48], [0x23, 0x08, 0x3f],
    [0x84, 0x35, 0x1f], [0x84, 0x35, 0x1f], [0x6b, 0x4f, 0xd0], [0x78, 0x69, 0x5a],
    [0x99, 0xe5, 0x10], [0x8c, 0xa4, 0x66],
];

pub fn potion_color_by_id(raw_id: i32) -> Option<[u8; 3]> {
    // Optional holders are encoded with a +1 bias (0 = absent/direct); accept the raw id too so
    // both registry references and legacy encodings resolve.
    let id = if raw_id >= 0 && (raw_id as usize) < POTION_COLORS.len() {
        raw_id as usize
    } else if raw_id > 0 && ((raw_id - 1) as usize) < POTION_COLORS.len() {
        (raw_id - 1) as usize
    } else {
        return None;
    };
    Some(POTION_COLORS[id])
}

#[derive(Debug, Clone, Default)]
pub struct SlotExtras {
    /// Plain-text custom item name (component 5), if any.
    pub custom_name: Option<String>,
    /// Writable/written book contents (components 33/34).
    pub book: Option<BookContent>,
    /// Number of banner layers for banner items (component 49).
    pub banner_layers: Option<usize>,
    /// Banner layers as (pattern registry id, dye colour id).
    pub banner_patterns: Vec<(i32, i32)>,
    /// Item has enchantments (components 9/23) or a forced glint override (component 18).
    pub has_enchantments: bool,
    pub glint_override: Option<bool>,
    /// Leather armour dye (component 24).
    pub dyed_color: Option<[u8; 3]>,
    /// Potion registry id and custom liquid colour (component 31).
    pub potion_id: Option<i32>,
    pub potion_color: Option<[u8; 3]>,
    /// Tipped arrow / banner base colour index (component 50).
    pub base_color: Option<i32>,
    /// Armour trim material + pattern registry ids (component 35).
    pub trim: Option<(i32, i32)>,
    pub map_id: Option<i32>,
    pub damage: Option<i32>,
}

impl SlotExtras {
    pub fn glint(&self) -> bool {
        self.glint_override.unwrap_or(self.has_enchantments)
    }

    /// Liquid colour for potions/splash/lingering potions/tipped arrows.
    pub fn potion_rgb(&self) -> Option<[u8; 3]> {
        self.potion_color.or_else(|| self.potion_id.and_then(potion_color_by_id))
    }

    /// Compact key of the properties that affect how a stack is rendered.
    pub fn visual_key(&self) -> (bool, Option<[u8; 3]>, Option<[u8; 3]>, Option<i32>) {
        (self.glint(), self.dyed_color, self.potion_rgb(), self.base_color)
    }

    /// Colour multiplied into layer0 of the item model (potion liquid, dyed leather, tipped arrow).
    pub fn layer0_tint_for(&self, item_name: &str) -> Option<[u8; 3]> {
        if matches!(item_name, "potion" | "splash_potion" | "lingering_potion" | "tipped_arrow") {
            return Some(self.potion_rgb().unwrap_or([0x38, 0x5d, 0xc6]));
        }
        if matches!(item_name, "leather_helmet" | "leather_chestplate" | "leather_leggings" | "leather_boots") {
            return Some(self.dyed_color.unwrap_or([0xa0, 0x65, 0x40]));
        }
        None
    }

    /// Cache key for the rendered 32×32 icon / item-atlas tile of a stack.
    pub fn icon_cache_key(&self, item_name: &str) -> String {
        let tint = self.layer0_tint_for(item_name);
        let glint = self.glint();
        if tint.is_none() && !glint {
            return item_name.to_string();
        }
        let t = tint.unwrap_or([0, 0, 0]);
        format!("{}#{:02x}{:02x}{:02x}:{}", item_name, t[0], t[1], t[2], glint as u8)
    }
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
        3 => { extras.damage = Some(r.varint()?); }       // damage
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
            let n = array_len(r)?;
            if n > 0 {
                extras.has_enchantments = true;
            }
            for _ in 0..n {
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
        18 => { extras.glint_override = Some(r.bool()?); } // glint override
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
        24 => {                                         // dyed_color
            let c = r.i32()?;
            let _ = r.bool()?;
            extras.dyed_color = Some([((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8]);
        }
        25 => { let _ = r.i32()?; }                     // map_color
        26 => { extras.map_id = Some(r.i32()?); }       // map_id
        27 => skip_network_nbt(r)?,                     // map_decorations
        28 => { let _ = r.varint()?; }                  // map_post_processing
        29 | 30 | 52 => {                               // charged_projectiles / bundle / container
            for _ in 0..array_len(r)? {
                let _ = skip_slot_inner(r, depth + 1)?;
            }
        }
        31 => {                                         // potion_contents
            if r.bool()? {
                extras.potion_id = Some(r.varint()?);
            }
            if r.bool()? {
                let c = r.i32()?;
                extras.potion_color = Some([((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8]);
            }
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
            let mat = r.varint()?;
            let pat = r.varint()?;
            let _ = r.bool()?;
            extras.trim = Some((mat, pat));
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
            extras.banner_patterns.clear();
            for _ in 0..n {
                let pat = r.varint()?;
                let color = r.varint()?;
                extras.banner_patterns.push((pat, color));
            }
            extras.banner_layers = Some(n);
        }
        50 => { extras.base_color = Some(r.varint()?); } // base_color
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
