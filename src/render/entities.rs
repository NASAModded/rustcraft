//! Non-player entity definitions and meshes: dropped item stacks and held items (block cubes
//! from the block atlas, item sprites from the dynamic item atlas), the mob definition table
//! (vanilla 1.21.1 model layers, texture paths, render scales), armor material lookup and the
//! item-sprite view model.

use crate::render::HandBlockMesh;
use crate::world::assets::Assets;
use crate::world::mesh::{MeshData, Vertex, FLAG_ITEM_ATLAS};
use crate::world::registry::Registry;

/// One mob kind rendered with its exact vanilla 1.21.1 model (see `render/vmodel.rs` + `poses.rs`).
#[derive(Debug)]
pub struct MobDef {
    /// Entity-type registry name.
    pub entity: &'static str,
    /// Texture path relative to `assets/minecraft/`.
    pub texture: &'static str,
    /// Optional second (overlay) texture layer, e.g. sheep wool; empty when unused.
    pub overlay_texture: &'static str,
    /// Vanilla model layer key (`"cow#main"`, `"zombie#main"`, ...) or a variant placeholder
    /// resolved by `poses::mob_layer` (`"pufferfish#main"`, `"tropical_fish#main"`, `"boat"`).
    pub layer: &'static str,
    /// Overlay model layer rendered with `overlay_texture` (e.g. `"sheep#fur"`).
    pub overlay_layer: &'static str,
    /// Collision box width/height in blocks (used for targeting and culling).
    pub width: f32,
    pub height: f32,
    /// Vanilla renderer scale multiplier (cat 0.8, husk 1.0625, giant 6, wither 2, ...).
    pub scale: f32,
    /// Extra yaw offset in degrees applied by the vanilla renderer (shulker +180, boats -90).
    pub yaw_off: f32,
    /// World-space vertical render offset in blocks (vehicles sit 0.375 above their position).
    pub y_offset: f32,
    /// `FLAG_GROUND_ZERO`: the model rests on y=0 instead of the living-entity 1.501 ground.
    pub flags: u8,
    /// Layer-id prefix for the vanilla armor layers (`<prefix>#outer_armor` / `#inner_armor`);
    /// empty when the mob cannot wear armor.
    pub armor_prefix: &'static str,
}

pub const FLAG_GROUND_ZERO: u8 = 1;

const fn md(entity: &'static str, texture: &'static str, layer: &'static str, width: f32, height: f32) -> MobDef {
    MobDef {
        entity,
        texture,
        overlay_texture: "",
        layer,
        overlay_layer: "",
        width,
        height,
        scale: 1.0,
        yaw_off: 0.0,
        y_offset: 0.0,
        flags: 0,
        armor_prefix: "",
    }
}
const fn with_armor(mut d: MobDef, prefix: &'static str) -> MobDef {
    d.armor_prefix = prefix;
    d
}
const fn with_overlay(mut d: MobDef, layer: &'static str, texture: &'static str) -> MobDef {
    d.overlay_layer = layer;
    d.overlay_texture = texture;
    d
}
const fn mds(entity: &'static str, texture: &'static str, layer: &'static str, width: f32, height: f32, scale: f32) -> MobDef {
    let mut d = md(entity, texture, layer, width, height);
    d.scale = scale;
    d
}
const fn mdas(entity: &'static str, texture: &'static str, layer: &'static str, width: f32, height: f32, scale: f32, armor: &'static str) -> MobDef {
    let mut d = md(entity, texture, layer, width, height);
    d.scale = scale;
    d.armor_prefix = armor;
    d
}
const fn mdo(entity: &'static str, texture: &'static str, layer: &'static str, width: f32, height: f32, yaw_off: f32) -> MobDef {
    let mut d = md(entity, texture, layer, width, height);
    d.yaw_off = yaw_off;
    d
}
const fn mdv(entity: &'static str, texture: &'static str, layer: &'static str, yaw_off: f32) -> MobDef {
    let mut d = md(entity, texture, layer, 0.98, 0.7);
    d.yaw_off = yaw_off;
    d.y_offset = 0.375;
    d.flags = FLAG_GROUND_ZERO;
    d
}

const SHEEP: MobDef = MobDef {
    entity: "minecraft:sheep",
    texture: "textures/entity/sheep/sheep.png",
    overlay_texture: "textures/entity/sheep/sheep_fur.png",
    layer: "sheep#main",
    overlay_layer: "sheep#fur",
    width: 0.9,
    height: 1.3,
    scale: 1.0,
    yaw_off: 0.0,
    y_offset: 0.0,
    flags: 0,
    armor_prefix: "",
};

