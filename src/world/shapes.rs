//! Per-block-state collision shapes.
//!
//! Vanilla defines collision boxes in code (VoxelShape) per block state; this module builds an
//! equivalent table for 1.21.1 from the block name and state properties. Full-cube blocks (the
//! default for `boundingBox == "block"`) use a single 1×1×1 box, while slabs, stairs, fences,
//! walls, doors, trapdoors, panes, beds, chests and other non-full shapes get their actual
//! collision boxes so movement, landing and step-up behave like the vanilla client.

use super::registry::{parse_props_str, Registry};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    pub const fn new(min: [f32; 3], max: [f32; 3]) -> Self {
        Self { min, max }
    }
    pub const fn unit() -> Self {
        Self { min: [0.0; 3], max: [1.0; 3] }
    }
    pub fn translated(&self, x: f32, y: f32, z: f32) -> Self {
        Self {
            min: [self.min[0] + x, self.min[1] + y, self.min[2] + z],
            max: [self.max[0] + x, self.max[1] + y, self.max[2] + z],
        }
    }
}

/// Flat table of collision shapes indexed by block state id.
pub struct CollisionTable {
    offsets: Vec<u32>,
    boxes: Vec<Aabb>,
}

impl CollisionTable {
    pub fn empty() -> Self {
        Self { offsets: Vec::new(), boxes: Vec::new() }
    }

    pub fn build(registry: &Registry) -> Self {
        let states = registry.max_state_id() as usize;
        let mut offsets = Vec::with_capacity(states + 1);
        let mut boxes = Vec::new();
        for s in 0..states {
            offsets.push(boxes.len() as u32);
            let state = registry.state_str(s as u32);
            for b in state_boxes(state, registry) {
                boxes.push(b);
            }
        }
        offsets.push(boxes.len() as u32);
        Self { offsets, boxes }
    }

    #[inline]
    pub fn get(&self, state: u32) -> &[Aabb] {
        let i = state as usize;
        if i + 1 >= self.offsets.len() {
            return &[];
        }
        let a = self.offsets[i] as usize;
        let b = self.offsets[i + 1] as usize;
        &self.boxes[a..b]
    }

    #[inline]
    pub fn is_empty(&self, state: u32) -> bool {
        self.get(state).is_empty()
    }

    pub fn box_count(&self) -> usize {
        self.boxes.len()
    }
}

fn bx(x0: f32, y0: f32, z0: f32, x1: f32, y1: f32, z1: f32) -> Aabb {
    Aabb::new([x0 / 16.0, y0 / 16.0, z0 / 16.0], [x1 / 16.0, y1 / 16.0, z1 / 16.0])
}

fn full() -> Aabb {
    Aabb::unit()
}

/// Rotates a unit-cube box around the block center using the same transform as block model
/// rotation in `world::assets` (X first, then Y).
fn rot_box(b: Aabb, x_deg: i32, y_deg: i32) -> Aabb {
    if x_deg == 0 && y_deg == 0 {
        return b;
    }
    let mut out = b;
    out.min = [f32::INFINITY; 3];
    out.max = [f32::NEG_INFINITY; 3];
    let rx = (x_deg as f32).to_radians();
    let ry = (y_deg as f32).to_radians();
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    for &x in &[b.min[0], b.max[0]] {
        for &y in &[b.min[1], b.max[1]] {
            for &z in &[b.min[2], b.max[2]] {
                let px = x - 0.5;
                let py = y - 0.5;
                let pz = z - 0.5;
                let ny = py * cx - pz * sx;
                let nz = py * sx + pz * cx;
                let nx = px * cy + nz * sy;
                let nz2 = -px * sy + nz * cy;
                let p = [snap_rot(nx + 0.5), snap_rot(ny + 0.5), snap_rot(nz2 + 0.5)];
                for k in 0..3 {
                    out.min[k] = out.min[k].min(p[k]);
                    out.max[k] = out.max[k].max(p[k]);
                }
            }
        }
    }
    out
}

fn snap_rot(v: f32) -> f32 {
    let r = (v * 16.0).round() / 16.0;
    if (v - r).abs() < 1e-4 {
        r.clamp(0.0, 1.0)
    } else {
        v
    }
}

