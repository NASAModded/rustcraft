//! Loads the vanilla 1.21.1 resource pack straight from the user's own client jar:
//! blockstate/model JSON, PNG textures stitched into an atlas, language strings, and
//! bakes block models with rotations, UVs and texture layers for world meshing.

use crate::world::registry::Registry;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use zip::ZipArchive;

pub const ATLAS_SIZE: u32 = 2048;
pub const ATLAS_COLS: u32 = 56;
pub const ATLAS_STRIDE: u32 = 36;
pub const ATLAS_PAD: u32 = 2;
pub const ATLAS_TILE: u32 = 32;

pub const FACE_DOWN: u8 = 0;
pub const FACE_UP: u8 = 1;
pub const FACE_NORTH: u8 = 2;
pub const FACE_SOUTH: u8 = 3;
pub const FACE_WEST: u8 = 4;
pub const FACE_EAST: u8 = 5;

/// Neighbour offsets matching the FACE_* ordering.
pub const FACE_DIRS: [(i32, i32, i32); 6] = [
    (0, -1, 0),
    (0, 1, 0),
    (0, 0, -1),
    (0, 0, 1),
    (-1, 0, 0),
    (1, 0, 0),
];

pub const FACE_NAMES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TintKind {
    None,
    Grass,
    Foliage,
    Birch,
    Spruce,
    Water,
    Dye([u8; 3]),
}

impl TintKind {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            TintKind::None => [255, 255, 255],
            TintKind::Grass => [145, 189, 89],
            TintKind::Foliage => [132, 184, 62],
            TintKind::Birch => [142, 180, 96],
            TintKind::Spruce => [88, 140, 102],
            TintKind::Water => [63, 118, 228],
            TintKind::Dye(c) => c,
        }
    }
}

/// Vanilla dye colours in registry order (0 = white .. 15 = black).
pub const DYE_COLORS: [[u8; 3]; 16] = [
    [0xf9, 0xff, 0xfe], [0xf9, 0x80, 0x1d], [0xc7, 0x4e, 0xbd], [0x3a, 0xb3, 0xda],
    [0xfe, 0xd8, 0x3d], [0x80, 0xc7, 0x1f], [0xf3, 0x8b, 0xaa], [0x47, 0x4f, 0x52],
    [0x9d, 0x9d, 0x97], [0x16, 0x9c, 0x9c], [0x89, 0x32, 0xb8], [0x3c, 0x44, 0xaa],
    [0x83, 0x54, 0x32], [0x5e, 0x7c, 0x16], [0xb0, 0x2e, 0x26], [0x1d, 0x1d, 0x21],
];

#[derive(Debug, Clone)]
pub struct BakedQuad {
    pub pos: [[f32; 3]; 4],
    pub uv: [[f32; 2]; 4],
    pub layer: u32,
    pub cull: Option<u8>,
    pub tint: TintKind,
}

#[derive(Debug, Clone)]
pub struct BakedState {
    pub quads: Vec<BakedQuad>,
    /// Full opaque cube (hides neighbour faces, culls its own faces against opaque neighbours).
    pub is_opaque: bool,
    pub is_full_cube: bool,
    pub is_water: bool,
    pub is_air: bool,
    pub emissive: bool,
    pub is_cross: bool,
    pub block: u16,
}

impl BakedState {
    pub fn empty(block: u16) -> Self {
        Self {
            quads: Vec::new(),
            is_opaque: false,
            is_full_cube: false,
            is_water: false,
            is_air: true,
            emissive: false,
            is_cross: false,
            block,
        }
    }
}

#[derive(Debug, Clone)]
struct ModelGeom {
    quads: Vec<BakedQuad>,
    has_elements: bool,
    full_cube: bool,
    cross: bool,
}

pub struct Assets {
    pub atlas_rgba: Vec<u8>,
    pub atlas_size: u32,
    pub missing_layer: u32,
    pub layer_map: HashMap<String, u32>,
    pub layer_paths: Vec<String>,
    pub blockstates: HashMap<String, Value>,
    pub models: HashMap<String, Value>,
    merged_textures: HashMap<String, HashMap<String, String>>,
    jar_bytes: Arc<Vec<u8>>,
    /// Server resource packs (zip archives) layered over the base client jar, in application order.
    overlays: Vec<Arc<[u8]>>,
    /// Path of the client jar (used to rebuild the asset set when resource packs change).
    pub jar_path: std::path::PathBuf,
    model_cache: Mutex<HashMap<String, Arc<ModelGeom>>>,
    state_cache: RwLock<HashMap<u32, Arc<BakedState>>>,
    pub lang: HashMap<String, String>,
}

pub(crate) fn parse_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().context("bad PNG header")?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).context("bad PNG data")?;
    let w = info.width;
    let h = info.height;
    let raw = &buf[..info.buffer_size()];
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => out.extend_from_slice(raw),
        png::ColorType::Rgb => {
            for px in raw.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in raw.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        other => bail!("unsupported PNG colour type {other:?}"),
    }
    Ok((w, h, out))
}