/// Mobs with models (exact vanilla layers) and their vanilla renderer scales.
pub const MOB_DEFS: &[MobDef] = &[
    // ================= humanoids =================
    with_armor(md("minecraft:zombie", "textures/entity/zombie/zombie.png", "zombie#main", 0.6, 1.95), "zombie"),
    mdas("minecraft:husk", "textures/entity/zombie/husk.png", "husk#main", 0.6, 1.95, 1.0625, "husk"),
    with_armor(md("minecraft:drowned", "textures/entity/zombie/drowned.png", "drowned#main", 0.6, 1.95), "drowned"),
    mdas("minecraft:giant", "textures/entity/zombie/zombie.png", "giant#main", 3.6, 12.0, 6.0, "giant"),
    with_armor(md("minecraft:armor_stand", "textures/entity/armorstand/wood.png", "armor_stand#main", 0.5, 1.975), "armor_stand"),
    with_armor(md("minecraft:zombified_piglin", "textures/entity/piglin/zombified_piglin.png", "zombified_piglin#main", 0.6, 1.95), "zombified_piglin"),
    with_armor(md("minecraft:piglin", "textures/entity/piglin/piglin.png", "piglin#main", 0.6, 1.95), "piglin"),
    with_armor(md("minecraft:piglin_brute", "textures/entity/piglin/piglin_brute.png", "piglin_brute#main", 0.6, 1.95), "piglin_brute"),
    with_armor(md("minecraft:skeleton", "textures/entity/skeleton/skeleton.png", "skeleton#main", 0.6, 1.99), "skeleton"),
    with_armor(md("minecraft:stray", "textures/entity/skeleton/stray.png", "stray#main", 0.6, 1.99), "stray"),
    mdas("minecraft:wither_skeleton", "textures/entity/skeleton/wither_skeleton.png", "wither_skeleton#main", 0.7, 2.4, 1.2, "wither_skeleton"),
    with_armor(md("minecraft:bogged", "textures/entity/skeleton/bogged.png", "bogged#main", 0.6, 1.99), "bogged"),
    md("minecraft:enderman", "textures/entity/enderman/enderman.png", "enderman#main", 0.6, 2.9),
    // ================= villagers & illagers =================
    mds("minecraft:villager", "textures/entity/villager/villager.png", "villager#main", 0.6, 1.95, 0.9375),
    with_armor(md("minecraft:zombie_villager", "textures/entity/zombie_villager/zombie_villager.png", "zombie_villager#main", 0.6, 1.95), "zombie_villager"),
    mds("minecraft:wandering_trader", "textures/entity/wandering_trader.png", "wandering_trader#main", 0.6, 1.95, 0.9375),
    mds("minecraft:pillager", "textures/entity/illager/pillager.png", "pillager#main", 0.6, 1.95, 0.9375),
    mds("minecraft:vindicator", "textures/entity/illager/vindicator.png", "vindicator#main", 0.6, 1.95, 0.9375),
    mds("minecraft:evoker", "textures/entity/illager/evoker.png", "evoker#main", 0.6, 1.95, 0.9375),
    mds("minecraft:illusioner", "textures/entity/illager/illusioner.png", "illusioner#main", 0.6, 1.95, 0.9375),
    mds("minecraft:witch", "textures/entity/witch.png", "witch#main", 0.6, 1.95, 0.9375),
    md("minecraft:vex", "textures/entity/illager/vex.png", "vex#main", 0.4, 0.8),
    md("minecraft:iron_golem", "textures/entity/iron_golem/iron_golem.png", "iron_golem#main", 1.4, 2.7),
    md("minecraft:snow_golem", "textures/entity/snow_golem.png", "snow_golem#main", 0.7, 1.9),
    // ================= creepers / nether =================
    md("minecraft:creeper", "textures/entity/creeper/creeper.png", "creeper#main", 0.6, 1.7),
    mds("minecraft:ghast", "textures/entity/ghast/ghast.png", "ghast#main", 4.0, 4.0, 4.5),
    md("minecraft:blaze", "textures/entity/blaze.png", "blaze#main", 0.6, 1.8),
    md("minecraft:hoglin", "textures/entity/hoglin/hoglin.png", "hoglin#main", 1.396, 1.4),
    md("minecraft:zoglin", "textures/entity/hoglin/zoglin.png", "zoglin#main", 1.396, 1.4),
    // ================= quadrupeds / farm =================
    md("minecraft:pig", "textures/entity/pig/pig.png", "pig#main", 0.9, 0.9),
    md("minecraft:cow", "textures/entity/cow/cow.png", "cow#main", 0.9, 1.4),
    md("minecraft:mooshroom", "textures/entity/cow/red_mooshroom.png", "mooshroom#main", 0.9, 1.4),
    SHEEP,
    md("minecraft:goat", "textures/entity/goat/goat.png", "goat#main", 0.9, 1.3),
    md("minecraft:panda", "textures/entity/panda/panda.png", "panda#main", 1.3, 1.25),
    mds("minecraft:polar_bear", "textures/entity/bear/polarbear.png", "polar_bear#main", 1.4, 1.4, 1.2),
    md("minecraft:wolf", "textures/entity/wolf/wolf.png", "wolf#main", 0.6, 0.85),
    mds("minecraft:cat", "textures/entity/cat/tabby.png", "cat#main", 0.6, 0.7, 0.8),
    md("minecraft:ocelot", "textures/entity/cat/ocelot.png", "ocelot#main", 0.6, 0.7),
    md("minecraft:fox", "textures/entity/fox/fox.png", "fox#main", 0.6, 0.7),
    md("minecraft:rabbit", "textures/entity/rabbit/brown.png", "rabbit#main", 0.4, 0.5),
    md("minecraft:frog", "textures/entity/frog/temperate_frog.png", "frog#main", 0.5, 0.5),
    md("minecraft:camel", "textures/entity/camel/camel.png", "camel#main", 1.7, 2.375),
    md("minecraft:sniffer", "textures/entity/sniffer/sniffer.png", "sniffer#main", 1.9, 1.75),
    md("minecraft:armadillo", "textures/entity/armadillo.png", "armadillo#main", 0.7, 0.65),
    // ================= horse family =================
    mds("minecraft:horse", "textures/entity/horse/horse_brown.png", "horse#main", 1.4, 1.6, 1.1),
    mds("minecraft:donkey", "textures/entity/horse/donkey.png", "donkey#main", 1.4, 1.5, 0.87),
    mds("minecraft:mule", "textures/entity/horse/mule.png", "mule#main", 1.4, 1.6, 0.92),
    md("minecraft:skeleton_horse", "textures/entity/horse/horse_skeleton.png", "skeleton_horse#main", 1.4, 1.6),
    md("minecraft:zombie_horse", "textures/entity/horse/horse_zombie.png", "zombie_horse#main", 1.4, 1.6),
    md("minecraft:llama", "textures/entity/llama/white.png", "llama#main", 0.9, 1.87),
    md("minecraft:trader_llama", "textures/entity/llama/creamy.png", "trader_llama#main", 0.9, 1.87),
    // ================= birds / flying =================
    md("minecraft:chicken", "textures/entity/chicken.png", "chicken#main", 0.4, 0.7),
    md("minecraft:parrot", "textures/entity/parrot/parrot_red_blue.png", "parrot#main", 0.5, 0.9),
    md("minecraft:bat", "textures/entity/bat.png", "bat#main", 0.5, 0.9),
    md("minecraft:bee", "textures/entity/bee/bee.png", "bee#main", 0.7, 0.6),
    md("minecraft:allay", "textures/entity/allay/allay.png", "allay#main", 0.35, 0.6),
    md("minecraft:phantom", "textures/entity/phantom.png", "phantom#main", 0.9, 0.5),
    with_overlay(
        md("minecraft:breeze", "textures/entity/breeze/breeze.png", "breeze#main", 0.6, 1.77),
        "breeze_wind#main",
        "textures/entity/breeze/breeze_wind.png",
    ),
    // ================= arthropods =================
    md("minecraft:spider", "textures/entity/spider/spider.png", "spider#main", 1.4, 0.9),
    mds("minecraft:cave_spider", "textures/entity/spider/cave_spider.png", "cave_spider#main", 0.7, 0.5, 0.7),
    md("minecraft:silverfish", "textures/entity/silverfish.png", "silverfish#main", 0.4, 0.3),
    md("minecraft:endermite", "textures/entity/endermite.png", "endermite#main", 0.4, 0.3),
    // ================= slimes & guardians =================
    md("minecraft:slime", "textures/entity/slime/slime.png", "slime#main", 0.52, 0.52),
    md("minecraft:magma_cube", "textures/entity/slime/magmacube.png", "magma_cube#main", 0.52, 0.52),
    md("minecraft:guardian", "textures/entity/guardian.png", "guardian#main", 0.85, 0.85),
    mds("minecraft:elder_guardian", "textures/entity/guardian_elder.png", "elder_guardian#main", 1.9975, 0.998, 2.35),
    mdo("minecraft:shulker", "textures/entity/shulker/shulker.png", "shulker#main", 1.0, 1.0, 180.0),
    // ================= ocean =================
    md("minecraft:squid", "textures/entity/squid/squid.png", "squid#main", 0.8, 0.8),
    md("minecraft:glow_squid", "textures/entity/squid/glow_squid.png", "glow_squid#main", 0.8, 0.8),
    md("minecraft:dolphin", "textures/entity/dolphin.png", "dolphin#main", 0.9, 0.6),
    md("minecraft:cod", "textures/entity/fish/cod.png", "cod#main", 0.5, 0.3),
    md("minecraft:salmon", "textures/entity/fish/salmon.png", "salmon#main", 0.7, 0.4),
    md("minecraft:pufferfish", "textures/entity/fish/pufferfish.png", "pufferfish#main", 0.7, 0.7),
    md("minecraft:tropical_fish", "textures/entity/fish/tropical_a.png", "tropical_fish#main", 0.5, 0.4),
    md("minecraft:tadpole", "textures/entity/tadpole/tadpole.png", "tadpole#main", 0.3, 0.3),
    md("minecraft:axolotl", "textures/entity/axolotl/axolotl_wild.png", "axolotl#main", 0.75, 0.42),
    md("minecraft:turtle", "textures/entity/turtle/big_sea_turtle.png", "turtle#main", 1.2, 0.4),
    // ================= nether / bosses =================
    md("minecraft:strider", "textures/entity/strider/strider.png", "strider#main", 0.9, 1.7),
    md("minecraft:ravager", "textures/entity/illager/ravager.png", "ravager#main", 1.95, 2.2),
    md("minecraft:warden", "textures/entity/warden/warden.png", "warden#main", 0.9, 2.9),
    mds("minecraft:wither", "textures/entity/wither/wither.png", "wither#main", 0.9, 3.5, 2.0),
    md("minecraft:ender_dragon", "textures/entity/enderdragon/dragon.png", "ender_dragon#main", 16.0, 8.0),
    // ================= vehicles =================
    mdv("minecraft:minecart", "textures/entity/minecart.png", "minecart#main", 0.0),
    mdv("minecraft:chest_minecart", "textures/entity/minecart.png", "chest_minecart#main", 0.0),
    mdv("minecraft:furnace_minecart", "textures/entity/minecart.png", "furnace_minecart#main", 0.0),
    mdv("minecraft:tnt_minecart", "textures/entity/minecart.png", "tnt_minecart#main", 0.0),
    mdv("minecraft:hopper_minecart", "textures/entity/minecart.png", "hopper_minecart#main", 0.0),
    mdv("minecraft:spawner_minecart", "textures/entity/minecart.png", "spawner_minecart#main", 0.0),
    mdv("minecraft:command_block_minecart", "textures/entity/minecart.png", "command_block_minecart#main", 0.0),
    mdv("minecraft:boat", "textures/entity/boat/oak.png", "boat", 90.0),
    mdv("minecraft:chest_boat", "textures/entity/chest_boat/oak.png", "chest_boat", 90.0),
];