fn prop<'a>(props: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Base (unrotated) boxes for the vanilla block-state families whose geometry is rotated by the
/// blockstate `x`/`y` fields. Kept in 16ths to match the vanilla model files.
fn rotated_family(name: &str, props: &[(&str, &str)]) -> Option<Vec<Aabb>> {
    if name.ends_with("_stairs") {
        let facing = prop(props, "facing").unwrap_or("north");
        let top = prop(props, "half") == Some("top");
        let shape = prop(props, "shape").unwrap_or("straight");
        let (boxes, y) = match shape {
            "inner_left" | "inner_right" | "outer_left" | "outer_right" => {
                let inner = shape.starts_with("inner");
                let y = match (facing, shape) {
                    ("east", "inner_right") => 0,
                    ("east", "inner_left") => 270,
                    ("north", "inner_left") => 180,
                    ("north", "inner_right") => 270,
                    ("south", "inner_left") => 0,
                    ("south", "inner_right") => 90,
                    ("west", "inner_left") => 90,
                    ("west", "inner_right") => 180,
                    _ => 0,
                };
                if inner {
                    (
                        vec![
                            bx(0.0, 0.0, 0.0, 16.0, 8.0, 16.0),
                            bx(8.0, 8.0, 0.0, 16.0, 16.0, 16.0),
                            bx(0.0, 8.0, 8.0, 8.0, 16.0, 16.0),
                        ],
                        y,
                    )
                } else {
                    (
                        vec![
                            bx(0.0, 0.0, 0.0, 16.0, 8.0, 16.0),
                            bx(8.0, 8.0, 8.0, 16.0, 16.0, 16.0),
                        ],
                        y,
                    )
                }
            }
            _ => {
                let y = match facing {
                    "east" => 0,
                    "north" => 270,
                    "south" => 90,
                    _ => 180,
                };
                (
                    vec![
                        bx(0.0, 0.0, 0.0, 16.0, 8.0, 16.0),
                        bx(8.0, 8.0, 0.0, 16.0, 16.0, 16.0),
                    ],
                    y,
                )
            }
        };
        let x = if top { 180 } else { 0 };
        return Some(boxes.into_iter().map(|b| rot_box(b, x, y)).collect());
    }
    if name.ends_with("_door") {
        let facing = prop(props, "facing").unwrap_or("north");
        let hinge = prop(props, "hinge").unwrap_or("left");
        let open = prop(props, "open") == Some("true");
        let y = match (facing, open, hinge) {
            ("east", false, _) => 0,
            ("north", false, _) => 270,
            ("south", false, _) => 90,
            ("west", false, _) => 180,
            ("east", true, "left") => 90,
            ("east", true, _) => 270,
            ("north", true, "left") => 0,
            ("north", true, _) => 180,
            ("south", true, "left") => 180,
            ("south", true, _) => 0,
            ("west", true, "left") => 270,
            _ => 90,
        };
        let b = bx(0.0, 0.0, 0.0, 3.0, 16.0, 16.0);
        return Some(vec![rot_box(b, 0, y)]);
    }
    if name.ends_with("_trapdoor") {
        let facing = prop(props, "facing").unwrap_or("north");
        let top = prop(props, "half") == Some("top");
        let open = prop(props, "open") == Some("true");
        if !open {
            let b = if top { bx(0.0, 13.0, 0.0, 16.0, 16.0, 16.0) } else { bx(0.0, 0.0, 0.0, 16.0, 3.0, 16.0) };
            return Some(vec![b]);
        }
        let y = match facing {
            "east" => 90,
            "north" => 0,
            "south" => 180,
            _ => 270,
        };
        let b = bx(0.0, 0.0, 13.0, 16.0, 16.0, 16.0);
        return Some(vec![rot_box(b, 0, y)]);
    }
    if name.ends_with("_fence_gate") {
        if prop(props, "open") == Some("true") {
            return Some(Vec::new());
        }
        let facing = prop(props, "facing").unwrap_or("north");
        let y = match facing {
            "east" => 270,
            "north" => 180,
            "south" => 0,
            _ => 90,
        };
        let h = if prop(props, "in_wall") == Some("true") { 13.0 } else { 24.0 };
        let b = bx(0.0, 0.0, 7.0, 16.0, h, 9.0);
        return Some(vec![rot_box(b, 0, y)]);
    }
    None
}

