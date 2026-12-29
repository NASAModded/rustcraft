//! 1.21.1 recipe sync (`update_recipes`) parsing.
//!
//! Only stonecutting recipes are retained (for the stonecutter screen); every serializer in
//! the 1.21.1 recipe registry is decoded/skipped so the packet stream stays in sync.

use crate::mc::proto::Reader;
use crate::mc::slot::{read_slot, read_slot_raw, SlotData};
use anyhow::{bail, Result};

#[derive(Debug, Clone)]
pub struct StonecuttingRecipe {
    pub id: String,
    /// Item ids accepted by the ingredient (ingredient packet list resolved server-side).
    pub ingredient_items: Vec<i32>,
    /// Result stack (icon/count; raw slot encoding retained).
    pub result: SlotData,
}

fn read_ingredient(r: &mut Reader) -> Result<Vec<i32>> {
    let n = r.varint()?;
    if n < 0 || n > 4096 {
        bail!("bad ingredient size {n}");
    }
    let mut items = Vec::new();
    for _ in 0..n {
        if let Some(it) = read_slot(r)? {
            items.push(it.item_id);
        }
    }
    Ok(items)
}

fn skip_ingredient(r: &mut Reader) -> Result<()> {
    read_ingredient(r).map(|_| ())
}

fn parse_recipe(r: &mut Reader, id: &str) -> Result<Option<StonecuttingRecipe>> {
    let serializer = r.varint()?;
    match serializer {
        0 => {
            // crafting_shaped
            let _group = r.string()?;
            let _cat = r.varint()?;
            let w = r.varint()?;
            let h = r.varint()?;
            if !(0..=64).contains(&w) || !(0..=64).contains(&h) {
                bail!("bad shaped recipe size {w}x{h}");
            }
            for _ in 0..(w as i64 * h as i64) {
                skip_ingredient(r)?;
            }
            let _ = read_slot(r)?;
            let _ = r.bool()?;
            Ok(None)
        }
        1 => {
            // crafting_shapeless
            let _ = r.string()?;
            let _ = r.varint()?;
            let n = r.varint()?;
            if !(0..=1024).contains(&n) {
                bail!("bad shapeless ingredient count {n}");
            }
            for _ in 0..n {
                skip_ingredient(r)?;
            }
            let _ = read_slot(r)?;
            Ok(None)
        }
        2..=14 | 22 => {
            // special recipes (incl. decorated pot): only the crafting category
            let _cat = r.varint()?;
            Ok(None)
        }
        15..=18 => {
            // smelting / blasting / smoking / campfire_cooking
            let _ = r.string()?;
            let _cat = r.varint()?;
            skip_ingredient(r)?;
            let _ = read_slot(r)?;
            let _exp = r.f32()?;
            let _time = r.varint()?;
            Ok(None)
        }
        19 => {
            // stonecutting
            let _group = r.string()?;
            let ingredient_items = read_ingredient(r)?;
            let result = read_slot_raw(r)?;
            Ok(Some(StonecuttingRecipe { id: id.to_string(), ingredient_items, result }))
        }
        20 => {
            // smithing_transform
            skip_ingredient(r)?;
            skip_ingredient(r)?;
            skip_ingredient(r)?;
            let _ = read_slot(r)?;
            Ok(None)
        }
        21 => {
            // smithing_trim
            skip_ingredient(r)?;
            skip_ingredient(r)?;
            skip_ingredient(r)?;
            Ok(None)
        }
        other => bail!("unknown recipe serializer id {other}"),
    }
}

/// Parses `update_recipes` (0x77): a list of (identifier, recipe) entries.
pub fn parse_update_recipes(data: &[u8]) -> Result<Vec<StonecuttingRecipe>> {
    let mut r = Reader::new(data);
    let n = r.varint()?;
    if n < 0 || n > 200_000 {
        bail!("bad recipe count {n}");
    }
    let mut out = Vec::new();
    for _ in 0..n {
        let id = r.string()?;
        if let Some(rec) = parse_recipe(&mut r, &id)? {
            out.push(rec);
        }
    }
    Ok(out)
}

/// Stable sort key matching vanilla `ItemStack.getTranslationKey()` for stonecutter results.
pub fn result_translation_key(registry: &crate::world::registry::Registry, item_id: i32) -> String {
    let name = registry.item_name(item_id);
    if registry.block_index.contains_key(name) {
        format!("block.minecraft.{name}")
    } else {
        format!("item.minecraft.{name}")
    }
}

/// Indices into `recipes` (in sync order) of stonecutting recipes matching `input_item`, in
/// the order vanilla's `RecipeManager.getAllMatches` returns them (sorted by result key).
pub fn available_stonecutting(
    recipes: &[StonecuttingRecipe],
    registry: &crate::world::registry::Registry,
    input_item: Option<i32>,
) -> Vec<usize> {
    let Some(item) = input_item else { return Vec::new() };
    let mut idx: Vec<usize> = recipes
        .iter()
        .enumerate()
        .filter(|(_, rec)| rec.ingredient_items.contains(&item))
        .map(|(i, _)| i)
        .collect();
    idx.sort_by_key(|&i| result_translation_key(registry, recipes[i].result.item_id()));
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mc::proto::Writer;

    #[test]
    fn parses_stonecutting_and_skips_other_recipes() {
        let mut w = Writer::new();
        w.varint(2);
        // shapeless recipe: group "", category 0, 1 ingredient [item 2 x1], result [item 3 x1]
        w.string("minecraft:planks");
        w.varint(1).string("").varint(0).varint(1).varint(1);
        w.varint(1).varint(2).varint(0).varint(0);
        w.varint(1).varint(3).varint(0).varint(0);
        // stonecutting: group "", ingredient [item 10 x1, item 11 x1], result [item 20 x2]
        w.string("minecraft:stone_slab_from_stone_stonecutting");
        w.varint(19).string("").varint(2);
        w.varint(1).varint(10).varint(0).varint(0).varint(1).varint(11).varint(0).varint(0);
        w.varint(2).varint(20).varint(0).varint(0);
        let recs = parse_update_recipes(&w.buf).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].id, "minecraft:stone_slab_from_stone_stonecutting");
        assert_eq!(recs[0].ingredient_items, vec![10, 11]);
        assert_eq!(recs[0].result.item_id(), 20);
        assert_eq!(recs[0].result.count(), 2);
    }

    #[test]
    fn rejects_unknown_serializer() {
        let mut w = Writer::new();
        w.varint(1).string("minecraft:x").varint(99);
        assert!(parse_update_recipes(&w.buf).is_err());
    }
}