pub fn mob_def(entity: &str) -> Option<(u16, &'static MobDef)> {
    MOB_DEFS.iter().enumerate().find(|(_, d)| d.entity == entity).map(|(i, d)| (i as u16, d))
}

/// Mobs whose texture is composited at runtime from several layers (villager / zombie villager:
/// base + biome type clothing + profession outfit).
pub fn is_villager_type(entity: &str) -> Option<bool> {
    match entity {
        "minecraft:villager" => Some(false),
        "minecraft:zombie_villager" => Some(true),
        _ => None,
    }
}

/// Entity-type names rendered as billboard item sprites (projectiles, experience orbs, ...),
/// mapped to the item whose icon is drawn.
pub fn projectile_item(entity: &str) -> Option<&'static str> {
    Some(match entity {
        "minecraft:arrow" | "minecraft:spectral_arrow" | "minecraft:tipped_arrow" => "arrow",
        "minecraft:snowball" => "snowball",
        "minecraft:egg" => "egg",
        "minecraft:ender_pearl" => "ender_pearl",
        "minecraft:eye_of_ender" => "ender_eye",
        "minecraft:experience_bottle" => "experience_bottle",
        "minecraft:potion" | "minecraft:splash_potion" | "minecraft:lingering_potion" => "splash_potion",
        "minecraft:trident" => "trident",
        "minecraft:firework_rocket" => "firework_rocket",
        "minecraft:fireball" | "minecraft:small_fireball" | "minecraft:dragon_fireball" => "fire_charge",
        "minecraft:wind_charge" => "wind_charge",
        "minecraft:experience_orb" => "experience_bottle",
        _ => return None,
    })
}