/// Adds a soft purple diagonal sheen to an item icon for enchanted items.
fn apply_icon_glint(rgba: &mut [u8], w: u32, h: u32) {
    let gl = [226.0f32, 186.0f32, 255.0f32];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if rgba[i + 3] == 0 {
                continue;
            }
            let band = (((x as f32) * 0.34 + (y as f32) * 0.2).sin() * 0.5 + 0.5).powi(2);
            let a = 0.18 + 0.42 * band;
            for c in 0..3 {
                rgba[i + c] = (rgba[i + c] as f32 * (1.0 - a) + gl[c] * a).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn resize_nearest(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        let sy = ((y as u64 * sh as u64) / dh as u64) as u32;
        for x in 0..dw {
            let sx = ((x as u64 * sw as u64) / dw as u64) as u32;
            let si = ((sy * sw + sx) * 4) as usize;
            let di = ((y * dw + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    out
}

fn normalize_model_id(id: &str) -> String {
    let s = id.strip_prefix("minecraft:").unwrap_or(id);
    s.trim_start_matches('/').to_string()
}

/// Reads one entry from a zip archive held in memory.
fn zip_entry_bytes(zip_bytes: &[u8], path: &str) -> Option<Vec<u8>> {
    let mut zip = ZipArchive::new(Cursor::new(zip_bytes)).ok()?;
    let mut f = zip.by_name(path).ok()?;
    let mut out = Vec::new();
    f.read_to_end(&mut out).ok()?;
    Some(out)
}

impl Assets {
    pub fn load(jar_path: &Path, registry: &Registry) -> Result<Self> {
        Self::load_with_overlays(jar_path, Vec::new(), registry)
    }

    /// Loads vanilla assets from the client jar with optional server resource packs layered on
    /// top (each overlay is a zip archive using the standard `assets/<namespace>/...` layout).
    pub fn load_with_overlays(jar_path: &Path, overlays: Vec<Vec<u8>>, _registry: &Registry) -> Result<Self> {
        let jar_bytes = Arc::new(std::fs::read(jar_path).with_context(|| format!("reading {}", jar_path.display()))?);
        let mut zip = ZipArchive::new(Cursor::new(jar_bytes.as_slice())).context("client jar is not a valid zip")?;
        let overlays: Vec<Arc<[u8]>> = overlays.into_iter().map(Arc::<[u8]>::from).collect();
        let mut overlay_zips: Vec<ZipArchive<Cursor<Arc<[u8]>>>> = Vec::new();
        for ov in &overlays {
            if let Ok(z) = ZipArchive::new(Cursor::new(ov.clone())) {
                overlay_zips.push(z);
            }
        }

        // Entry names from the base jar and every overlay pack.
        let mut all_names: HashSet<String> = HashSet::new();
        let mut bs_names: HashSet<String> = HashSet::new();
        for i in 0..zip.len() {
            if let Ok(f) = zip.by_index_raw(i) {
                let n = f.name().to_string();
                if n.starts_with("assets/minecraft/blockstates/") && n.ends_with(".json") {
                    bs_names.insert(n.clone());
                }
                all_names.insert(n);
            }
        }
        for oz in overlay_zips.iter_mut() {
            for i in 0..oz.len() {
                if let Ok(f) = oz.by_index_raw(i) {
                    let n = f.name().to_string();
                    if n.starts_with("assets/minecraft/blockstates/") && n.ends_with(".json") {
                        bs_names.insert(n.clone());
                    }
                    all_names.insert(n);
                }
            }
        }

        // Reads a resource path: later overlays win over earlier ones, which win over the jar.
        let mut read_file = |path: &str| -> Option<Vec<u8>> {
            for oz in overlay_zips.iter_mut().rev() {
                if let Ok(mut f) = oz.by_name(path) {
                    let mut out = Vec::new();
                    if f.read_to_end(&mut out).is_ok() {
                        return Some(out);
                    }
                }
            }
            let mut f = zip.by_name(path).ok()?;
            let mut out = Vec::new();
            f.read_to_end(&mut out).ok()?;
            Some(out)
        };

        // Language strings: base en_us with overlay entries merged on top.
        let mut lang: HashMap<String, String> = HashMap::new();
        if let Some(data) = read_file("assets/minecraft/lang/en_us.json") {
            if let Ok(v) = serde_json::from_slice::<HashMap<String, String>>(&data) {
                lang = v;
            }
        }
        for ov in overlays.iter() {
            if let Some(data) = zip_entry_bytes(ov, "assets/minecraft/lang/en_us.json") {
                if let Ok(v) = serde_json::from_slice::<HashMap<String, String>>(&data) {
                    lang.extend(v);
                }
            }
        }

        // Blockstate JSONs (base jar + overlays).
        let mut blockstates: HashMap<String, Value> = HashMap::new();
        let mut seed_models: Vec<String> = Vec::new();
        for name in bs_names {
            if let Some(data) = read_file(&name) {
                if let Ok(v) = serde_json::from_slice::<Value>(&data) {
                    let stem = name
                        .trim_start_matches("assets/minecraft/blockstates/")
                        .trim_end_matches(".json")
                        .to_string();
                    collect_models_from_blockstate(&v, &mut seed_models);
                    blockstates.insert(stem, v);
                }
            }
        }

        // Models (closure over parents)
        let mut models: HashMap<String, Value> = HashMap::new();
        let mut queue: VecDeque<String> = seed_models.into_iter().collect();
        while let Some(id) = queue.pop_front() {
            if models.contains_key(&id) {
                continue;
            }
            let path = format!("assets/minecraft/models/{id}.json");
            let v = read_file(&path).and_then(|data| serde_json::from_slice::<Value>(&data).ok());
            let Some(val) = v else {
                models.insert(id, Value::Null);
                continue;
            };
            if let Some(p) = val.get("parent").and_then(|p| p.as_str()) {
                if !p.starts_with("builtin/") {
                    queue.push_back(normalize_model_id(p));
                }
            }
            models.insert(id, val);
        }

        // Merged texture variable maps per model
        let mut merged_textures: HashMap<String, HashMap<String, String>> = HashMap::new();
        let ids: Vec<String> = models.keys().cloned().collect();
        for id in &ids {
            let mut map = HashMap::new();
            let mut chain = Vec::new();
            let mut cur = Some(id.clone());
            let mut guard = 0;
            while let Some(c) = cur {
                guard += 1;
                if guard > 32 {
                    break;
                }
                chain.push(c.clone());
                cur = models
                    .get(&c)
                    .and_then(|v| v.get("parent"))
                    .and_then(|p| p.as_str())
                    .map(normalize_model_id);
            }
            for c in chain.into_iter().rev() {
                if let Some(tex) = models.get(&c).and_then(|v| v.get("textures")).and_then(|t| t.as_object()) {
                    for (k, v) in tex {
                        if let Some(ts) = v.as_str() {
                            map.insert(k.clone(), ts.to_string());
                        }
                    }
                }
            }
            merged_textures.insert(id.clone(), map);
        }

        // Resolve concrete textures + verify existence in jar
        let mut texture_paths: HashSet<String> = HashSet::new();
        for (id, map) in &merged_textures {
            if models.get(id).map(|v| v.is_null()).unwrap_or(true) {
                continue;
            }
            for key in map.keys() {
                if let Some(concrete) = resolve_texture_var(map, &format!("#{key}"), 0) {
                    let path = concrete.strip_prefix("minecraft:").unwrap_or(&concrete).to_string();
                    if all_names.contains(&format!("assets/minecraft/textures/{path}.png")) {
                        texture_paths.insert(path);
                    }
                }
            }
        }
        texture_paths.insert("block/water_still".into());
        texture_paths.insert("block/lava_still".into());
        // Block-entity textures used by custom geometry (chests are rendered with a custom
        // model because the vanilla block model only sets a particle texture).
        texture_paths.insert("entity/chest/normal".into());
        texture_paths.insert("entity/chest/trapped".into());
        texture_paths.insert("entity/chest/ender".into());
        // Sign / hanging-sign entity texture sheets (used by the synthetic sign models).
        for wood in ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry", "bamboo", "crimson", "warped"] {
            for path in [format!("entity/signs/{wood}"), format!("entity/signs/hanging/{wood}")] {
                if all_names.contains(&format!("assets/minecraft/textures/{path}.png")) {
                    texture_paths.insert(path);
                }
            }
        }
        // Block-entity / entity-rendered block textures (shulker boxes, beds, banners, pots, bell
        // body and the default mob/player skins used for heads).
        for n in &all_names {
            if let Some(p) = n.strip_prefix("assets/minecraft/textures/").and_then(|p| p.strip_suffix(".png")) {
                if p.starts_with("entity/banner/")
                    || p.starts_with("entity/shulker/")
                    || p.starts_with("entity/bed/")
                    || p.starts_with("entity/decorated_pot/")
                {
                    texture_paths.insert(p.to_string());
                }
            }
        }
        for path in [
            "entity/banner_base",
            "entity/bell/bell_body",
            "entity/skeleton/skeleton",
            "entity/skeleton/wither_skeleton",
            "entity/zombie/zombie",
            "entity/creeper/creeper",
            "entity/enderdragon/dragon",
            "entity/piglin/piglin",
            "entity/player/wide/steve",
            "entity/shulker/spark",
            "entity/llama/spit",
            "entity/illager/evoker_fangs",
            "entity/fishing_hook",
            "block/item_frame",
            "block/glow_item_frame",
        ] {
            if all_names.contains(&format!("assets/minecraft/textures/{path}.png")) {
                texture_paths.insert(path.to_string());
            }
        }
        for n in &all_names {
            if let Some(p) = n.strip_prefix("assets/minecraft/textures/painting/").and_then(|p| p.strip_suffix(".png")) {
                texture_paths.insert(format!("painting/{p}"));
            }
        }
        let mut layer_paths: Vec<String> = texture_paths.into_iter().collect();
        layer_paths.sort();
        let capacity = (ATLAS_COLS * ATLAS_COLS) as usize;
        if layer_paths.len() + 1 > capacity {
            bail!(
                "texture atlas capacity exceeded: {} textures, capacity {}",
                layer_paths.len(),
                capacity
            );
        }
        let mut layer_map = HashMap::new();
        for (i, p) in layer_paths.iter().enumerate() {
            layer_map.insert(p.clone(), i as u32);
        }
        let missing_layer = layer_paths.len() as u32;

        // Build atlas
        let mut atlas = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
        // Fill missing tile checkerboard
        fill_tile(&mut atlas, missing_layer, &missing_texture(), 16, 16);
        for (i, path) in layer_paths.iter().enumerate() {
            let p = format!("assets/minecraft/textures/{path}.png");
            let bytes = match read_file(&p) {
                Some(b) => b,
                None => continue,
            };
            let (w, h, rgba) = match parse_png_rgba(&bytes) {
                Ok(v) => v,
                Err(e) => {
                    log::debug!("skipping bad texture {path}: {e:#}");
                    continue;
                }
            };
            // Animated textures are vertical filmstrips: use the first square frame.
            let frame_h = if h > w && h % w == 0 { w } else { h };
            let scaled = resize_nearest(&rgba, w, frame_h, ATLAS_TILE, ATLAS_TILE);
            fill_tile_scaled(&mut atlas, i as u32, &scaled, w, frame_h);
        }

        Ok(Self {
            atlas_rgba: atlas,
            atlas_size: ATLAS_SIZE,
            missing_layer,
            layer_map,
            layer_paths,
            blockstates,
            models,
            merged_textures,
            jar_bytes,
            overlays,
            jar_path: jar_path.to_path_buf(),
            model_cache: Mutex::new(HashMap::new()),
            state_cache: RwLock::new(HashMap::new()),
            lang,
        })
    }

    pub fn texture_layer(&self, path: &str) -> u32 {
        let p = path.strip_prefix("minecraft:").unwrap_or(path);
        self.layer_map.get(p).copied().unwrap_or(self.missing_layer)
    }

    pub fn atlas_uv(&self, layer: u32, u: f32, v: f32) -> [f32; 2] {
        let col = layer % ATLAS_COLS;
        let row = layer / ATLAS_COLS;
        let x = (col * ATLAS_STRIDE + ATLAS_PAD) as f32 + u.clamp(0.0, 1.0) * ATLAS_TILE as f32;
        let y = (row * ATLAS_STRIDE + ATLAS_PAD) as f32 + v.clamp(0.0, 1.0) * ATLAS_TILE as f32;
        [x / ATLAS_SIZE as f32, y / ATLAS_SIZE as f32]
    }

    pub fn translate(&self, key: &str) -> Option<&str> {
        self.lang.get(key).map(|s| s.as_str())
    }

    /// Decode a PNG straight from the client jar (path relative to `assets/minecraft/`).
    pub fn jar_png(&self, rel_path: &str) -> Option<(u32, u32, Vec<u8>)> {
        let bytes = self.read_jar_file(&format!("assets/minecraft/{rel_path}"))?;
        parse_png_rgba(&bytes).ok()
    }

    /// Reads a file from the client jar (used for HUD icons, fonts, etc.).
    pub fn read_jar_file(&self, path: &str) -> Option<Vec<u8>> {
        for ov in self.overlays.iter().rev() {
            if let Some(b) = zip_entry_bytes(ov, path) {
                return Some(b);
            }
        }
        zip_entry_bytes(self.jar_bytes.as_slice(), path)
    }

    fn concrete_texture(&self, model_id: &str, var: &str) -> Option<String> {
        let map = self.merged_textures.get(model_id)?;
        let start = if var.starts_with('#') { var.to_string() } else { format!("#{var}") };
        let raw = resolve_texture_var(map, &start, 0)?;
        Some(raw.strip_prefix("minecraft:").unwrap_or(&raw).to_string())
    }

    /// Bake (and cache) geometry for a model id, without blockstate rotation.
    fn model_geom(&self, model_id: &str) -> Arc<ModelGeom> {
        if let Some(g) = self.model_cache.lock().unwrap().get(model_id) {
            return g.clone();
        }
        let geom = Arc::new(self.bake_model_geometry(model_id));
        self.model_cache
            .lock()
            .unwrap()
            .insert(model_id.to_string(), geom.clone());
        geom
    }

    fn bake_model_geometry(&self, model_id: &str) -> ModelGeom {
        let id = normalize_model_id(model_id);
        // Find the nearest model in the parent chain that declares elements, or builtin/generated.
        let mut cur = id.clone();
        let mut elements: Option<Vec<Value>> = None;
        let mut builtin_generated = false;
        let mut is_cross = false;
        for depth in 0..24 {
            let Some(v) = self.models.get(&cur) else { break };
            if v.is_null() {
                break;
            }
            if cur.ends_with("cross") || cur == "block/cross" {
                is_cross = true;
            }
            if let Some(arr) = v.get("elements").and_then(|e| e.as_array()) {
                elements = Some(arr.clone());
                break;
            }
            let Some(p) = v.get("parent").and_then(|p| p.as_str()) else { break };
            if p.starts_with("builtin/") {
                builtin_generated = p.contains("generated");
                break;
            }
            cur = normalize_model_id(p);
            if depth == 23 {
                break;
            }
        }
        let _ = builtin_generated;
        let Some(elements) = elements else {
            return ModelGeom {
                quads: Vec::new(),
                has_elements: false,
                full_cube: false,
                cross: is_cross,
            };
        };
        let mut quads: Vec<BakedQuad> = Vec::new();
        let mut full_cube = !elements.is_empty();
        for el in &elements {
            let from = read_vec3(el.get("from")).unwrap_or([0.0, 0.0, 0.0]);
            let to = read_vec3(el.get("to")).unwrap_or([16.0, 16.0, 16.0]);
            if (from[0] - 0.0).abs() > 1e-4
                || (from[1] - 0.0).abs() > 1e-4
                || (from[2] - 0.0).abs() > 1e-4
                || (to[0] - 16.0).abs() > 1e-4
                || (to[1] - 16.0).abs() > 1e-4
                || (to[2] - 16.0).abs() > 1e-4
            {
                full_cube = false;
            }
            let elem_rot = el.get("rotation").and_then(parse_element_rotation);
            let Some(faces) = el.get("faces").and_then(|f| f.as_object()) else { continue };
            for (face_name, face) in faces {
                let dir = face_name_to_dir(face_name);
                let Some(dir) = dir else { continue };
                let Some(tex_ref) = face.get("texture").and_then(|t| t.as_str()) else { continue };
                let texture_path = if tex_ref.starts_with('#') {
                    match self.concrete_texture(&id, tex_ref) {
                        Some(t) => t,
                        None => {
                            format!("__missing__{}", tex_ref)
                        }
                    }
                } else {
                    tex_ref.strip_prefix("minecraft:").unwrap_or(tex_ref).to_string()
                };
                let layer = self.texture_layer(&texture_path);
                let tintindex = face.get("tintindex").and_then(|t| t.as_i64()).unwrap_or(-1);
                let tint = tint_for(&texture_path, &id, tintindex);
                let mut uv = read_uv(face.get("uv")).unwrap_or_else(|| default_uv(dir, &from, &to));
                let uv_rot = face.get("rotation").and_then(|r| r.as_i64()).unwrap_or(0) as i32;
                let cull = face
                    .get("cullface")
                    .and_then(|c| c.as_str())
                    .and_then(face_name_to_dir);
                let shade = face.get("shade").and_then(|s| s.as_bool()).unwrap_or(true);
                let _ = shade;
                let mut verts = face_vertices(dir, &from, &to);
                if let Some(er) = elem_rot {
                    for p in verts.iter_mut() {
                        *p = er.apply(*p, &from, &to);
                    }
                }
                if uv_rot != 0 {
                    uv = rotate_uv(uv, uv_rot);
                }
                let (u0, v0, u1, v1) = normalize_uv(uv);
                let uv_corners = [(u0, v1), (u1, v1), (u1, v0), (u0, v0)];
                let mut atlas_uvs = [[0.0f32; 2]; 4];
                let mut positions = [[0.0f32; 3]; 4];
                for i in 0..4 {
                    positions[i] = [verts[i][0] / 16.0, verts[i][1] / 16.0, verts[i][2] / 16.0];
                    atlas_uvs[i] = self.atlas_uv(layer, uv_corners[i].0, uv_corners[i].1);
                }
                let cull_after = match (cull, elem_rot) {
                    (Some(c), Some(er)) => er.rotate_dir(c),
                    (other, _) => other,
                };
                quads.push(BakedQuad {
                    pos: positions,
                    uv: atlas_uvs,
                    layer,
                    cull: cull_after,
                    tint,
                });
            }
        }
        ModelGeom {
            has_elements: true,
            quads,
            full_cube: full_cube && !is_cross,
            cross: is_cross,
        }
    }

    /// Vanilla chest geometry in block space: body (14x10x14 px), lid (14x5x14 px, overlapping
    /// the body by one pixel) and the latch plate on the +Z (south-facing) side. The caller
    /// rotates the result by the block state's facing direction.
    fn chest_quads(&self, layer: u32) -> Vec<BakedQuad> {
        let mut out = Vec::with_capacity(13);
        push_tex_cube_quads(&mut out, self, layer, 1.0, 0.0, 1.0, 15.0, 10.0, 15.0, 0.0, 19.0);
        push_tex_cube_quads(&mut out, self, layer, 1.0, 9.0, 1.0, 15.0, 14.0, 15.0, 0.0, 0.0);
        // Latch front face, mapped to the 2x4 px lock rectangle at (1, 1) of the chest texture.
        let (u0, u1) = (1.0 / 64.0, 3.0 / 64.0);
        let (v0, v1) = (1.0 / 64.0, 5.0 / 64.0);
        let (lx0, lx1) = (7.0 / 16.0, 9.0 / 16.0);
        let (ly0, ly1) = (7.0 / 16.0, 11.0 / 16.0);
        let lz = 15.5 / 16.0;
        out.push(BakedQuad {
            pos: [[lx0, ly0, lz], [lx1, ly0, lz], [lx1, ly1, lz], [lx0, ly1, lz]],
            uv: [
                self.atlas_uv(layer, u0, v1),
                self.atlas_uv(layer, u1, v1),
                self.atlas_uv(layer, u1, v0),
                self.atlas_uv(layer, u0, v0),
            ],
            layer,
            cull: None,
            tint: TintKind::None,
        });
        out
    }

    /// Ensures all given block states are baked. Call before taking `read_states`.
    pub fn ensure_states(&self, states: impl IntoIterator<Item = u16>, registry: &Registry) {
        let mut missing: Vec<u32> = Vec::new();
        {
            let cache = self.state_cache.read().unwrap();
            let mut seen = HashSet::new();
            for s in states {
                let s = s as u32;
                if !cache.contains_key(&s) && seen.insert(s) {
                    missing.push(s);
                }
            }
        }
        for s in missing {
            self.state_model(s, registry);
        }
    }

    pub fn read_states(&self) -> std::sync::RwLockReadGuard<'_, HashMap<u32, Arc<BakedState>>> {
        self.state_cache.read().unwrap()
    }

    /// Bake the model for a specific block state id (cached).
    pub fn state_model(&self, state: u32, registry: &Registry) -> Arc<BakedState> {
        if let Some(m) = self.state_cache.read().unwrap().get(&state) {
            return m.clone();
        }
        let baked = Arc::new(self.bake_state(state, registry));
        self.state_cache.write().unwrap().insert(state, baked.clone());
        baked
    }

    fn bake_state(&self, state: u32, registry: &Registry) -> BakedState {
        let block_idx = registry.block_of_state(state);
        let block_name = registry.block_name(block_idx).to_string();
        let meta = &registry.block_meta[block_idx as usize];
        if block_idx == registry.air || block_name == "cave_air" || block_name == "void_air" || block_name == "moving_piston" {
            return BakedState::empty(block_idx);
        }
        // Fluids are rendered as a simple full cube (water goes through the translucency pass).
        if block_name == "water" || block_name == "bubble_column" {
            let layer = self.texture_layer("block/water_still");
            let quads = synth_cube(layer, TintKind::None, self);
            return BakedState {
                quads,
                is_opaque: false,
                is_full_cube: true,
                is_water: true,
                is_air: false,
                emissive: false,
                is_cross: false,
                block: block_idx,
            };
        }
        if block_name == "lava" {
            let layer = self.texture_layer("block/lava_still");
            let quads = synth_cube(layer, TintKind::None, self);
            return BakedState {
                quads,
                is_opaque: false,
                is_full_cube: true,
                is_water: false,
                is_air: false,
                emissive: true,
                is_cross: false,
                block: block_idx,
            };
        }
        let state_str = registry.state_str(state);
        let props = crate::world::registry::parse_props_str(state_str);
        // Chests (single / trapped / ender) are block-entity rendered in vanilla: their block
        // model is empty and the chest mesh comes from the entity texture. Build equivalent
        // geometry here, oriented by the block state's `facing` property.
        if matches!(block_name.as_str(), "chest" | "trapped_chest" | "ender_chest") {
            let facing = props
                .iter()
                .find(|(k, _)| *k == "facing")
                .map(|(_, v)| *v)
                .unwrap_or("north");
            let y_rot = match facing {
                "south" => 0,
                "west" => 270,
                "north" => 180,
                _ => 90,
            };
            let tex = match block_name.as_str() {
                "ender_chest" => "entity/chest/ender",
                "trapped_chest" => "entity/chest/trapped",
                _ => "entity/chest/normal",
            };
            let layer = self.texture_layer(tex);
            let mut quads = self.chest_quads(layer);
            apply_model_def_rotation(&mut quads, 0, y_rot);
            return BakedState {
                quads,
                is_opaque: false,
                is_full_cube: false,
                is_water: false,
                is_air: false,
                emissive: false,
                is_cross: false,
                block: block_idx,
            };
        }
        // Signs are drawn by a block-entity renderer in vanilla (their block model only has a
        // particle texture). Build the board/post geometry from the sign texture sheet so signs
        // render properly, occlude text correctly and cast shadows.
        if block_name.ends_with("_sign") {
            if let Some(quads) = self.sign_quads(&block_name, &props) {
                return BakedState {
                    quads,
                    is_opaque: false,
                    is_full_cube: false,
                    is_water: false,
                    is_air: false,
                    emissive: false,
                    is_cross: false,
                    block: block_idx,
                };
            }
        }
        // Shulker boxes, banners and heads are block-entity/entity-rendered in vanilla; their
        // block models are empty particle-only stubs.
        if let Some(quads) = self.shulker_quads(&block_name) {
            return BakedState {
                quads,
                is_opaque: true,
                is_full_cube: true,
                is_water: false,
                is_air: false,
                emissive: false,
                is_cross: false,
                block: block_idx,
            };
        }
        if let Some(quads) = self.banner_quads(&block_name, &props) {
            return BakedState {
                quads,
                is_opaque: false,
                is_full_cube: false,
                is_water: false,
                is_air: false,
                emissive: false,
                is_cross: false,
                block: block_idx,
            };
        }
        if let Some(quads) = self.skull_quads(&block_name, &props) {
            return BakedState {
                quads,
                is_opaque: false,
                is_full_cube: false,
                is_water: false,
                is_air: false,
                emissive: false,
                is_cross: false,
                block: block_idx,
            };
        }
        if let Some(quads) = self.bed_quads(&block_name, &props) {
            return BakedState {
                quads,
                is_opaque: false,
                is_full_cube: false,
                is_water: false,
                is_air: false,
                emissive: false,
                is_cross: false,
                block: block_idx,
            };
        }
        if block_name == "decorated_pot" {
            if let Some(quads) = self.pot_quads() {
                return BakedState {
                    quads,
                    is_opaque: false,
                    is_full_cube: false,
                    is_water: false,
                    is_air: false,
                    emissive: false,
                    is_cross: false,
                    block: block_idx,
                };
            }
        }
        let mut defs: Vec<ModelDef> = Vec::new();
        if let Some(bs) = self.blockstates.get(&block_name) {
            resolve_blockstate(bs, &props, &mut defs);
        }
        let mut quads: Vec<BakedQuad> = Vec::new();
        let mut full_cube = !defs.is_empty();
        let mut is_cross = false;
        for def in &defs {
            let geom = if def.model == "builtin/missing" {
                Arc::new(ModelGeom { quads: Vec::new(), has_elements: false, full_cube: false, cross: false })
            } else {
                self.model_geom(&def.model)
            };
            if !geom.has_elements || !geom.full_cube {
                full_cube = false;
            }
            if geom.cross {
                is_cross = true;
            }
            let mut qs: Vec<BakedQuad> = geom.quads.clone();
            if qs.is_empty() {
                continue;
            }
            apply_model_def_rotation(&mut qs, def.x, def.y);
            quads.extend(qs);
        }
        if block_name == "bell" {
            self.append_bell_body(&mut quads);
        }
        // Some vanilla blocks (chests, signs, banners, ...) use entity renderers.
        if quads.is_empty() {
            let names = [
                format!("block/{}", block_name),
                format!("block/{}_side", block_name),
                format!("block/{}_planks", block_name),
                format!("block/{}/side", block_name),
            ];
            let mut layer = self.missing_layer;
            for n in &names {
                if self.layer_map.contains_key(n) {
                    layer = self.texture_layer(n);
                    break;
                }
            }
            quads = synth_cube(layer, TintKind::None, self);
            full_cube = true;
        }
        let is_opaque = full_cube && meta.bounding_box == "block" && !meta.transparent && !is_cross && !block_name.contains("leaves");
        BakedState {
            quads,
            is_opaque,
            is_full_cube: full_cube,
            is_water: false,
            is_air: false,
            emissive: meta.emit_light > 0,
            is_cross,
            block: block_idx,
        }
    }

    /// Loads an item sprite for HUD rendering from the vanilla `textures/item` or
    /// `textures/block` folders (or from an item model's layer0 texture).
    /// Appends a quad with explicit normalized UVs (within the layer's atlas tile).
    fn push_uv_quad(
        &self,
        out: &mut Vec<BakedQuad>,
        layer: u32,
        pos: [[f32; 3]; 4],
        uv: [[f32; 2]; 4],
        tint: TintKind,
    ) {
        let mut atlas_uv = [[0.0f32; 2]; 4];
        for i in 0..4 {
            atlas_uv[i] = self.atlas_uv(layer, uv[i][0], uv[i][1]);
        }
        out.push(BakedQuad { pos, uv: atlas_uv, layer, cull: None, tint });
    }

    /// Synthetic bed model (the vanilla block model is an empty particle stub; the bed itself is
    /// entity-rendered from `entity/bed/<color>.png`).
    fn bed_quads(&self, block_name: &str, props: &[(&str, &str)]) -> Option<Vec<BakedQuad>> {
        let color = block_name.strip_suffix("_bed")?;
        let layer = *self.layer_map.get(&format!("entity/bed/{color}"))?;
        let head = props.iter().any(|(k, v)| *k == "part" && *v == "head");
        let facing = props.iter().find(|(k, _)| *k == "facing").map(|(_, v)| *v).unwrap_or("north");
        let y_deg = match facing {
            "east" => 90.0,
            "south" => 0.0,
            "west" => 270.0,
            _ => 180.0,
        };
        let mut quads = Vec::new();
        let (x0, x1, z0, z1) = (0.0f32, 1.0f32, 0.0f32, 1.0f32);
        let y1 = 9.0 / 16.0;
        let (u0, v0, u1, v1) = if head {
            (0.0, 0.0, 28.0 / 64.0, 22.0 / 64.0)
        } else {
            (0.0, 28.0 / 64.0, 28.0 / 64.0, 43.0 / 64.0)
        };
        // Top face (pillow at the head block's outer edge; canonical facing=south).
        self.push_uv_quad(
            &mut quads,
            layer,
            [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]],
            [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
            TintKind::None,
        );
        // Side faces sample the wood frame region of the bed texture.
        let (su0, sv0, su1, sv1) = (28.0 / 64.0, 6.0 / 64.0, 43.0 / 64.0, 21.0 / 64.0);
        let sides: [([[f32; 3]; 4], [[f32; 2]; 4]); 4] = [
            ([[x0, 0.0, z1], [x1, 0.0, z1], [x1, y1, z1], [x0, y1, z1]], [[su0, sv1], [su1, sv1], [su1, sv0], [su0, sv0]]),
            ([[x1, 0.0, z0], [x0, 0.0, z0], [x0, y1, z0], [x1, y1, z0]], [[su0, sv1], [su1, sv1], [su1, sv0], [su0, sv0]]),
            ([[x0, 0.0, z0], [x0, 0.0, z1], [x0, y1, z1], [x0, y1, z0]], [[su0, sv1], [su1, sv1], [su1, sv0], [su0, sv0]]),
            ([[x1, 0.0, z1], [x1, 0.0, z0], [x1, y1, z0], [x1, y1, z1]], [[su0, sv1], [su1, sv1], [su1, sv0], [su0, sv0]]),
        ];
        for (p, uv) in sides {
            self.push_uv_quad(&mut quads, layer, p, uv, TintKind::None);
        }
        rotate_quads_y_deg(&mut quads, y_deg);
        Some(quads)
    }

    /// Synthetic decorated pot (two stacked boxes; base terracotta + side texture).
    fn pot_quads(&self) -> Option<Vec<BakedQuad>> {
        let side = *self.layer_map.get("entity/decorated_pot/decorated_pot_side")?;
        let base = *self.layer_map.get("entity/decorated_pot/decorated_pot_base")?;
        let mut quads = Vec::new();
        let mut add_box = |layer: u32, x0: f32, y0: f32, z0: f32, x1: f32, y1: f32, z1: f32| {
            let p = |x: f32, y: f32, z: f32| [x, y, z];
            let uvs = [[0.0f32, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
            self.push_uv_quad(&mut quads, layer, [p(x0, y0, z1), p(x1, y0, z1), p(x1, y1, z1), p(x0, y1, z1)], uvs, TintKind::None);
            self.push_uv_quad(&mut quads, layer, [p(x1, y0, z0), p(x0, y0, z0), p(x0, y1, z0), p(x1, y1, z0)], uvs, TintKind::None);
            self.push_uv_quad(&mut quads, layer, [p(x0, y0, z0), p(x0, y0, z1), p(x0, y1, z1), p(x0, y1, z0)], uvs, TintKind::None);
            self.push_uv_quad(&mut quads, layer, [p(x1, y0, z1), p(x1, y0, z0), p(x1, y1, z0), p(x1, y1, z1)], uvs, TintKind::None);
            self.push_uv_quad(&mut quads, layer, [p(x0, y1, z1), p(x1, y1, z1), p(x1, y1, z0), p(x0, y1, z0)], uvs, TintKind::None);
            self.push_uv_quad(&mut quads, layer, [p(x0, y0, z0), p(x1, y0, z0), p(x1, y0, z1), p(x0, y0, z1)], uvs, TintKind::None);
        };
        add_box(side, 2.0 / 16.0, 0.0, 2.0 / 16.0, 14.0 / 16.0, 13.0 / 16.0, 14.0 / 16.0);
        add_box(base, 3.0 / 16.0, 13.0 / 16.0, 3.0 / 16.0, 13.0 / 16.0, 1.0, 13.0 / 16.0);
        Some(quads)
    }

    /// Appends the entity-rendered bell body to the jar's bell frame model.
    fn append_bell_body(&self, quads: &mut Vec<BakedQuad>) {
        let Some(&layer) = self.layer_map.get("entity/bell/bell_body") else { return };
        push_tex_cube_quads_wh(
            quads,
            self,
            layer,
            [5.0, 4.0, 5.0],
            [11.0, 11.0, 11.0],
            0.0,
            0.0,
            32.0,
            32.0,
        );
    }

    /// Synthetic vanilla-style shulker box cube (the blockstate model only carries a particle
    /// texture in the vanilla jar; the box itself is entity-rendered from `entity/shulker/`).
    fn shulker_quads(&self, block_name: &str) -> Option<Vec<BakedQuad>> {
        if block_name != "shulker_box" && !block_name.ends_with("_shulker_box") {
            return None;
        }
        let color = block_name.strip_suffix("_shulker_box").unwrap_or("");
        let tex = if block_name == "shulker_box" || color.is_empty() {
            "entity/shulker/shulker".to_string()
        } else {
            format!("entity/shulker/shulker_{color}")
        };
        if !self.layer_map.contains_key(&tex) {
            return None;
        }
        let layer = self.texture_layer(&tex);
        let mut quads = Vec::new();
        push_tex_cube_quads_wh(
            &mut quads,
            self,
            layer,
            [1.0, 0.0, 1.0],
            [15.0, 16.0, 15.0],
            0.0,
            0.0,
            64.0,
            64.0,
        );
        Some(quads)
    }

    fn banner_quads(&self, block_name: &str, props: &[(&str, &str)]) -> Option<Vec<BakedQuad>> {
        let (color_name, wall) = if let Some(c) = block_name.strip_suffix("_wall_banner") {
            (c, true)
        } else if let Some(c) = block_name.strip_suffix("_banner") {
            (c, false)
        } else {
            return None;
        };
        let dye_idx = match color_name {
            "white" => 0,
            "orange" => 1,
            "magenta" => 2,
            "light_blue" => 3,
            "yellow" => 4,
            "lime" => 5,
            "pink" => 6,
            "gray" => 7,
            "light_gray" => 8,
            "cyan" => 9,
            "purple" => 10,
            "blue" => 11,
            "brown" => 12,
            "green" => 13,
            "red" => 14,
            "black" => 15,
            _ => return None,
        };
        let base_layer = *self.layer_map.get("entity/banner_base")?;
        let tint = TintKind::Dye(DYE_COLORS[dye_idx]);
        let mut quads: Vec<BakedQuad> = Vec::new();
        // Banner cloth: square 42x42 px region of banner_base mapped onto a ~0.82 x 1.6 block
        // flag. Two quads so both faces read the pattern the right way round.
        let (x0, x1) = (0.09f32, 0.91f32);
        let (y0, y1) = if wall { (0.55f32, 2.10f32) } else { (0.42f32, 1.98f32) };
        let zf = 0.508f32;
        let zb = 0.492f32;
        let u0 = 0.0f32;
        let v0 = 0.0f32;
        let u1 = 41.5 / 64.0;
        let v1 = 41.5 / 64.0;
        self.push_uv_quad(
            &mut quads,
            base_layer,
            [[x0, y0, zf], [x1, y0, zf], [x1, y1, zf], [x0, y1, zf]],
            [[u0, v1], [u1, v1], [u1, v0], [u0, v0]],
            tint,
        );
        self.push_uv_quad(
            &mut quads,
            base_layer,
            [[x1, y0, zb], [x0, y0, zb], [x0, y1, zb], [x1, y1, zb]],
            [[u1, v1], [u0, v1], [u0, v0], [u1, v0]],
            tint,
        );
        // Wooden pole (standing banners only), sampling the pole strip in banner_base.
        if !wall {
            push_tex_cube_quads(&mut quads, self, base_layer, 7.4, 0.0, 7.4, 8.6, 34.0, 8.6, 44.0, 0.0);
        }
        let y_deg = if wall {
            match props.iter().find(|(k, _)| *k == "facing").map(|(_, v)| *v) {
                Some("east") => 90.0,
                Some("south") => 0.0,
                Some("west") => 270.0,
                _ => 180.0,
            }
        } else {
            let rot = props
                .iter()
                .find(|(k, _)| *k == "rotation")
                .and_then(|(_, v)| v.parse::<f32>().ok())
                .unwrap_or(0.0);
            -rot * 22.5
        };
        rotate_quads_y_deg(&mut quads, y_deg);
        Some(quads)
    }

    fn skull_quads(&self, block_name: &str, props: &[(&str, &str)]) -> Option<Vec<BakedQuad>> {
        let (base, wall) = if let Some(b) = block_name.strip_suffix("_wall_skull") {
            (b, true)
        } else if let Some(b) = block_name.strip_suffix("_wall_head") {
            (b, true)
        } else if let Some(b) = block_name.strip_suffix("_skull") {
            (b, false)
        } else if let Some(b) = block_name.strip_suffix("_head") {
            (b, false)
        } else {
            return None;
        };
        let tex = match base {
            "skeleton" => "entity/skeleton/skeleton",
            "wither_skeleton" => "entity/skeleton/wither_skeleton",
            "zombie" => "entity/zombie/zombie",
            "player" => "entity/player/wide/steve",
            "creeper" => "entity/creeper/creeper",
            "dragon" => "entity/enderdragon/dragon",
            "piglin" => "entity/piglin/piglin",
            _ => return None,
        };
        let layer = *self.layer_map.get(tex)?;
        let mut quads = Vec::new();
        let y0 = if wall { 4.0 } else { 0.0 };
        push_tex_cube_quads_wh(
            &mut quads,
            self,
            layer,
            [4.0, y0, 4.0],
            [12.0, y0 + 8.0, 12.0],
            0.0,
            0.0,
            64.0,
            64.0,
        );
        let y_deg = if wall {
            match props.iter().find(|(k, _)| *k == "facing").map(|(_, v)| *v) {
                Some("east") => 270.0,
                Some("south") => 180.0,
                Some("west") => 90.0,
                _ => 0.0,
            }
        } else {
            let rot = props
                .iter()
                .find(|(k, _)| *k == "rotation")
                .and_then(|(_, v)| v.parse::<f32>().ok())
                .unwrap_or(0.0);
            180.0 - rot * 22.5
        };
        rotate_quads_y_deg(&mut quads, y_deg);
        Some(quads)
    }

    /// Synthesizes vanilla SignBlockEntityRenderer geometry for 1.21.1 sign blocks (standing,
    /// wall, ceiling-hanging, wall-hanging) using the wood's entity sign texture sheet.
    fn sign_quads(&self, block_name: &str, props: &[(&str, &str)]) -> Option<Vec<BakedQuad>> {
        let (wood, variant) = if let Some(w) = block_name.strip_suffix("_wall_hanging_sign") {
            (w, "wall_hanging")
        } else if let Some(w) = block_name.strip_suffix("_hanging_sign") {
            (w, "hanging")
        } else if let Some(w) = block_name.strip_suffix("_wall_sign") {
            (w, "wall")
        } else if let Some(w) = block_name.strip_suffix("_sign") {
            (w, "standing")
        } else {
            return None;
        };
        let hanging = variant == "hanging" || variant == "wall_hanging";
        let wall = variant == "wall" || variant == "wall_hanging";
        let tex_path = if hanging { format!("entity/signs/hanging/{wood}") } else { format!("entity/signs/{wood}") };
        let layer = self.texture_layer(&tex_path);
        if layer == self.missing_layer {
            return None;
        }
        let facing = props.iter().find(|(k, _)| *k == "facing").map(|(_, v)| *v).unwrap_or("south");
        let rot_deg = if wall {
            match facing {
                "south" => 0.0,
                "west" => 90.0,
                "north" => 180.0,
                "east" => 270.0,
                _ => 0.0,
            }
        } else {
            props.iter().find(|(k, _)| *k == "rotation").and_then(|(_, v)| v.parse::<f32>().ok()).unwrap_or(0.0) * 22.5
        };
        let (y0, extra, scale) = if hanging {
            (0.9375f32, [0.0f32, -0.3125, 0.0], 1.0f32)
        } else if wall {
            (0.5f32, [0.0f32, -0.3125, -0.4375], 2.0 / 3.0)
        } else {
            (0.5f32, [0.0f32, 0.0, 0.0], 2.0 / 3.0)
        };
        // Model-space cuboids in entity-model pixels: (min, max, texture u, v). Matches vanilla
        // SignBlockEntityRenderer.getTexturedModelData and HangingSignBlockEntityRenderer.
        let boxes: &[([f32; 3], [f32; 3], f32, f32)] = if hanging {
            &[
                ([-7.0, 0.0, -1.0], [7.0, 10.0, 1.0], 0.0, 12.0),
                ([-8.0, -6.0, -2.0], [8.0, -4.0, 2.0], 0.0, 0.0),
            ]
        } else {
            &[
                ([-12.0, -14.0, -1.0], [12.0, -2.0, 1.0], 0.0, 0.0),
                ([-1.0, -2.0, -1.0], [1.0, 12.0, 1.0], 0.0, 14.0),
            ]
        };
        let a = (-rot_deg).to_radians();
        let (sa, ca) = a.sin_cos();
        let mut out = Vec::new();
        for (mn, mx, tu, tv) in boxes {
            let mut tmp: Vec<BakedQuad> = Vec::new();
            push_tex_cube_quads_wh(&mut tmp, self, layer, *mn, *mx, *tu, *tv, 64.0, 32.0);
            for q in tmp.iter_mut() {
                for p in q.pos.iter_mut() {
                    let px = p[0] * 16.0;
                    let py = p[1] * 16.0;
                    let pz = p[2] * 16.0;
                    // Vanilla: translate(0.5, y0, 0.5) * rotY(-deg) * translate(extra) * scale(S, -S, -S) * (px/16)
                    let lx = extra[0] + px * scale / 16.0;
                    let ly = extra[1] - py * scale / 16.0;
                    let lz = extra[2] - pz * scale / 16.0;
                    let rx = lx * ca + lz * sa;
                    let rz = -lx * sa + lz * ca;
                    *p = [0.5 + rx, y0 + ly, 0.5 + rz];
                }
            }
            out.extend(tmp);
        }
        Some(out)
    }

    /// Samples a pixel from a 32x32 atlas tile (u,v in 0..1, v down).
    fn sample_layer(&self, layer: u32, u: f32, v: f32) -> [u8; 4] {
        let col = layer % ATLAS_COLS;
        let row = layer / ATLAS_COLS;
        let px = (u.clamp(0.0, 0.9999) * ATLAS_TILE as f32) as u32;
        let py = (v.clamp(0.0, 0.9999) * ATLAS_TILE as f32) as u32;
        let x = col * ATLAS_STRIDE + ATLAS_PAD + px;
        let y = row * ATLAS_STRIDE + ATLAS_PAD + py;
        let i = ((y * ATLAS_SIZE + x) * 4) as usize;
        if i + 4 <= self.atlas_rgba.len() {
            [self.atlas_rgba[i], self.atlas_rgba[i + 1], self.atlas_rgba[i + 2], self.atlas_rgba[i + 3]]
        } else {
            [0, 0, 0, 0]
        }
    }

    /// Renders a little isometric cube icon for full-cube block items, vanilla style.
    fn iso_cube_icon(&self, up: &BakedQuad, south: &BakedQuad, east: &BakedQuad) -> (u32, u32, Vec<u8>) {
        let size = 48usize;
        let mut out = vec![0u8; size * size * 4];
        // (origin, e1, e2, uv origin, u direction, v direction, shading, layer, tint)
        let t_top = [24.0f32, 3.0];
        let t_right = [45.0f32, 14.0];
        let t_left = [3.0f32, 14.0];
        let t_center = [24.0f32, 25.0];
        let t_lb = [3.0f32, 36.0];
        let t_cb = [24.0f32, 47.0];
        let sub = |a: [f32; 2], b: [f32; 2]| [a[0] - b[0], a[1] - b[1]];
        // Face parameters: origin, edge1 (u axis), edge2 (v axis), shade, source quad.
        let faces: [([f32; 2], [f32; 2], [f32; 2], f32, &BakedQuad); 3] = [
            (t_top, sub(t_right, t_top), sub(t_left, t_top), 1.0, up),
            (t_left, sub(t_center, t_left), sub(t_lb, t_left), 0.80, south),
            (t_center, sub(t_right, t_center), sub(t_cb, t_center), 0.62, east),
        ];
        for y in 0..size {
            for x in 0..size {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                for (origin, e1, e2, shade, quad) in faces {
                    let det = e1[0] * e2[1] - e1[1] * e2[0];
                    if det.abs() < 1e-4 {
                        continue;
                    }
                    let dx = px - origin[0];
                    let dy = py - origin[1];
                    let s = (dx * e2[1] - dy * e2[0]) / det;
                    let t = (e1[0] * dy - e1[1] * dx) / det;
                    if s >= 0.0 && s < 1.0 && t >= 0.0 && t < 1.0 {
                        let tex = self.sample_layer(quad.layer, s, t);
                        if tex[3] < 32 {
                            continue;
                        }
                        let tint = quad.tint.rgb();
                        let a = tex[3] as f32 / 255.0;
                        let r = (tex[0] as f32 * (tint[0] as f32 / 255.0) * shade).clamp(0.0, 255.0) as u8;
                        let g = (tex[1] as f32 * (tint[1] as f32 / 255.0) * shade).clamp(0.0, 255.0) as u8;
                        let b = (tex[2] as f32 * (tint[2] as f32 / 255.0) * shade).clamp(0.0, 255.0) as u8;
                        let i = (y * size + x) * 4;
                        out[i] = r;
                        out[i + 1] = g;
                        out[i + 2] = b;
                        out[i + 3] = (a * 255.0) as u8;
                        break;
                    }
                }
            }
        }
        (size as u32, size as u32, out)
    }

    pub fn item_icon(&self, registry: &Registry, item_name: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.item_icon_variant(registry, item_name, None, false)
    }

    /// Builds the 32x32 HUD/hand icon for an item. `layer0_tint` recolours the first model layer
    /// (potion liquid, dyed leather armour); `glint` adds an enchantment sheen.
    pub fn item_icon_variant(
        &self,
        registry: &Registry,
        item_name: &str,
        layer0_tint: Option<[u8; 3]>,
        glint: bool,
    ) -> Option<(u32, u32, Vec<u8>)> {
        if item_name == "air" || item_name.is_empty() {
            return None;
        }
        // Full-cube block items get a true isometric cube icon.
        if let Some(def_state) = registry.default_state(item_name) {
            let model = self.state_model(def_state, registry);
            if model.is_full_cube && !model.is_water && !model.is_cross && model.quads.len() >= 6 {
                let mut up = None;
                let mut south = None;
                let mut east = None;
                for q in &model.quads {
                    match q.cull {
                        Some(1) => up = Some(q),
                        Some(3) => south = Some(q),
                        Some(5) => east = Some(q),
                        _ => {}
                    }
                }
                if let (Some(up), Some(south), Some(east)) = (up, south, east) {
                    // Only use the iso path if none of the three faces is a missing texture.
                    if up.layer != self.missing_layer && south.layer != self.missing_layer && east.layer != self.missing_layer {
                        let (w, h, mut rgba) = self.iso_cube_icon(up, south, east);
                        if glint {
                            apply_icon_glint(&mut rgba, w, h);
                        }
                        return Some((w, h, rgba));
                    }
                }
            }
        }
        // Layered generated models (e.g. potions: layer0 liquid + layer1 bottle, tipped arrows,
        // leather armour with trims): merge the full parent texture map and composite every layer.
        if let Some(mut map) = self.item_model_textures(item_name) {
            let mut layers: Vec<String> = Vec::new();
            for key in ["layer0", "layer1", "layer2", "layer3", "layer4"] {
                if let Some(v) = map.get(key).cloned() {
                    let mut t = v;
                    for _ in 0..8 {
                        if let Some(rest) = t.strip_prefix('#') {
                            match map.get(rest) {
                                Some(n) => t = n.clone(),
                                None => break,
                            }
                        } else {
                            break;
                        }
                    }
                    if !t.starts_with('#') {
                        layers.push(t.strip_prefix("minecraft:").unwrap_or(&t).to_string());
                    }
                }
            }
            if !layers.is_empty() {
                let mut out: Option<Vec<u8>> = None;
                for (li, cand) in layers.iter().enumerate() {
                    let path = format!("assets/minecraft/textures/{cand}.png");
                    let Some(bytes) = self.read_jar_file(&path) else { continue };
                    let Ok((w, h, rgba)) = parse_png_rgba(&bytes) else { continue };
                    let frame_h = if h > w && h % w == 0 { w } else { h };
                    let mut layer = resize_nearest(&rgba, w, frame_h, 32, 32);
                    if li == 0 {
                        if let Some(tint) = layer0_tint {
                            for px in layer.chunks_exact_mut(4) {
                                for c in 0..3 {
                                    px[c] = ((px[c] as u32 * tint[c] as u32) / 255) as u8;
                                }
                            }
                        }
                    }
                    match out.as_mut() {
                        Some(dst) => {
                            for i in 0..dst.len() / 4 {
                                let sa = layer[i * 4 + 3] as u32;
                                if sa == 0 {
                                    continue;
                                }
                                let da = dst[i * 4 + 3] as u32;
                                let out_a = sa + da * (255 - sa) / 255;
                                for c in 0..3 {
                                    let sc = layer[i * 4 + c] as u32 * sa;
                                    let dc = dst[i * 4 + c] as u32 * da * (255 - sa) / 255;
                                    dst[i * 4 + c] = if out_a > 0 { ((sc + dc) / out_a).min(255) as u8 } else { 0 };
                                }
                                dst[i * 4 + 3] = out_a.min(255) as u8;
                            }
                        }
                        None => out = Some(layer),
                    }
                }
                if let Some(mut rgba) = out {
                    if glint {
                        apply_icon_glint(&mut rgba, 32, 32);
                    }
                    return Some((32, 32, rgba));
                }
            }
        }
        let mut candidates: Vec<String> = Vec::new();
        let model_path = format!("assets/minecraft/models/item/{item_name}.json");
        if let Some(data) = self.read_jar_file(&model_path) {
            if let Ok(v) = serde_json::from_slice::<Value>(&data) {
                let mut map: HashMap<String, String> = HashMap::new();
                collect_inline_textures(&v, &mut map);
                if let Some(l0) = map.get("layer0").or_else(|| map.get("texture")).or_else(|| map.get("particle")) {
                    let mut t = l0.clone();
                    for _ in 0..8 {
                        if let Some(rest) = t.strip_prefix('#') {
                            match map.get(rest) {
                                Some(n) => t = n.clone(),
                                None => break,
                            }
                        } else {
                            break;
                        }
                    }
                    let t = t.strip_prefix("minecraft:").unwrap_or(&t).to_string();
                    if !t.starts_with('#') {
                        candidates.push(t);
                    }
                }
            }
        }
        candidates.push(format!("item/{item_name}"));
        candidates.push(format!("block/{item_name}"));
        // Block items: if the blockstate's default model has a single obvious texture, try it.
        if let Some(def_state) = registry.default_state(item_name) {
            let state_str = registry.state_str(def_state);
            let bn = registry.state_name(def_state);
            if let Some(bs) = self.blockstates.get(bn) {
                let props = crate::world::registry::parse_props_str(state_str);
                let mut defs = Vec::new();
                resolve_blockstate(bs, &props, &mut defs);
                if let Some(def) = defs.first() {
                    if let Some(map) = self.merged_textures.get(&def.model) {
                        for key in ["all", "side", "top", "particle", "end"] {
                            if let Some(concrete) = resolve_texture_var(map, &format!("#{key}"), 0) {
                                let p = concrete.strip_prefix("minecraft:").unwrap_or(&concrete).to_string();
                                if p.starts_with("block/") {
                                    candidates.push(p);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        for cand in candidates {
            let path = format!("assets/minecraft/textures/{cand}.png");
            if let Some(bytes) = self.read_jar_file(&path) {
                if let Ok((w, h, rgba)) = parse_png_rgba(&bytes) {
                    let frame_h = if h > w && h % w == 0 { w } else { h };
                    let mut scaled = resize_nearest(&rgba, w, frame_h, 32, 32);
                    if let Some(tint) = layer0_tint {
                        for px in scaled.chunks_exact_mut(4) {
                            for c in 0..3 {
                                px[c] = ((px[c] as u32 * tint[c] as u32) / 255) as u8;
                            }
                        }
                    }
                    if glint {
                        apply_icon_glint(&mut scaled, 32, 32);
                    }
                    return Some((32, 32, scaled));
                }
            }
        }
        None
    }

    /// Merges the `textures` maps of an item model and its parent chain.
    fn item_model_textures(&self, item_name: &str) -> Option<HashMap<String, String>> {
        let mut chain: Vec<Value> = Vec::new();
        let mut cur = format!("assets/minecraft/models/item/{item_name}.json");
        for _ in 0..8 {
            let data = self.read_jar_file(&cur)?;
            let v: Value = serde_json::from_slice(&data).ok()?;
            let parent = v.get("parent").and_then(|p| p.as_str()).map(|s| s.to_string());
            chain.push(v);
            match parent {
                Some(p) => {
                    let p = p.strip_prefix("minecraft:").unwrap_or(&p);
                    if p.starts_with("builtin/") {
                        break;
                    }
                    if !p.starts_with("item/") && !p.starts_with("block/") {
                        break;
                    }
                    cur = format!("assets/minecraft/models/{p}.json");
                }
                None => break,
            }
        }
        let mut map: HashMap<String, String> = HashMap::new();
        for v in chain.iter().rev() {
            if let Some(tex) = v.get("textures").and_then(|t| t.as_object()) {
                for (k, val) in tex {
                    if let Some(s) = val.as_str() {
                        map.insert(k.clone(), s.to_string());
                    }
                }
            }
        }
        if map.is_empty() {
            None
        } else {
            Some(map)
        }
    }

    pub fn item_display_name(&self, registry: &Registry, item_name: &str) -> String {
        let block_key = format!("block.minecraft.{item_name}");
        if let Some(v) = self.lang.get(&block_key) {
            return v.clone();
        }
        let item_key = format!("item.minecraft.{item_name}");
        if let Some(v) = self.lang.get(&item_key) {
            return v.clone();
        }
        if let Some(idx) = registry.item_index.get(item_name) {
            let _ = idx;
        }
        item_name.replace('_', " ")
    }
}

fn collect_inline_textures(v: &Value, out: &mut HashMap<String, String>) {
    if let Some(tex) = v.get("textures").and_then(|t| t.as_object()) {
        for (k, val) in tex {
            if let Some(s) = val.as_str() {
                out.entry(k.clone()).or_insert_with(|| s.to_string());
            }
        }
    }
    if let Some(parent) = v.get("parent").and_then(|p| p.as_str()) {
        if let Some(rest) = parent.strip_prefix("item/") {
            let _ = rest;
        }
    }
}

fn resolve_texture_var(map: &HashMap<String, String>, start: &str, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    let key = start.strip_prefix('#')?;
    let val = map.get(key)?;
    if let Some(rest) = val.strip_prefix('#') {
        resolve_texture_var(map, &format!("#{rest}"), depth + 1)
    } else {
        Some(val.clone())
    }
}

fn tint_for(texture: &str, model_id: &str, tintindex: i64) -> TintKind {
    // Foliage and grass tinting is applied to faces whose model requests tintindex 0.
    if texture.contains("leaves") || model_id.contains("leaves") {
        if model_id.contains("birch_leaves") || texture.contains("birch_leaves") {
            return TintKind::Birch;
        }
        if model_id.contains("spruce_leaves") || texture.contains("spruce_leaves") {
            return TintKind::Spruce;
        }
        return TintKind::Foliage;
    }
    if texture.contains("water") {
        return TintKind::Water;
    }
    if tintindex < 0 {
        return TintKind::None;
    }
    if texture.contains("grass")
        || texture.contains("fern")
        || texture.contains("vine")
        || texture.contains("sugar_cane")
        || texture.contains("lily_pad")
        || texture.contains("moss")
        || texture.contains("big_dripleaf")
        || model_id.contains("grass")
        || model_id.contains("fern")
        || model_id.contains("vine")
    {
        return TintKind::Grass;
    }
    TintKind::None
}

fn collect_models_from_blockstate(v: &Value, out: &mut Vec<String>) {
    if let Some(variants) = v.get("variants").and_then(|x| x.as_object()) {
        for val in variants.values() {
            collect_apply_models(val, out, false);
        }
    }
    if let Some(parts) = v.get("multipart").and_then(|x| x.as_array()) {
        for part in parts {
            if let Some(apply) = part.get("apply") {
                collect_apply_models(apply, out, true);
            }
        }
    }
}

fn collect_apply_models(v: &Value, out: &mut Vec<String>, all: bool) {
    if let Some(arr) = v.as_array() {
        if all {
            for item in arr {
                collect_apply_models(item, out, false);
            }
        } else if let Some(first) = arr.first() {
            collect_apply_models(first, out, false);
        }
    } else if let Some(m) = v.get("model").and_then(|m| m.as_str()) {
        out.push(normalize_model_id(m));
    }
}

#[derive(Debug, Clone)]
struct ModelDef {
    model: String,
    x: i32,
    y: i32,
}

fn resolve_blockstate(bs: &Value, state_props: &[(&str, &str)], out: &mut Vec<ModelDef>) {
    if let Some(variants) = bs.get("variants").and_then(|v| v.as_object()) {
        // Pick the matching variant with the highest number of constrained properties.
        let mut best: Option<(usize, &Value)> = None;
        for (key, val) in variants {
            if key.is_empty() {
                if best.is_none() {
                    best = Some((0, val));
                }
                continue;
            }
            let mut matches = true;
            let mut count = 0usize;
            for (k, v) in crate::world::registry::parse_props_str(&format!("[{key}]")) {
                count += 1;
                match state_props.iter().find(|(sk, _)| *sk == k) {
                    Some((_, sv)) if *sv == v => {}
                    _ => {
                        matches = false;
                        break;
                    }
                }
            }
            if matches && best.map(|(c, _)| count > c).unwrap_or(true) {
                best = Some((count, val));
            }
        }
        if let Some((_, val)) = best {
            push_variant(val, out, false);
        }
    } else if let Some(parts) = bs.get("multipart").and_then(|v| v.as_array()) {
        for part in parts {
            let applies = part
                .get("when")
                .map(|w| eval_when(w, state_props))
                .unwrap_or(true);
            if applies {
                if let Some(apply) = part.get("apply") {
                    push_variant(apply, out, true);
                }
            }
        }
    }
}

fn push_variant(v: &Value, out: &mut Vec<ModelDef>, all: bool) {
    let one = |val: &Value, out: &mut Vec<ModelDef>| {
        if let Some(m) = val.get("model").and_then(|m| m.as_str()) {
            out.push(ModelDef {
                model: normalize_model_id(m),
                x: val.get("x").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
                y: val.get("y").and_then(|y| y.as_i64()).unwrap_or(0) as i32,
            });
        }
    };
    if let Some(arr) = v.as_array() {
        if all {
            for item in arr {
                one(item, out);
            }
        } else if let Some(first) = arr.first() {
            one(first, out);
        }
    } else {
        one(v, out);
    }
}

fn eval_when(when: &Value, props: &[(&str, &str)]) -> bool {
    if let Some(or) = when.get("OR").and_then(|x| x.as_array()) {
        return or.iter().any(|w| eval_when(w, props));
    }
    if let Some(and) = when.get("AND").and_then(|x| x.as_array()) {
        return and.iter().all(|w| eval_when(w, props));
    }
    let Some(obj) = when.as_object() else { return true };
    for (k, cond) in obj {
        if k == "OR" || k == "AND" {
            continue;
        }
        let Some((_, actual)) = props.iter().find(|(pk, _)| pk == k) else { return false };
        let ok = match cond {
            Value::String(s) => s == actual,
            Value::Array(a) => a.iter().any(|x| x.as_str() == Some(*actual)),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn read_vec3(v: Option<&Value>) -> Option<[f32; 3]> {
    let a = v?.as_array()?;
    if a.len() < 3 {
        return None;
    }
    Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32])
}

fn read_uv(v: Option<&Value>) -> Option<[f32; 4]> {
    let a = v?.as_array()?;
    if a.len() < 4 {
        return None;
    }
    Some([
        a[0].as_f64()? as f32,
        a[1].as_f64()? as f32,
        a[2].as_f64()? as f32,
        a[3].as_f64()? as f32,
    ])
}

fn normalize_uv(uv: [f32; 4]) -> (f32, f32, f32, f32) {
    let mut u0 = uv[0] / 16.0;
    let mut v0 = uv[1] / 16.0;
    let mut u1 = uv[2] / 16.0;
    let mut v1 = uv[3] / 16.0;
    if u0 > u1 {
        std::mem::swap(&mut u0, &mut u1);
    }
    if v0 > v1 {
        std::mem::swap(&mut v0, &mut v1);
    }
    (u0.clamp(0.0, 1.0), v0.clamp(0.0, 1.0), u1.clamp(0.0, 1.0), v1.clamp(0.0, 1.0))
}

fn rotate_uv(uv: [f32; 4], rot: i32) -> [f32; 4] {
    // Rotate the UV rectangle clockwise by 90-degree steps within 0..16.
    let r = ((rot / 90) % 4 + 4) % 4;
    match r {
        1 => [uv[1], 16.0 - uv[2], uv[3], 16.0 - uv[0]],
        2 => [16.0 - uv[2], 16.0 - uv[3], 16.0 - uv[0], 16.0 - uv[1]],
        3 => [16.0 - uv[3], uv[0], 16.0 - uv[1], uv[2]],
        _ => uv,
    }
}

fn face_name_to_dir(name: &str) -> Option<u8> {
    match name {
        "down" => Some(FACE_DOWN),
        "up" => Some(FACE_UP),
        "north" => Some(FACE_NORTH),
        "south" => Some(FACE_SOUTH),
        "west" => Some(FACE_WEST),
        "east" => Some(FACE_EAST),
        _ => None,
    }
}

fn dir_to_face_name(d: u8) -> &'static str {
    FACE_NAMES[d as usize]
}

fn default_uv(dir: u8, from: &[f32; 3], to: &[f32; 3]) -> [f32; 4] {
    let [x1, y1, z1] = *from;
    let [x2, y2, z2] = *to;
    match dir {
        FACE_DOWN => [x1, 16.0 - z2, x2, 16.0 - z1],
        FACE_UP => [x1, z1, x2, z2],
        FACE_NORTH => [16.0 - x2, 16.0 - y2, 16.0 - x1, 16.0 - y1],
        FACE_SOUTH => [x1, 16.0 - y2, x2, 16.0 - y1],
        FACE_WEST => [z1, 16.0 - y2, z2, 16.0 - y1],
        FACE_EAST => [16.0 - z2, 16.0 - y2, 16.0 - z1, 16.0 - y1],
        _ => [0.0, 0.0, 16.0, 16.0],
    }
}

/// Returns the 4 corner positions in CCW order as seen from outside, matching
/// UV corner order [bottom-left, bottom-right, top-right, top-left].
/// Emits the six faces of a box (pixel units, Y up, 0..16 = one block) using the standard
/// vanilla cube texture net (`tu, tv` = texture offset in a 64x64 entity texture).
#[allow(clippy::too_many_arguments)]
fn push_tex_cube_quads(
    out: &mut Vec<BakedQuad>,
    assets: &Assets,
    layer: u32,
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    tu: f32,
    tv: f32,
) {
    let (w, h, d) = (x1 - x0, y1 - y0, z1 - z0);
    let s = 1.0 / 16.0;
    let mut push = |ru: f32, rv: f32, rw: f32, rh: f32, verts: [[f32; 3]; 4]| {
        let (u0, u1) = (ru / 64.0, (ru + rw) / 64.0);
        let (v0, v1) = (rv / 64.0, (rv + rh) / 64.0);
        let corners = [(u0, v1), (u1, v1), (u1, v0), (u0, v0)];
        let mut pos = [[0.0f32; 3]; 4];
        let mut uv = [[0.0f32; 2]; 4];
        for i in 0..4 {
            pos[i] = [verts[i][0] * s, verts[i][1] * s, verts[i][2] * s];
            uv[i] = assets.atlas_uv(layer, corners[i].0, corners[i].1);
        }
        out.push(BakedQuad { pos, uv, layer, cull: None, tint: TintKind::None });
    };
    // Ordering matches `face_vertices`: down, up, north (-Z), south (+Z), west (-X), east (+X).
    push(tu + d + w, tv, w, d, [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]]);
    push(tu + d, tv, w, d, [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]]);
    push(tu + d, tv + d, w, h, [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]]);
    push(tu + 2.0 * d + w, tv + d, w, h, [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]]);
    push(tu + d + w, tv + d, d, h, [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]]);
    push(tu, tv + d, d, h, [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]]);
}

/// Texture-mapped cuboid quads in pixel space (1/16 block units), with arbitrary texture sheet
/// dimensions (u normalized by tex_w, v by tex_h).
#[allow(clippy::too_many_arguments)]
fn push_tex_cube_quads_wh(
    out: &mut Vec<BakedQuad>,
    assets: &Assets,
    layer: u32,
    mn: [f32; 3],
    mx: [f32; 3],
    tu: f32,
    tv: f32,
    tex_w: f32,
    tex_h: f32,
) {
    let (x0, y0, z0) = (mn[0], mn[1], mn[2]);
    let (x1, y1, z1) = (mx[0], mx[1], mx[2]);
    let (w, h, d) = (x1 - x0, y1 - y0, z1 - z0);
    let s = 1.0 / 16.0;
    let mut push = |ru: f32, rv: f32, rw: f32, rh: f32, verts: [[f32; 3]; 4]| {
        let (u0, u1) = (ru / tex_w, (ru + rw) / tex_w);
        let (v0, v1) = (rv / tex_h, (rv + rh) / tex_h);
        let corners = [(u0, v1), (u1, v1), (u1, v0), (u0, v0)];
        let mut pos = [[0.0f32; 3]; 4];
        let mut uv = [[0.0f32; 2]; 4];
        for i in 0..4 {
            pos[i] = [verts[i][0] * s, verts[i][1] * s, verts[i][2] * s];
            uv[i] = assets.atlas_uv(layer, corners[i].0.clamp(0.0, 1.0), corners[i].1.clamp(0.0, 1.0));
        }
        out.push(BakedQuad { pos, uv, layer, cull: None, tint: TintKind::None });
    };
    // Ordering matches face_vertices: down, up, north (-Z), south (+Z), west (-X), east (+X).
    push(tu + d + w, tv, w, d, [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]]);
    push(tu + d, tv, w, d, [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]]);
    push(tu + d, tv + d, w, h, [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]]);
    push(tu + 2.0 * d + w, tv + d, w, h, [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]]);
    push(tu + d + w, tv + d, d, h, [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]]);
    push(tu, tv + d, d, h, [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]]);
}