pub fn state_boxes(state: &str, registry: &Registry) -> Vec<Aabb> {
    let name = state.split('[').next().unwrap_or(state);
    let props = parse_props_str(state);
    let get = |k: &str| prop(&props, k);

    if name == "air" || name == "cave_air" || name == "void_air" || name == "moving_piston"
        || name == "water" || name == "lava" || name == "bubble_column" || name == "powder_snow" || name == "cobweb"
    {
        return Vec::new();
    }
    // Blocks without collision that sometimes report boundingBox "block".
    if name.ends_with("_sign") || name.ends_with("_banner") || name.ends_with("_button")
        || name == "ladder" || name == "vine" || name == "tripwire" || name == "tripwire_hook"
        || name.contains("torch") || name.contains("rail") || name.contains("coral_fan")
        || name.contains("coral") && !name.contains("block") || name == "lever" || name == "redstone_wire"
        || name == "fire" || name == "soul_fire" || name == "soul_wall_torch"
    {
        return Vec::new();
    }

    // Stairs, doors, trapdoors and fence gates use exact vanilla model rotations.
    if name.ends_with("_stairs") || name.ends_with("_door") || name.ends_with("_trapdoor") || name.ends_with("_fence_gate") {
        if let Some(boxes) = rotated_family(name, &props) {
            return boxes;
        }
    }

    if name.ends_with("_slab") {
        return match get("type") {
            Some("top") => vec![bx(0.0, 8.0, 0.0, 16.0, 16.0, 16.0)],
            Some("double") => vec![full()],
            _ => vec![bx(0.0, 0.0, 0.0, 16.0, 8.0, 16.0)],
        };
    }
    if name.ends_with("_fence") || name == "nether_brick_fence" {
        // Vanilla fence collision: 4px post + 4px arms, 1.5 blocks tall.
        let mut out = vec![bx(6.0, 0.0, 6.0, 10.0, 24.0, 10.0)];
        if get("north") == Some("true") {
            out.push(bx(6.0, 0.0, 0.0, 10.0, 24.0, 6.0));
        }
        if get("south") == Some("true") {
            out.push(bx(6.0, 0.0, 10.0, 10.0, 24.0, 16.0));
        }
        if get("west") == Some("true") {
            out.push(bx(0.0, 0.0, 6.0, 6.0, 24.0, 10.0));
        }
        if get("east") == Some("true") {
            out.push(bx(10.0, 0.0, 6.0, 16.0, 24.0, 10.0));
        }
        return out;
    }
    if name.ends_with("_wall") {
        // Wall post + arms; arms are 14/16 (low) or 1.5 blocks (tall), post is 1.5 blocks.
        let mut out = vec![bx(4.0, 0.0, 4.0, 12.0, 24.0, 12.0)];
        for (dir, low, tall) in [
            ("north", bx(4.0, 0.0, 0.0, 12.0, 14.0, 4.0), bx(4.0, 0.0, 0.0, 12.0, 24.0, 4.0)),
            ("south", bx(4.0, 0.0, 12.0, 12.0, 14.0, 16.0), bx(4.0, 0.0, 12.0, 12.0, 24.0, 16.0)),
            ("west", bx(0.0, 0.0, 4.0, 4.0, 14.0, 12.0), bx(0.0, 0.0, 4.0, 4.0, 24.0, 12.0)),
            ("east", bx(12.0, 0.0, 4.0, 16.0, 14.0, 12.0), bx(12.0, 0.0, 4.0, 16.0, 24.0, 12.0)),
        ] {
            match get(dir) {
                Some("tall") => out.push(tall),
                Some("low") => out.push(low),
                _ => {}
            }
        }
        return out;
    }
    if name.ends_with("_pane") || name == "iron_bars" {
        let mut out = vec![bx(7.0, 0.0, 7.0, 9.0, 16.0, 9.0)];
        if get("north") == Some("true") {
            out.push(bx(7.0, 0.0, 0.0, 9.0, 16.0, 7.0));
        }
        if get("south") == Some("true") {
            out.push(bx(7.0, 0.0, 9.0, 9.0, 16.0, 16.0));
        }
        if get("west") == Some("true") {
            out.push(bx(0.0, 0.0, 7.0, 7.0, 16.0, 9.0));
        }
        if get("east") == Some("true") {
            out.push(bx(9.0, 0.0, 7.0, 16.0, 16.0, 9.0));
        }
        return out;
    }
    if name.ends_with("_carpet") || name == "moss_carpet" {
        return vec![bx(0.0, 0.0, 0.0, 16.0, 1.0, 16.0)];
    }
    if name.ends_with("_pressure_plate") {
        return vec![bx(1.0, 0.0, 1.0, 15.0, 1.0, 15.0)];
    }
    if name.starts_with("potted_") || name == "flower_pot" {
        return vec![bx(5.0, 0.0, 5.0, 11.0, 6.0, 11.0)];
    }

    // Block-entity blocks with solid collision.
    if matches!(name, "chest" | "trapped_chest" | "ender_chest") {
        return vec![full()];
    }
    if name.ends_with("_bed") {
        return vec![bx(0.0, 0.0, 0.0, 16.0, 9.0, 16.0)];
    }
    if name.ends_with("_shulker_box") || name == "shulker_box" {
        return vec![full()];
    }

    match name {
        "snow" => {
            let layers = get("layers").and_then(|v| v.parse::<i32>().ok()).unwrap_or(1).clamp(1, 8);
            return vec![bx(0.0, 0.0, 0.0, 16.0, (layers * 2) as f32, 16.0)];
        }
        "farmland" | "dirt_path" => return vec![bx(0.0, 0.0, 0.0, 16.0, 15.0, 16.0)],
        "soul_sand" | "mud" => return vec![bx(0.0, 0.0, 0.0, 16.0, 14.0, 16.0)],
        "cactus" => return vec![bx(1.0, 0.0, 1.0, 15.0, 16.0, 15.0)],
        "cake" => {
            let bites = get("bites").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0).clamp(0, 6);
            return vec![bx((1 + bites * 2) as f32, 0.0, 1.0, 15.0, 8.0, 15.0)];
        }
        "candle_cake" => return vec![bx(1.0, 0.0, 1.0, 15.0, 8.0, 15.0)],
        "anvil" | "chipped_anvil" | "damaged_anvil" => return vec![bx(2.0, 0.0, 2.0, 14.0, 16.0, 14.0)],
        "brewing_stand" => return vec![bx(7.0, 0.0, 7.0, 9.0, 14.0, 9.0)],
        "enchanting_table" => return vec![bx(0.0, 0.0, 0.0, 16.0, 12.0, 16.0)],
        "end_portal_frame" => return vec![bx(0.0, 0.0, 0.0, 16.0, 13.0, 16.0)],
        "dragon_egg" | "sniffer_egg" => return vec![bx(1.0, 0.0, 1.0, 15.0, 16.0, 15.0)],
        "turtle_egg" => return vec![bx(3.0, 0.0, 3.0, 13.0, 7.0, 13.0)],
        "sea_pickle" => return vec![bx(4.0, 0.0, 4.0, 12.0, 6.0, 12.0)],
        "lily_pad" => return vec![bx(1.0, 0.0, 1.0, 15.0, 1.0, 15.0)],
        "hopper" => {
            let mut out = vec![bx(0.0, 10.0, 0.0, 16.0, 16.0, 16.0)];
            // Spout: narrows toward the facing direction (down by default).
            let facing = get("facing").unwrap_or("down");
            out.push(match facing {
                "north" => bx(4.0, 4.0, 0.0, 12.0, 10.0, 4.0),
                "south" => bx(4.0, 4.0, 12.0, 12.0, 10.0, 16.0),
                "west" => bx(0.0, 4.0, 4.0, 4.0, 10.0, 12.0),
                "east" => bx(12.0, 4.0, 4.0, 16.0, 10.0, 12.0),
                _ => bx(4.0, 4.0, 4.0, 12.0, 10.0, 12.0),
            });
            return out;
        }
        "cauldron" | "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" | "composter" => {
            return vec![
                bx(0.0, 0.0, 0.0, 16.0, 2.0, 16.0),
                bx(0.0, 0.0, 0.0, 2.0, 16.0, 16.0),
                bx(14.0, 0.0, 0.0, 16.0, 16.0, 16.0),
                bx(0.0, 0.0, 0.0, 16.0, 16.0, 2.0),
                bx(0.0, 0.0, 14.0, 16.0, 16.0, 16.0),
            ];
        }
        "scaffolding" => return vec![bx(0.0, 14.0, 0.0, 16.0, 16.0, 16.0)],
        "campfire" | "soul_campfire" => return vec![bx(0.0, 0.0, 0.0, 16.0, 7.0, 16.0)],
        "stonecutter" => return vec![bx(0.0, 0.0, 0.0, 16.0, 9.0, 16.0)],
        "grindstone" => {
            return match get("face") {
                Some("floor") | None => vec![bx(2.0, 0.0, 6.0, 14.0, 16.0, 10.0)],
                Some("ceiling") => vec![bx(2.0, 12.0, 6.0, 14.0, 16.0, 10.0)],
                _ => vec![bx(6.0, 2.0, 0.0, 10.0, 14.0, 16.0)],
            };
        }
        "lectern" => {
            return vec![
                bx(0.0, 0.0, 0.0, 16.0, 2.0, 16.0),
                bx(4.0, 2.0, 4.0, 12.0, 14.0, 12.0),
                bx(0.0, 10.0, 0.0, 16.0, 16.0, 16.0),
            ];
        }
        "bell" => {
            return match get("attachment") {
                Some("floor") | None => vec![bx(5.0, 0.0, 5.0, 11.0, 16.0, 11.0)],
                Some("ceiling") => vec![bx(5.0, 6.0, 5.0, 11.0, 16.0, 11.0)],
                _ => vec![bx(4.0, 4.0, 4.0, 12.0, 13.0, 12.0)],
            };
        }
        "chain" => {
            return match get("axis") {
                Some("x") => vec![bx(0.0, 6.5, 6.5, 16.0, 9.5, 9.5)],
                Some("z") => vec![bx(6.5, 6.5, 0.0, 9.5, 9.5, 16.0)],
                _ => vec![bx(6.5, 0.0, 6.5, 9.5, 16.0, 9.5)],
            };
        }
        "lantern" | "soul_lantern" => {
            return if get("hanging") == Some("true") {
                vec![bx(5.0, 2.0, 5.0, 11.0, 9.0, 11.0)]
            } else {
                vec![bx(5.0, 0.0, 5.0, 11.0, 7.0, 11.0)]
            };
        }
        "conduit" => return vec![bx(5.0, 3.0, 5.0, 11.0, 13.0, 11.0)],
        "daylight_detector" => return vec![bx(0.0, 0.0, 0.0, 16.0, 6.0, 16.0)],
        "repeater" | "comparator" => return vec![bx(0.0, 0.0, 0.0, 16.0, 2.0, 16.0)],
        "bamboo" => return vec![bx(5.0, 0.0, 5.0, 11.0, 16.0, 11.0)],
        "small_dripleaf" => return vec![bx(2.0, 0.0, 2.0, 14.0, 4.0, 14.0)],
        "big_dripleaf" | "big_dripleaf_stem" => return vec![bx(0.0, 0.0, 0.0, 16.0, 15.0, 16.0)],
        "pointed_dripstone" => {
            let thickness = get("thickness").unwrap_or("tip");
            let up = get("vertical_direction").unwrap_or("up") == "up";
            let (half, tall) = match thickness {
                "tip" | "tip_merge" => (3.0, 11.0),
                "frustum" => (4.0, 16.0),
                "middle" => (5.0, 16.0),
                _ => (6.0, 16.0),
            };
            let (y0, y1) = if up { (0.0, if tall == 11.0 { 11.0 } else { 16.0 }) } else { (16.0 - tall, 16.0) };
            return vec![bx(8.0 - half, y0, 8.0 - half, 8.0 + half, y1, 8.0 + half)];
        }
        "cocoa" => {
            let age = get("age").unwrap_or("0");
            let w = if age == "0" { 4.0 } else if age == "1" { 6.0 } else { 8.0 };
            let facing = get("facing").unwrap_or("north");
            return vec![match facing {
                "north" => bx(8.0 - w, 8.0 - w, 0.0, 8.0 + w, 8.0 + w, 8.0 - w * 0.25),
                "south" => bx(8.0 - w, 8.0 - w, 8.0 + w * 0.25, 8.0 + w, 8.0 + w, 16.0),
                "west" => bx(0.0, 8.0 - w, 8.0 - w, 8.0 - w * 0.25, 8.0 + w, 8.0 + w),
                _ => bx(8.0 + w * 0.25, 8.0 - w, 8.0 - w, 16.0, 8.0 + w, 8.0 + w),
            }];
        }
        _ => {}
    }

    if name.ends_with("_candle") || name == "candle" {
        return vec![bx(7.0, 0.0, 7.0, 9.0, 6.0, 9.0)];
    }

    // Default: blocks reporting a full-block bounding box collide as full cubes; everything
    // else (plants, saplings, rails, redstone, ...) has no collision.
    let meta = registry.block_index.get(name).map(|i| &registry.block_meta[*i as usize]);
    if meta.map(|m| m.bounding_box == "block").unwrap_or(true) {
        vec![full()]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_stairs_and_doors_like_blockstates() {
        let Some(stairs) = rotated_family("oak_stairs", &parse_props_str(
            "oak_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]",
        )) else {
            panic!("stairs should be recognized");
        };
        assert_eq!(stairs.len(), 2);
        assert!((stairs[0].min[1] - 0.0).abs() < 1e-4 && (stairs[0].max[1] - 0.5).abs() < 1e-4);
        assert!((stairs[1].min[0] - 0.5).abs() < 1e-4 && (stairs[1].max[0] - 1.0).abs() < 1e-4);

        let door = rotated_family(
            "oak_door",
            &parse_props_str("oak_door[facing=north,half=lower,hinge=left,open=false,powered=false]"),
        )
        .unwrap();
        assert_eq!(door.len(), 1);
        // Model-derived: facing north closed door sits on the north edge (z 0..3/16).
        assert!(door[0].min[2].abs() < 1e-4 && (door[0].max[2] - 3.0 / 16.0).abs() < 1e-4);
        assert!(door[0].min[0].abs() < 1e-4 && (door[0].max[0] - 1.0).abs() < 1e-4);

        let open = rotated_family(
            "oak_door",
            &parse_props_str("oak_door[facing=north,half=lower,hinge=left,open=true,powered=false]"),
        )
        .unwrap();
        assert!(open[0].min[0].abs() < 1e-4 && (open[0].max[0] - 3.0 / 16.0).abs() < 1e-4);
    }

    #[test]
    fn generates_common_non_full_shapes() {
        let slab = state_boxes("oak_slab[type=bottom,waterlogged=false]", &dummy_registry());
        assert_eq!(slab.len(), 1);
        assert!((slab[0].max[1] - 0.5).abs() < 1e-4);
        let top = state_boxes("oak_slab[type=top,waterlogged=false]", &dummy_registry());
        assert!((top[0].min[1] - 0.5).abs() < 1e-4);
        // Fence without connections is just the centre post.
        let fence = state_boxes("oak_fence[east=false,north=false,south=false,waterlogged=false,west=false]", &dummy_registry());
        assert_eq!(fence.len(), 1);
        assert!((fence[0].max[1] - 1.5).abs() < 1e-4);
        // Pressure plate and carpet are low shapes (step-up-able).
        let plate = state_boxes("oak_pressure_plate[powered=false]", &dummy_registry());
        assert!((plate[0].max[1] - 1.0 / 16.0).abs() < 1e-4);
        // Cobwebs do not collide.
        assert!(state_boxes("cobweb", &dummy_registry()).is_empty());
    }

    fn dummy_registry() -> Registry {
        // Not used by the families exercised above (they return before meta lookup for most,
        // and flower pots etc. are explicit). A minimal registry keeps the test independent.
        Registry::load().expect("registry")
    }
}