/// Entity bounding box (feet at x,y,z) for targeting and culling.
pub fn entity_bounds(type_name: &str, x: f64, y: f64, z: f64, size: f32) -> ([f32; 3], [f32; 3]) {
    if let Some((_, def)) = mob_def(type_name) {
        if matches!(def.layer, "slime#main" | "magma_cube#main") {
            let s = (0.5202 * size.max(1.0)) as f32;
            let h = s;
            return ([x as f32 - s * 0.5, y as f32, z as f32 - s * 0.5], [x as f32 + s * 0.5, y as f32 + h, z as f32 + s * 0.5]);
        }
        let hw = def.width * 0.5;
        return ([x as f32 - hw, y as f32, z as f32 - hw], [x as f32 + hw, y as f32 + def.height, z as f32 + hw]);
    }
    if type_name == "minecraft:item" || projectile_item(type_name).is_some() || type_name == "minecraft:experience_orb" {
        return ([x as f32 - 0.15, y as f32, z as f32 - 0.15], [x as f32 + 0.15, y as f32 + 0.3, z as f32 + 0.15]);
    }
    ([x as f32 - 0.3, y as f32, z as f32 - 0.3], [x as f32 + 0.3, y as f32 + 1.8, z as f32 + 0.3])
}

/// Armor materials in the order used by armor layer textures (`models/armor/<mat>_layer_N.png`).
pub const ARMOR_MATS: [&str; 7] = ["leather", "chainmail", "iron", "diamond", "gold", "netherite", "turtle"];
pub const ARMOR_SKIN_BASE: u128 = 0x4152_4D00_0000_0000;

pub fn armor_skin_id(mat: u8, layer0: u8) -> u128 {
    ARMOR_SKIN_BASE | ((mat as u128) << 4) | (layer0 as u128)
}