fn face_vertices(dir: u8, from: &[f32; 3], to: &[f32; 3]) -> [[f32; 3]; 4] {
    let [x1, y1, z1] = *from;
    let [x2, y2, z2] = *to;
    match dir {
        FACE_DOWN => [
            [x1, y1, z1],
            [x2, y1, z1],
            [x2, y1, z2],
            [x1, y1, z2],
        ],
        FACE_UP => [
            [x1, y2, z2],
            [x2, y2, z2],
            [x2, y2, z1],
            [x1, y2, z1],
        ],
        FACE_NORTH => [
            [x2, y1, z1],
            [x1, y1, z1],
            [x1, y2, z1],
            [x2, y2, z1],
        ],
        FACE_SOUTH => [
            [x1, y1, z2],
            [x2, y1, z2],
            [x2, y2, z2],
            [x1, y2, z2],
        ],
        FACE_WEST => [
            [x1, y1, z1],
            [x1, y1, z2],
            [x1, y2, z2],
            [x1, y2, z1],
        ],
        FACE_EAST => [
            [x2, y1, z2],
            [x2, y1, z1],
            [x2, y2, z1],
            [x2, y2, z2],
        ],
        _ => [[0.0; 3]; 4],
    }
}

#[derive(Debug, Clone, Copy)]
struct ElementRotation {
    origin: [f32; 3],
    axis: u8, // 0=x, 1=y, 2=z
    angle: f32,
    rescale: bool,
}

