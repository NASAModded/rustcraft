//! Vanilla 1.21.1 block-state / item registry embedded in the binary.
//! Generated from the official 1.21.1 data generator reports.

use anyhow::{anyhow, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct BlockMeta {
    pub hardness: f32,
    #[serde(rename = "boundingBox")]
    pub bounding_box: String,
    pub transparent: bool,
    pub material: String,
    #[serde(rename = "stackSize")]
    pub stack_size: i32,
    pub diggable: bool,
    #[serde(rename = "emitLight")]
    pub emit_light: u8,
    #[serde(rename = "filterLight")]
    pub filter_light: u8,
    #[serde(rename = "displayName")]
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
struct RawRegistry {
    blocks: Vec<String>,
    states: Vec<String>,
    meta: HashMap<String, BlockMeta>,
    items: Vec<String>,
    #[serde(rename = "defaultBlockState")]
    default_block_state: HashMap<String, u32>,
}

pub struct Registry {
    raw: RawRegistry,
    pub state_block: Vec<u16>,
    pub block_meta: Vec<BlockMeta>,
    pub block_index: HashMap<String, u16>,
    pub items: Vec<String>,
    pub item_index: HashMap<String, u32>,
    pub default_states: HashMap<String, u32>,
    pub air: u16,
    pub water_state: u32,
    pub lava_state: u32,
    /// Per-state collision boxes (built once at load).
    pub collisions: crate::world::shapes::CollisionTable,
}

impl Registry {
    pub fn load() -> Result<Self> {
        let raw: RawRegistry = serde_json::from_str(include_str!("../../resources/registry.json"))?;
        let mut block_index = HashMap::with_capacity(raw.blocks.len());
        let mut block_meta = Vec::with_capacity(raw.blocks.len());
        for (i, b) in raw.blocks.iter().enumerate() {
            block_index.insert(b.clone(), i as u16);
            let meta = raw
                .meta
                .get(b)
                .cloned()
                .ok_or_else(|| anyhow!("missing block meta for {b}"))?;
            block_meta.push(meta);
        }
        let mut state_block = Vec::with_capacity(raw.states.len());
        for s in &raw.states {
            let name = s.split('[').next().unwrap_or(s);
            let idx = *block_index
                .get(name)
                .ok_or_else(|| anyhow!("unknown block in state table: {name}"))?;
            state_block.push(idx);
        }
        let mut item_index = HashMap::with_capacity(raw.items.len());
        for (i, it) in raw.items.iter().enumerate() {
            if it != "air" {
                item_index.insert(it.clone(), i as u32);
            }
        }
        let default_states = raw.default_block_state.clone();
        let air = *block_index.get("air").unwrap_or(&0);
        let water_state = *default_states.get("water").unwrap_or(&0);
        let lava_state = *default_states.get("lava").unwrap_or(&0);
        let mut reg = Self {
            items: raw.items.clone(),
            raw,
            state_block,
            block_meta,
            block_index,
            item_index,
            default_states,
            air,
            water_state,
            lava_state,
            collisions: crate::world::shapes::CollisionTable::empty(),
        };
        reg.collisions = crate::world::shapes::CollisionTable::build(&reg);
        Ok(reg)
    }

    pub fn block_count(&self) -> usize {
        self.raw.blocks.len()
    }
    pub fn block_name(&self, block_idx: u16) -> &str {
        &self.raw.blocks[block_idx as usize]
    }
    pub fn state_str(&self, state: u32) -> &str {
        self.raw
            .states
            .get(state as usize)
            .map(|s| s.as_str())
            .unwrap_or("air")
    }
    pub fn block_of_state(&self, state: u32) -> u16 {
        self.state_block.get(state as usize).copied().unwrap_or(self.air)
    }
    pub fn state_name(&self, state: u32) -> &str {
        let s = self.state_str(state);
        s.split('[').next().unwrap_or(s)
    }
    pub fn meta_of_state(&self, state: u32) -> &BlockMeta {
        &self.block_meta[self.block_of_state(state) as usize]
    }
    pub fn state_props_of(&self, state: u32) -> Vec<(String, String)> {
        let s = self.state_str(state);
        match s.split_once('[') {
            Some((_, rest)) => rest
                .trim_end_matches(']')
                .split(',')
                .filter_map(|kv| kv.split_once('=').map(|(a, b)| (a.to_string(), b.to_string())))
                .collect(),
            None => Vec::new(),
        }
    }
    pub fn item_name(&self, item_id: i32) -> &str {
        if item_id < 0 {
            return "air";
        }
        self.items
            .get(item_id as usize)
            .map(|s| s.as_str())
            .unwrap_or("air")
    }
    pub fn item_id(&self, name: &str) -> Option<i32> {
        self.item_index.get(name).map(|v| *v as i32)
    }
    pub fn is_solid_collider(&self, state: u32) -> bool {
        if state == 0 {
            return false;
        }
        let m = self.meta_of_state(state);
        m.bounding_box == "block" && !m.material.is_empty()
    }
    pub fn max_state_id(&self) -> u32 {
        self.raw.states.len() as u32
    }
    pub fn default_state(&self, block: &str) -> Option<u32> {
        self.default_states.get(block).copied()
    }
}

pub fn parse_props_str(s: &str) -> Vec<(&str, &str)> {
    match s.split_once('[') {
        Some((_, rest)) => rest
            .trim_end_matches(']')
            .split(',')
            .filter_map(|kv| kv.split_once('='))
            .collect(),
        None => Vec::new(),
    }
}

pub fn block_name_from_state_str(s: &str) -> &str {
    s.split('[').next().unwrap_or(s)
}