/// Skin id for armor layer textures uploaded at their native 64x32 layout (used by the vanilla
/// mob armor models; the player/first-person pipeline uses the 64x64-normalised ids above).
pub const ARMOR_V_SKIN_BASE: u128 = 0x4152_5600_0000_0000;
pub fn armor_skin_id_v(mat: u8, layer0: u8) -> u128 {
    ARMOR_V_SKIN_BASE | ((mat as u128) << 4) | (layer0 as u128)
}

pub fn armor_layer_texture(mat: u8, layer0: u8) -> String {
    format!("textures/models/armor/{}_layer_{}.png", ARMOR_MATS.get(mat as usize).copied().unwrap_or("iron"), layer0 + 1)
}

/// Maps an armor item name (`diamond_chestplate`, `golden_boots`, `turtle_helmet`, `chainmail_leggings`)
/// to its armor material index.
pub fn armor_material(item_name: &str) -> Option<u8> {
    let base = item_name.strip_suffix("_helmet").or_else(|| item_name.strip_suffix("_chestplate")).or_else(|| item_name.strip_suffix("_leggings")).or_else(|| item_name.strip_suffix("_boots"))?;
    let mat = if base == "golden" {
        "gold"
    } else {
        base
    };
    ARMOR_MATS.iter().position(|m| *m == mat).map(|i| i as u8)
}

/// Reserved skin-texture ids for mob textures (far above any real player UUID range used in
/// practice; the renderer keys uploaded textures by this id).
pub const MOB_SKIN_BASE: u128 = 0x4D4F_4200_0000_0000;
pub fn mob_skin_id(kind_index: u16) -> u128 {
    MOB_SKIN_BASE | kind_index as u128
}
/// Second-layer texture id for mobs with an overlay (sheep wool).
pub fn mob_overlay_skin_id(kind_index: u16) -> u128 {
    MOB_SKIN_BASE | 0x8000_0000 | kind_index as u128
}

/// Skin ids for extra entity feature-layer textures (shared between the game thread uploads
/// and the mob mesh builder).
pub const EXTRA_SKIN_BASE: u128 = 0x4558_5452_0000_0000;
pub const COLLAR_SKIN_BASE: u128 = 0x434F_4C4C_0000_0000;
pub const EXTRA_CREEPER_ARMOR: u128 = EXTRA_SKIN_BASE | 0;
pub const EXTRA_WOLF_ARMOR: u128 = EXTRA_SKIN_BASE | 1;
/// Llama carpet decor texture for dye colour 0..15.
pub const EXTRA_LLAMA_DECOR_BASE: u128 = EXTRA_SKIN_BASE | 2;
pub const EXTRA_TRADER_LLAMA_DECOR: u128 = EXTRA_SKIN_BASE | 18;
/// Horse armor texture for material index 0..3 (leather, iron, gold, diamond).
pub const EXTRA_HORSE_ARMOR_BASE: u128 = EXTRA_SKIN_BASE | 20;
pub const EXTRA_PIG_SADDLE: u128 = EXTRA_SKIN_BASE | 30;
pub const EXTRA_STRIDER_SADDLE: u128 = EXTRA_SKIN_BASE | 31;
pub const EXTRA_WITHER_ARMOR: u128 = EXTRA_SKIN_BASE | 32;
pub const EXTRA_SNOW_PUMPKIN: u128 = EXTRA_SKIN_BASE | 33;
pub const EXTRA_DRAGON_EYES: u128 = EXTRA_SKIN_BASE | 34;
pub const EXTRA_BREEZE_EYES: u128 = EXTRA_SKIN_BASE | 35;
/// Iron golem crack overlay: +0 low, +1 medium, +2 high.
pub const EXTRA_IRON_CRACK_BASE: u128 = EXTRA_SKIN_BASE | 40;
/// Wither spawn invulnerability flicker texture.
pub const EXTRA_WITHER_INVUL: u128 = EXTRA_SKIN_BASE | 43;
/// Tinted cat/wolf collar texture id.
pub fn collar_skin_id(cat: bool, color: u8) -> u128 {
    COLLAR_SKIN_BASE | (if cat { 0x100 } else { 0 }) | (color & 15) as u128
}

pub const ITEM_TILE_SIZE: u32 = 32;
pub const ITEM_ATLAS_TILES: u32 = 32;
pub const ITEM_ATLAS_SIZE: u32 = ITEM_TILE_SIZE * ITEM_ATLAS_TILES;
/// Maximum number of distinct item sprites cached in the dynamic item atlas.
pub const ITEM_ATLAS_SLOTS: u32 = ITEM_ATLAS_TILES * ITEM_ATLAS_TILES;

/// UV rectangle `[u0, v0, u1, v1]` of an item-atlas tile, inset by half a texel to avoid bleeding
/// from neighbouring tiles under bilinear sampling.
pub fn item_tile_uv(slot: u32) -> [f32; 4] {
    let col = slot % ITEM_ATLAS_TILES;
    let row = slot / ITEM_ATLAS_TILES;
    let s = ITEM_TILE_SIZE as f32 / ITEM_ATLAS_SIZE as f32;
    let inset = 0.5 / ITEM_ATLAS_SIZE as f32;
    let u0 = col as f32 * s + inset;
    let v0 = row as f32 * s + inset;
    let u1 = (col + 1) as f32 * s - inset;
    let v1 = (row + 1) as f32 * s - inset;
    [u0, v0, u1, v1]
}