fn parse_element_rotation(v: &Value) -> Option<ElementRotation> {
    let origin = read_vec3(v.get("origin"))?;
    let axis = match v.get("axis")?.as_str()? {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        _ => return None,
    };
    let angle = v.get("angle")?.as_f64()? as f32;
    let rescale = v.get("rescale").and_then(|r| r.as_bool()).unwrap_or(false);
    Some(ElementRotation { origin, axis, angle, rescale })
}

impl ElementRotation {
    fn apply(&self, p: [f32; 3], _from: &[f32; 3], _to: &[f32; 3]) -> [f32; 3] {
        let a = (self.angle as f32).to_radians();
        let (s, c) = a.sin_cos();
        let v = [p[0] - self.origin[0], p[1] - self.origin[1], p[2] - self.origin[2]];
        let mut r = match self.axis {
            0 => [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c],
            1 => [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c],
            _ => [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]],
        };
        if self.rescale {
            // Vanilla stretches the plane perpendicular to the rotation axis so a 45-degree
            // rotated element still spans its original bounding box (used by cross models).
            let k = 1.0 / c.abs().max(0.01);
            match self.axis {
                0 => {
                    r[1] *= k;
                    r[2] *= k;
                }
                1 => {
                    r[0] *= k;
                    r[2] *= k;
                }
                _ => {
                    r[0] *= k;
                    r[1] *= k;
                }
            }
        }
        [self.origin[0] + r[0], self.origin[1] + r[1], self.origin[2] + r[2]]
    }
    fn rotate_dir(&self, dir: u8) -> Option<u8> {
        let v = FACE_DIRS[dir as usize];
        let vf = [v.0 as f32, v.1 as f32, v.2 as f32];
        let a = (self.angle as f32).to_radians();
        let (s, c) = a.sin_cos();
        let r = match self.axis {
            0 => [vf[0], vf[1] * c - vf[2] * s, vf[1] * s + vf[2] * c],
            1 => [vf[0] * c + vf[2] * s, vf[1], -vf[0] * s + vf[2] * c],
            _ => [vf[0] * c - vf[1] * s, vf[0] * s + vf[1] * c, vf[2]],
        };
        snap_dir(r)
    }
}