fn rot_x(p: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    [p[0], p[1] * c - p[2] * s, p[1] * s + p[2] * c]
}

fn rot_y(p: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    [p[0] * c + p[2] * s, p[1], -p[0] * s + p[2] * c]
}

fn rot_z(p: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

/// Face id (0 down, 1 up, 2 north, 3 south, 4 west, 5 east) from a quad's geometric normal.
fn quad_face(q: &crate::world::assets::BakedQuad) -> u8 {
    let e1 = [q.pos[1][0] - q.pos[0][0], q.pos[1][1] - q.pos[0][1], q.pos[1][2] - q.pos[0][2]];
    let e2 = [q.pos[2][0] - q.pos[0][0], q.pos[2][1] - q.pos[0][1], q.pos[2][2] - q.pos[0][2]];
    let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
    if n[1].abs() >= n[0].abs() && n[1].abs() >= n[2].abs() {
        if n[1] > 0.0 { 1 } else { 0 }
    } else if n[0].abs() >= n[2].abs() {
        if n[0] > 0.0 { 5 } else { 4 }
    } else if n[2] > 0.0 {
        3
    } else {
        2
    }
}

/// One dropped item stack to draw this frame.
pub struct DroppedItemDraw {
    /// World-space centre of the item (already includes the bobbing offset).
    pub center: [f32; 3],
    /// Spin angle around the vertical axis, in radians.
    pub spin: f32,
    pub item_name: String,
    /// Item-atlas UV rect for non-block items (None if the icon could not be generated).
    pub sprite_uv: Option<[f32; 4]>,
    pub sky: u8,
    pub block: u8,
    /// When true the item is drawn as a camera-facing billboard (projectiles, orbs) at `size`
    /// blocks half-height instead of a spinning block cube.
    pub billboard: bool,
    pub size: f32,
}

/// Appends a block's baked model as an axis-aligned (then yaw-rotated) cube centred at `center`.
#[allow(clippy::too_many_arguments)]
pub fn append_block_cube(
    assets: &Assets,
    registry: &Registry,
    state: u16,
    center: [f32; 3],
    yaw_angle: f32,
    scale: f32,
    sky: u8,
    block_l: u8,
    out: &mut HandBlockMesh,
) -> bool {
    let baked = assets.state_model(state as u32, registry);
    if baked.quads.is_empty() {
        return false;
    }
    let sky_u = sky.min(15) as u32;
    let bl_u = block_l.min(15) as u32;
    for q in &baked.quads {
        let face = quad_face(q);
        let tint = q.tint.rgb();
        let data = (q.layer & 0xFFFF) | ((face as u32) << 16) | (sky_u << 24) | (bl_u << 28);
        let target: &mut MeshData = if baked.is_opaque { &mut out.opaque } else { &mut out.cutout };
        let base = target.vertices.len() as u32;
        for i in 0..4 {
            let p = [(q.pos[i][0] - 0.5) * scale, (q.pos[i][1] - 0.5) * scale, (q.pos[i][2] - 0.5) * scale];
            let p = rot_y(p, yaw_angle);
            target.vertices.push(Vertex {
                pos: [center[0] + p[0], center[1] + p[1], center[2] + p[2]],
                uv: q.uv[i],
                data,
                color: [tint[0], tint[1], tint[2], 255],
            });
        }
        target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    true
}

/// Appends an upright billboard quad sampling the item atlas, facing the camera.
#[allow(clippy::too_many_arguments)]
pub fn append_item_billboard(
    uv_rect: [f32; 4],
    center: [f32; 3],
    half: f32,
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    sky: u8,
    block_l: u8,
    out: &mut HandBlockMesh,
) {
    let [u0, v0, u1, v1] = uv_rect;
    let data = (1u32 << 16) | FLAG_ITEM_ATLAS | (sky.min(15) as u32) << 24 | (block_l.min(15) as u32) << 28;
    let target = &mut out.cutout;
    let base = target.vertices.len() as u32;
    let signs = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let uvs = [(u0, v1), (u1, v1), (u1, v0), (u0, v0)];
    for i in 0..4 {
        let (sx, sy) = signs[i];
        let p = [center[0] + (cam_right[0] * sx + cam_up[0] * sy) * half, center[1] + (cam_right[1] * sx + cam_up[1] * sy) * half, center[2] + (cam_right[2] * sx + cam_up[2] * sy) * half];
        target.vertices.push(Vertex { pos: p, uv: [uvs[i].0, uvs[i].1], data, color: [255, 255, 255, 255] });
    }
    target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Appends an upright camera-facing quad sampling a block-atlas layer (entity textures such as
/// shulker bullets, llama spit and evoker fangs).
#[allow(clippy::too_many_arguments)]
pub fn append_atlas_billboard(
    layer: u32,
    center: [f32; 3],
    half: f32,
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    sky: u8,
    block_l: u8,
    out: &mut HandBlockMesh,
) {
    let data = (layer & 0xFFFF) | (1u32 << 16) | ((sky.min(15) as u32) << 24) | ((block_l.min(15) as u32) << 28);
    let target = &mut out.cutout;
    let base = target.vertices.len() as u32;
    let corners = [
        (-1.0f32, -1.0f32, 0.0f32, 1.0f32),
        (1.0, -1.0, 1.0, 1.0),
        (1.0, 1.0, 1.0, 0.0),
        (-1.0, 1.0, 0.0, 0.0),
    ];
    for (sx, sy, u, v) in corners {
        let p = [
            center[0] + (cam_right[0] * sx + cam_up[0] * sy) * half,
            center[1] + (cam_right[1] * sx + cam_up[1] * sy) * half,
            center[2] + (cam_right[2] * sx + cam_up[2] * sy) * half,
        ];
        target.vertices.push(Vertex { pos: p, uv: [u, v], data, color: [255, 255, 255, 255] });
    }
    target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// One item frame (or glow item frame) to draw in world space.
pub struct ItemFrameDraw {
    pub center: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub normal: [f32; 3],
    pub back_layer: u32,
    pub wood_layer: u32,
    pub item_uv: Option<[f32; 4]>,
    pub rotation: u8,
    pub sky: u8,
    pub block_l: u8,
}

/// Builds oriented item-frame geometry (back plate, wooden border and the held item sprite).
pub fn append_item_frames(draws: &[ItemFrameDraw], out: &mut HandBlockMesh) {
    for d in draws {
        let base_data = (1u32 << 16) | ((d.sky.min(15) as u32) << 24) | ((d.block_l.min(15) as u32) << 28);
        let target = &mut out.cutout;
        let world = |lx: f32, ly: f32, lz: f32| -> [f32; 3] {
            [
                d.center[0] + d.right[0] * lx + d.up[0] * ly + d.normal[0] * lz,
                d.center[1] + d.right[1] * lx + d.up[1] * ly + d.normal[1] * lz,
                d.center[2] + d.right[2] * lx + d.up[2] * ly + d.normal[2] * lz,
            ]
        };
        let mut quad = |pts: [[f32; 3]; 4], uvs: [[f32; 2]; 4], data: u32, shade: u8| {
            let base = target.vertices.len() as u32;
            for i in 0..4 {
                target.vertices.push(Vertex { pos: world(pts[i][0], pts[i][1], pts[i][2]), uv: uvs[i], data, color: [shade, shade, shade, 255] });
            }
            target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        };
        // Back plate (samples the 16x16 item-frame texture, or glow variant).
        let back_data = (d.back_layer & 0xFFFF) | base_data;
        let (h, z) = (0.375f32, -0.012f32);
        quad(
            [[-h, -h, z], [h, -h, z], [h, h, z], [-h, h, z]],
            [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            back_data,
            255,
        );
        // Wooden border bars on the front face.
        let wood_data = (d.wood_layer & 0xFFFF) | base_data;
        let outer = 0.375f32;
        let inner = 0.305f32;
        let zf = 0.024f32;
        let mut bar = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let (u0, v0, u1, v1) = (0.0f32, 0.0f32, (x1 - x0) * 3.0, (y1 - y0) * 3.0);
            quad(
                [[x0, y0, zf], [x1, y0, zf], [x1, y1, zf], [x0, y1, zf]],
                [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
                wood_data,
                255,
            );
        };
        bar(-outer, inner, outer, outer);
        bar(-outer, -outer, outer, -inner);
        bar(-outer, -inner, -inner, inner);
        bar(inner, -inner, outer, inner);
        if let Some([u0, v0, u1, v1]) = d.item_uv {
            let hi = 0.29f32;
            let zi = 0.033f32;
            let ang = -(d.rotation as f32) * std::f32::consts::FRAC_PI_4;
            let (s, c) = ang.sin_cos();
            let rot = |x: f32, y: f32| [x * c - y * s, x * s + y * c];
            let p0 = rot(-hi, -hi);
            let p1 = rot(hi, -hi);
            let p2 = rot(hi, hi);
            let p3 = rot(-hi, hi);
            let item_data = (1u32 << 16) | FLAG_ITEM_ATLAS | ((d.sky.min(15) as u32) << 24) | ((d.block_l.min(15) as u32) << 28);
            quad(
                [[p0[0], p0[1], zi], [p1[0], p1[1], zi], [p2[0], p2[1], zi], [p3[0], p3[1], zi]],
                [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
                item_data,
                255,
            );
        }
    }
}

/// A held item on an entity, positioned in world space.
pub struct HeldItemDraw {
    pub pos: [f32; 3],
    /// Entity body yaw in vanilla degrees.
    pub yaw: f32,
    pub block_state: Option<u16>,
    pub sprite_uv: Option<[f32; 4]>,
    pub sky: u8,
    pub block: u8,
    pub scale: f32,
}

/// Adds held items held by entities to the world-item mesh (block cubes via the block atlas,
/// everything else as item-atlas billboards).
#[allow(clippy::too_many_arguments)]
pub fn append_held_items(
    assets: &Assets,
    registry: &Registry,
    items: &[HeldItemDraw],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    out: &mut HandBlockMesh,
) {
    for it in items {
        if let Some(st) = it.block_state {
            append_block_cube(assets, registry, st, it.pos, std::f32::consts::PI - it.yaw.to_radians() + 0.5, 0.30 * it.scale, it.sky, it.block, out);
        } else if let Some(uv) = it.sprite_uv {
            append_item_billboard(uv, it.pos, 0.24 * it.scale, cam_right, cam_up, it.sky, it.block, out);
        }
    }
}

/// Builds the combined mesh for all visible dropped items and billboard entities. Block items
/// become small spinning cubes textured from the block atlas; other items become spinning
/// sprite quads (or camera-facing billboards) on the item atlas.
pub fn build_dropped_items(assets: &Assets, registry: &Registry, draws: &[DroppedItemDraw], cam_right: [f32; 3], cam_up: [f32; 3]) -> Option<HandBlockMesh> {
    if draws.is_empty() {
        return None;
    }
    let mut out = HandBlockMesh::default();
    for d in draws {
        if d.billboard {
            if let Some(uv) = d.sprite_uv {
                append_item_billboard(uv, d.center, d.size, cam_right, cam_up, d.sky, d.block, &mut out);
            }
            continue;
        }
        // Try a block cube first: the item name maps to a block with a bakeable model.
        if let Some(state) = registry.default_state(&d.item_name) {
            if append_block_cube(assets, registry, state as u16, d.center, d.spin, 0.25, d.sky, d.block, &mut out) {
                continue;
            }
        }
        // Non-block item: thin 3D extruded plate spinning around Y (like vanilla's generated
        // item geometry) instead of a flat sprite quad.
        let Some([u0, v0, u1, v1]) = d.sprite_uv else { continue };
        const HALF: f32 = 0.19;
        let t = HALF / 8.0;
        let eu = (u1 - u0) * 0.06;
        let ev = (v1 - v0) * 0.06;
        let data = (1u32 << 16) | FLAG_ITEM_ATLAS | ((d.sky.min(15) as u32) << 24) | ((d.block.min(15) as u32) << 28);
        let target = &mut out.cutout;
        let mut push_quad = |pts: [[f32; 3]; 4], uvs: [[f32; 2]; 4], shade: u8| {
            let base = target.vertices.len() as u32;
            for i in 0..4 {
                let p = rot_y(pts[i], d.spin);
                target.vertices.push(Vertex {
                    pos: [d.center[0] + p[0], d.center[1] + p[1], d.center[2] + p[2]],
                    uv: uvs[i],
                    data,
                    color: [shade, shade, shade, 255],
                });
            }
            target.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        };
        push_quad(
            [[-HALF, -HALF, t], [HALF, -HALF, t], [HALF, HALF, t], [-HALF, HALF, t]],
            [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
            255,
        );
        push_quad(
            [[HALF, -HALF, -t], [-HALF, -HALF, -t], [-HALF, HALF, -t], [HALF, HALF, -t]],
            [[u1, v1], [u0, v1], [u0, v0], [u1, v0]],
            235,
        );
        push_quad(
            [[-HALF, -HALF, t], [HALF, -HALF, t], [HALF, -HALF, -t], [-HALF, -HALF, -t]],
            [[u0, v1], [u1, v1], [u1, v1 - ev], [u0, v1 - ev]],
            205,
        );
        push_quad(
            [[-HALF, HALF, -t], [HALF, HALF, -t], [HALF, HALF, t], [-HALF, HALF, t]],
            [[u0, v0 + ev], [u1, v0 + ev], [u1, v0], [u0, v0]],
            225,
        );
        push_quad(
            [[-HALF, -HALF, -t], [-HALF, -HALF, t], [-HALF, HALF, t], [-HALF, HALF, -t]],
            [[u0 + eu, v1], [u0, v1], [u0, v0], [u0 + eu, v0]],
            195,
        );
        push_quad(
            [[HALF, -HALF, t], [HALF, -HALF, -t], [HALF, HALF, -t], [HALF, HALF, t]],
            [[u1, v1], [u1 - eu, v1], [u1 - eu, v0], [u1, v0]],
            185,
        );
    }
    if out.opaque.indices.is_empty() && out.cutout.indices.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Appends `src` geometry onto `dst` (used to merge dropped items, held items and particles into
/// one world-item draw batch).
pub fn merge_item_mesh(dst: &mut HandBlockMesh, src: &HandBlockMesh) {
    for (d, s) in [(&mut dst.opaque, &src.opaque), (&mut dst.cutout, &src.cutout)] {
        if s.indices.is_empty() {
            continue;
        }
        let base = d.vertices.len() as u32;
        d.vertices.extend_from_slice(&s.vertices);
        d.indices.extend(s.indices.iter().map(|i| i + base));
    }
}