fn snap_dir(v: [f32; 3]) -> Option<u8> {
    let mut best = 0usize;
    let mut best_dot = -2.0f32;
    for (i, d) in FACE_DIRS.iter().enumerate() {
        let dot = v[0] * d.0 as f32 + v[1] * d.1 as f32 + v[2] * d.2 as f32;
        if dot > best_dot {
            best_dot = dot;
            best = i;
        }
    }
    if best_dot > 0.99 {
        Some(best as u8)
    } else {
        None
    }
}

/// Rotates already-built block-space quads around the block center (Y axis only).
fn rotate_quads_y_deg(quads: &mut [BakedQuad], y_deg: f32) {
    if y_deg == 0.0 {
        return;
    }
    let ry = y_deg.to_radians();
    let (sy, cy) = ry.sin_cos();
    for q in quads.iter_mut() {
        for p in q.pos.iter_mut() {
            let px = p[0] - 0.5;
            let pz = p[2] - 0.5;
            let nx = px * cy + pz * sy;
            let nz = -px * sy + pz * cy;
            p[0] = nx + 0.5;
            p[2] = nz + 0.5;
        }
    }
}

fn apply_model_def_rotation(quads: &mut [BakedQuad], x_deg: i32, y_deg: i32) {
    if x_deg == 0 && y_deg == 0 {
        return;
    }
    let rx = (x_deg as f32).to_radians();
    let ry = (y_deg as f32).to_radians();
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    for q in quads.iter_mut() {
        for p in q.pos.iter_mut() {
            let mut px = p[0] - 0.5;
            let mut py = p[1] - 0.5;
            let mut pz = p[2] - 0.5;
            // X rotation first, then Y rotation (matches vanilla BlockModelRotation).
            let (ny, nz) = (py * cx - pz * sx, py * sx + pz * cx);
            py = ny;
            pz = nz;
            let (nx, nz2) = (px * cy + pz * sy, -px * sy + pz * cy);
            px = nx;
            pz = nz2;
            p[0] = px + 0.5;
            p[1] = py + 0.5;
            p[2] = pz + 0.5;
        }
        if let Some(c) = q.cull {
            let v = FACE_DIRS[c as usize];
            let (mut x, mut y, mut z) = (v.0 as f32, v.1 as f32, v.2 as f32);
            let (ny, nz) = (y * cx - z * sx, y * sx + z * cx);
            y = ny;
            z = nz;
            let (nx, nz2) = (x * cy + z * sy, -x * sy + z * cy);
            x = nx;
            z = nz2;
            q.cull = snap_dir([x, y, z]);
        }
    }
}

fn synth_cube(layer: u32, tint: TintKind, assets: &Assets) -> Vec<BakedQuad> {
    let mut out = Vec::with_capacity(6);
    for dir in 0..6u8 {
        let verts = face_vertices(dir, &[0.0, 0.0, 0.0], &[16.0, 16.0, 16.0]);
        let mut pos = [[0.0f32; 3]; 4];
        let mut uv = [[0.0f32; 2]; 4];
        let corners = [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)];
        for i in 0..4 {
            pos[i] = [verts[i][0] / 16.0, verts[i][1] / 16.0, verts[i][2] / 16.0];
            uv[i] = assets.atlas_uv(layer, corners[i].0, corners[i].1);
        }
        out.push(BakedQuad {
            pos,
            uv,
            layer,
            cull: Some(dir),
            tint,
        });
    }
    out
}

fn missing_texture() -> Vec<u8> {
    let mut v = vec![0u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            let c = if ((x / 4) + (y / 4)) % 2 == 0 { [248, 0, 248, 255] } else { [18, 18, 18, 255] };
            let i = (y * 16 + x) * 4;
            v[i..i + 4].copy_from_slice(&c);
        }
    }
    v
}

fn fill_tile(atlas: &mut [u8], layer: u32, rgba: &[u8], sw: u32, sh: u32) {
    let scaled = resize_nearest(rgba, sw, sh, ATLAS_TILE, ATLAS_TILE);
    fill_tile_scaled(atlas, layer, &scaled, ATLAS_TILE, ATLAS_TILE);
}

fn fill_tile_scaled(atlas: &mut [u8], layer: u32, scaled: &[u8], _sw: u32, _sh: u32) {
    let col = layer % ATLAS_COLS;
    let row = layer / ATLAS_COLS;
    let base_x = (col * ATLAS_STRIDE) as i32;
    let base_y = (row * ATLAS_STRIDE) as i32;
    let tile = ATLAS_TILE as i32;
    let pad = ATLAS_PAD as i32;
    let size = ATLAS_SIZE as i32;
    for py in -pad..tile + pad {
        let sy = py.clamp(0, tile - 1);
        for px in -pad..tile + pad {
            let sx = px.clamp(0, tile - 1);
            let dx = base_x + pad + px;
            let dy = base_y + pad + py;
            if dx < 0 || dy < 0 || dx >= size || dy >= size {
                continue;
            }
            let si = ((sy * tile + sx) * 4) as usize;
            let di = ((dy * size + dx) * 4) as usize;
            atlas[di..di + 4].copy_from_slice(&scaled[si..si + 4]);
        }
    }
}

/// Full 1.21.1 icon name -> directory mapping helper used by tests/docs.
pub fn _unused_face_name(d: u8) -> &'static str {
    dir_to_face_name(d)
}
