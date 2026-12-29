//! egui interface: server list, connecting screen, in-game HUD, chat, creative
//! inventory, pause menu and the live optimizer dashboard.

use crate::game::{BlockEntity, ChatKind, Game, SessionState, TradeOffer};
use crate::mc::status::{ping_server_timeout, ServerStatus};
use crate::perf::OptimizerMode;
use crate::render::renderer::scene_paint_callback;
use crate::render::RenderBridge;
use crate::update::{self, ReleaseInfo, UpdateStatus, Updater};
use crate::world::assets::Assets;
use crate::world::registry::Registry;
use egui::{Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod screens;

const COL_BG: Color32 = Color32::from_rgb(11, 13, 18);
const COL_PANEL: Color32 = Color32::from_rgb(19, 22, 29);
const COL_PANEL_2: Color32 = Color32::from_rgb(26, 30, 40);
const COL_BORDER: Color32 = Color32::from_rgb(43, 49, 63);
const COL_ORANGE: Color32 = Color32::from_rgb(255, 122, 46);
const COL_ORANGE_DIM: Color32 = Color32::from_rgb(120, 62, 32);
const COL_LIME: Color32 = Color32::from_rgb(155, 232, 108);
const COL_TEXT: Color32 = Color32::from_rgb(237, 240, 246);
const COL_MUTED: Color32 = Color32::from_rgb(146, 157, 174);
const COL_DIM: Color32 = Color32::from_rgb(96, 106, 122);
const COL_DANGER: Color32 = Color32::from_rgb(255, 95, 95);
const COL_AMBER: Color32 = Color32::from_rgb(250, 190, 80);

const CREATIVE_ITEMS: &[&str] = &[
    "grass_block", "dirt", "coarse_dirt", "podzol", "stone", "cobblestone", "mossy_cobblestone", "stone_bricks",
    "deepslate", "cobbled_deepslate", "tuff", "granite", "diorite", "andesite", "sand", "sandstone", "red_sand",
    "gravel", "clay", "snow_block", "ice", "packed_ice", "bedrock",
    "oak_planks", "spruce_planks", "birch_planks", "jungle_planks", "acacia_planks", "dark_oak_planks", "cherry_planks",
    "oak_log", "spruce_log", "birch_log", "jungle_log", "acacia_log", "dark_oak_log", "cherry_log",
    "oak_leaves", "spruce_leaves", "birch_leaves", "cherry_leaves", "oak_sapling",
    "glass", "tinted_glass", "bricks", "mud_bricks", "quartz_block", "smooth_stone", "chiseled_stone_bricks",
    "white_wool", "red_wool", "orange_wool", "yellow_wool", "lime_wool", "cyan_wool", "blue_wool", "purple_wool", "black_wool",
    "white_concrete", "red_concrete", "orange_concrete", "yellow_concrete", "lime_concrete", "cyan_concrete", "blue_concrete", "black_concrete",
    "oak_stairs", "stone_stairs", "oak_slab", "stone_slab", "oak_fence", "stone_brick_wall", "oak_door", "oak_trapdoor",
    "bookshelf", "crafting_table", "furnace", "chest", "barrel", "smithing_table", "cartography_table", "loom", "composter",
    "torch", "lantern", "glowstone", "sea_lantern", "shroomlight", "campfire", "jack_o_lantern",
    "poppy", "dandelion", "blue_orchid", "sunflower", "rose_bush", "tall_grass", "fern", "dead_bush", "cactus", "bamboo", "sugar_cane", "pumpkin", "melon", "hay_block",
    "coal_ore", "iron_ore", "copper_ore", "gold_ore", "redstone_ore", "lapis_ore", "diamond_ore", "emerald_ore",
    "coal_block", "iron_block", "copper_block", "gold_block", "diamond_block", "emerald_block", "lapis_block", "redstone_block",
    "wheat_seeds", "apple", "bread", "golden_apple", "diamond", "emerald", "iron_ingot", "gold_ingot", "stick", "coal",
    "diamond_sword", "diamond_pickaxe", "diamond_axe", "diamond_shovel", "iron_sword", "iron_pickaxe", "bow", "arrow", "shield", "elytra", "totem_of_undying",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerEntry {
    pub name: String,
    pub address: String,
    #[serde(skip)]
    pub status: Option<ServerStatus>,
    #[serde(skip)]
    pub pinging: bool,
    #[serde(skip)]
    pub error: Option<String>,
    #[serde(skip)]
    pub last_ping: Option<Instant>,
}

impl ServerEntry {
    fn new(name: &str, address: &str) -> Self {
        Self {
            name: name.into(),
            address: address.into(),
            status: None,
            pinging: false,
            error: None,
            last_ping: None,
        }
    }
}

pub struct HudTextures {
    pub hotbar: Option<TextureHandle>,
    pub hotbar_sel: Option<TextureHandle>,
    pub crosshair: Option<TextureHandle>,
    pub heart_full: Option<TextureHandle>,
    pub heart_half: Option<TextureHandle>,
    pub heart_empty: Option<TextureHandle>,
    pub food_full: Option<TextureHandle>,
    pub food_half: Option<TextureHandle>,
    pub food_empty: Option<TextureHandle>,
    pub xp_bg: Option<TextureHandle>,
    pub xp_fill: Option<TextureHandle>,
}

impl HudTextures {
    fn load(ctx: &egui::Context, assets: &Assets) -> Self {
        let load = |name: &str, path: &str| -> Option<TextureHandle> {
            let (w, h, rgba) = assets.jar_png(path)?;
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            Some(ctx.load_texture(name.to_string(), img, TextureOptions::NEAREST))
        };
        Self {
            hotbar: load("hud_hotbar", "textures/gui/sprites/hud/hotbar.png"),
            hotbar_sel: load("hud_hotbar_sel", "textures/gui/sprites/hud/hotbar_selection.png"),
            crosshair: load("hud_crosshair", "textures/gui/sprites/hud/crosshair.png"),
            heart_full: load("hud_heart_full", "textures/gui/sprites/hud/heart/full.png"),
            heart_half: load("hud_heart_half", "textures/gui/sprites/hud/heart/half.png"),
            heart_empty: load("hud_heart_empty", "textures/gui/sprites/hud/heart/container.png"),
            food_full: load("hud_food_full", "textures/gui/sprites/hud/food_full.png"),
            food_half: load("hud_food_half", "textures/gui/sprites/hud/food_half.png"),
            food_empty: load("hud_food_empty", "textures/gui/sprites/hud/food_empty.png"),
            xp_bg: load("hud_xp_bg", "textures/gui/sprites/hud/experience_bar_background.png"),
            xp_fill: load("hud_xp_fill", "textures/gui/sprites/hud/experience_bar_progress.png"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Menu,
    Connecting,
    InGame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionsTab {
    Performance,
    Graphics,
    Account,
    Controls,
    About,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum MenuTab {
    Multiplayer,
    Singleplayer,
}

/// Scratch state for the special container screens (reset whenever a new window opens).
#[derive(Debug, Clone)]
pub struct ContainerScratch {
    pub window: u8,
    pub container_type: i32,
    pub anvil_init: bool,
    pub anvil_focus: bool,
    pub anvil_text: String,
    pub anvil_last_sent: String,
    pub merchant_selected: Option<usize>,
    pub merchant_page: usize,
    pub loom_page: usize,
    pub stonecutter_page: usize,
    pub stonecutter_input_item: i32,
    pub beacon_init: bool,
    pub beacon_primary: Option<i32>,
    pub beacon_secondary: Option<i32>,
    pub lectern_init: bool,
    pub lectern_page: usize,
    pub lectern_last_prop: i16,
}

impl Default for ContainerScratch {
    fn default() -> Self {
        Self::new(0, 0)
    }
}

impl ContainerScratch {
    fn new(window: u8, container_type: i32) -> Self {
        Self {
            window,
            container_type,
            anvil_init: false,
            anvil_focus: false,
            anvil_text: String::new(),
            anvil_last_sent: String::new(),
            merchant_selected: None,
            merchant_page: 0,
            loom_page: 0,
            stonecutter_page: 0,
            stonecutter_input_item: -1,
            beacon_init: false,
            beacon_primary: None,
            beacon_secondary: None,
            lectern_init: false,
            lectern_page: 0,
            lectern_last_prop: -1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SignEditState {
    pub pos: (i32, i32, i32),
    pub front: bool,
    pub lines: [String; 4],
    pub focus: usize,
    pub focus_req: usize,
    pub needs_focus: bool,
    pub hanging: bool,
}

#[derive(Debug, Clone)]
pub struct BookEditState {
    pub hand: u8,
    /// Hotbar slot 0..8 for the main hand, or 40 for the offhand (vanilla BookEditScreen).
    pub slot: i32,
    pub pages: Vec<String>,
    pub page: usize,
    pub title: String,
    pub signing: bool,
    pub dirty: bool,
    pub focus_req: usize,
}

#[derive(Debug, Clone)]
pub struct BookViewState {
    pub pages: Vec<String>,
    pub page: usize,
    pub title: String,
    pub author: String,
    pub generation: i32,
}

pub struct UiState {
    pub screen: Screen,
    pub menu_tab: MenuTab,
    /// True when the scene runs on an integrated GPU (low-end server profile).
    pub integrated_gpu: bool,
    /// Set by the menu's "Launcher" button; App opens the permanent launcher next frame.
    pub open_launcher_request: bool,
    pub worlds: Vec<crate::local::WorldEntry>,
    pub new_world_name: String,
    pub new_world_seed: String,
    pub new_world_gamemode: String,
    pub local_rx: Option<Receiver<crate::local::LocalEvent>>,
    pub local_server: Option<crate::local::LocalServerSlot>,
    pub local_status: String,
    pub local_error: Option<String>,
    pub delete_confirm: Option<String>,
    pub servers: Vec<ServerEntry>,
    pub selected_server: usize,
    pub direct_connect: String,
    pub adding_server: bool,
    pub new_server_name: String,
    pub new_server_addr: String,
    pub last_disconnect: Option<String>,
    pub error_banner: Option<String>,
    pub ping_tx: Sender<(String, Result<ServerStatus, String>)>,
    pub ping_rx: Receiver<(String, Result<ServerStatus, String>)>,
    pub pause_open: bool,
    pub options_tab: OptionsTab,
    /// Action id currently waiting for a key press in Settings -> Controls.
    pub binding_capture: Option<String>,
    pub chat_open: bool,
    pub chat_input: String,
    pub inventory_open: bool,
    pub inv_search: String,
    pub show_debug: bool,
    pub show_tab: bool,
    pub show_help: bool,
    pub wants_pointer_lock: Option<bool>,
    pub pointer_locked: bool,
    pub hud: Option<HudTextures>,
    pub item_icons: HashMap<String, Option<TextureHandle>>,
    /// Resource packs discovered in `<data dir>/resourcepacks` for the Settings list.
    pub resource_packs: Vec<String>,
    pub creative_loaded: bool,
    pub last_selected_slot: usize,
    pub slot_name_timer: f32,
    pub prev_chat_len: usize,
    pub frame_history_scroll: f32,
    pub gpu_name: String,
    pub connecting_started: Option<Instant>,
    pub connecting_address: String,
    pub server_inv_was_open: bool,
    pub show_stats_panel: bool,
    pub menu_time: f32,
    pub autotest_join: Option<String>,
    pub account: Option<crate::mc::auth::Account>,
    pub auth_rx: Option<Receiver<crate::mc::auth::AuthEvent>>,
    pub auth_code: Option<(String, String)>,
    pub auth_status: String,
    pub auth_error: Option<String>,
    pub updater: Updater,
    pub update_banner_hidden: bool,
    pub container_scratch: ContainerScratch,
    pub sign_edit: Option<SignEditState>,
    pub book_edit: Option<BookEditState>,
    pub book_view: Option<BookViewState>,
}

impl UiState {
    pub fn new(ctx: &egui::Context, assets: &Assets, data_dir: &PathBuf) -> Self {
        let (ping_tx, ping_rx) = mpsc::channel();
        let mut servers: Vec<ServerEntry> = load_servers(data_dir).unwrap_or_else(|| {
            vec![
                ServerEntry::new("Local Test Server", "127.0.0.1:25565"),
                ServerEntry::new("Hypixel", "mc.hypixel.net"),
            ]
        });
        for s in servers.iter_mut() {
            s.pinging = false;
            s.status = None;
            s.error = None;
        }
        let mut st = Self {
            screen: Screen::Menu,
            menu_tab: MenuTab::Multiplayer,
            integrated_gpu: false,
            open_launcher_request: false,
            worlds: crate::local::list_worlds(data_dir),
            new_world_name: "New World".into(),
            new_world_seed: String::new(),
            new_world_gamemode: "survival".into(),
            local_rx: None,
            local_server: None,
            local_status: String::new(),
            local_error: None,
            delete_confirm: None,
            servers,
            selected_server: 0,
            direct_connect: String::new(),
            adding_server: false,
            new_server_name: String::new(),
            new_server_addr: String::new(),
            last_disconnect: None,
            error_banner: None,
            ping_tx,
            ping_rx,
            pause_open: false,
            options_tab: OptionsTab::Performance,
            binding_capture: None,
            chat_open: false,
            chat_input: String::new(),
            inventory_open: false,
            inv_search: String::new(),
            show_debug: false,
            show_tab: false,
            show_help: false,
            wants_pointer_lock: None,
            pointer_locked: false,
            hud: Some(HudTextures::load(ctx, assets)),
            item_icons: HashMap::new(),
            resource_packs: crate::game::list_resource_packs(data_dir),
            creative_loaded: false,
            last_selected_slot: 0,
            slot_name_timer: 0.0,
            prev_chat_len: 0,
            frame_history_scroll: 0.0,
            gpu_name: String::new(),
            connecting_started: None,
            connecting_address: String::new(),
            server_inv_was_open: false,
            show_stats_panel: false,
            menu_time: 0.0,
            autotest_join: None,
            account: crate::mc::auth::Account::load(data_dir),
            auth_rx: None,
            auth_code: None,
            auth_status: String::new(),
            auth_error: None,
            updater: Updater::new(),
            update_banner_hidden: false,
            container_scratch: ContainerScratch::new(0, 0),
            sign_edit: None,
            book_edit: None,
            book_view: None,
        };
        // Silently renew an expired Microsoft session using its stored refresh token.
        if let Some(acc) = &st.account {
            if !acc.is_fresh() && acc.refresh_token.is_some() {
                st.auth_status = "Refreshing Microsoft session...".into();
                st.auth_rx = Some(crate::mc::auth::start_refresh(data_dir));
            }
        }
        st
    }

    /// Polls the background singleplayer launcher. When the local vanilla server is ready the
    /// client connects to it over 127.0.0.1; when the player leaves the world the server is
    /// stopped again.
    fn poll_local(&mut self, game: &mut Game, data_dir: &PathBuf) {
        let mut events = Vec::new();
        if let Some(rx) = &self.local_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                crate::local::LocalEvent::Progress(p) => self.local_status = p,
                crate::local::LocalEvent::Ready { port } => {
                    self.local_rx = None;
                    self.local_status.clear();
                    self.local_error = None;
                    let addr = format!("127.0.0.1:{port}");
                    self.screen = Screen::Connecting;
                    self.connecting_started = Some(Instant::now());
                    self.connecting_address = addr.clone();
                    game.connect(&addr);
                }
                crate::local::LocalEvent::Failed(e) => {
                    self.local_rx = None;
                    self.local_server = None;
                    self.local_status.clear();
                    self.local_error = Some(e);
                }
            }
        }
        if self.local_server.is_some()
            && self.local_rx.is_none()
            && self.screen == Screen::Menu
            && matches!(game.state, SessionState::Disconnected)
        {
            // Dropping the slot stops the local server process cleanly.
            self.local_server = None;
            self.local_status.clear();
            self.worlds = crate::local::list_worlds(data_dir);
        }
    }

    fn poll_auth(&mut self, game: &mut Game, data_dir: &PathBuf) {
        let mut events = Vec::new();
        if let Some(rx) = &self.auth_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                crate::mc::auth::AuthEvent::Code { user_code, url } => {
                    self.auth_code = Some((user_code, url));
                    self.auth_status = "Waiting for you to enter the code in your browser...".into();
                }
                crate::mc::auth::AuthEvent::Status(s) => self.auth_status = s,
                crate::mc::auth::AuthEvent::Done(acc) => {
                    acc.save(data_dir);
                    game.settings.username = crate::perf::sanitize_username(&acc.name);
                    save_settings(data_dir, &game.settings);
                    game.set_account(Some(acc.clone()));
                    self.account = Some(acc);
                    self.auth_rx = None;
                    self.auth_code = None;
                    self.auth_status.clear();
                    self.auth_error = None;
                }
                crate::mc::auth::AuthEvent::Failed(e) => {
                    self.auth_rx = None;
                    self.auth_code = None;
                    self.auth_status.clear();
                    self.auth_error = Some(e);
                }
            }
        }
    }

    /// Handles server requests that open a client screen (sign editor, book reader) and the
    /// local writable-book shortcut. Called once per frame before overlays are drawn.
    fn poll_screen_requests(&mut self, game: &mut Game) {
        if let Some((pos, front)) = game.pending_sign_edit.take() {
            let (text, hanging) = match game.block_entities.get(&pos) {
                Some(BlockEntity::Sign(s)) => (if front { s.front.clone() } else { s.back.clone() }, s.hanging),
                None => {
                    let st = game.get_world_block(pos.0, pos.1, pos.2);
                    (crate::world::signs::SignText::default(), game.registry.state_name(st as u32).contains("hanging"))
                }
            };
            self.screen_overlay_opened();
            self.sign_edit = Some(SignEditState {
                pos,
                front,
                lines: text.messages,
                focus: 0,
                focus_req: 0,
                needs_focus: true,
                hanging,
            });
        }
        if let Some(hand) = game.pending_book_open.take() {
            if let Some(slot) = game.use_held_slot(hand) {
                if let Some(crate::mc::slot::BookContent::Written(book)) = slot.book() {
                    self.screen_overlay_opened();
                    self.book_view = Some(BookViewState {
                        pages: if book.pages.is_empty() { vec![String::new()] } else { book.pages.clone() },
                        page: 0,
                        title: book.title.clone(),
                        author: book.author.clone(),
                        generation: book.generation,
                    });
                }
            }
        }
        if let Some(hand) = game.pending_book_edit.take() {
            if let Some(slot) = game.use_held_slot(hand) {
                let pages = match slot.book() {
                    Some(crate::mc::slot::BookContent::Writable { pages }) if !pages.is_empty() => pages.clone(),
                    _ => vec![String::new()],
                };
                let slot_idx = if hand == 0 { game.selected_slot as i32 } else { 40 };
                self.screen_overlay_opened();
                self.book_edit = Some(BookEditState {
                    hand,
                    slot: slot_idx,
                    pages,
                    page: 0,
                    title: String::new(),
                    signing: false,
                    dirty: false,
                    focus_req: 100,
                });
            }
        }
    }

    fn screen_overlay_opened(&mut self) {
        self.inventory_open = false;
        self.chat_open = false;
        self.pause_open = false;
        self.wants_pointer_lock = Some(false);
    }

    /// Saves (if requested) and closes the sign editor.
    pub fn close_sign_edit(&mut self, game: &mut Game, save: bool) {
        if let Some(ed) = self.sign_edit.take() {
            if save {
                game.send_sign_update(ed.pos, ed.front, &ed.lines);
            }
            if game.is_in_game() {
                self.wants_pointer_lock = Some(true);
            }
        }
    }

    /// Closes the book editor; unsigned closes save pages without a title, signing needs a title.
    pub fn close_book_edit(&mut self, game: &mut Game, sign: bool) {
        if let Some(ed) = self.book_edit.take() {
            let title_ok = sign && !ed.title.trim().is_empty();
            if ed.dirty || title_ok {
                let mut pages = ed.pages.clone();
                while pages.len() > 1 && pages.last().map(|p| p.is_empty()).unwrap_or(false) {
                    pages.pop();
                }
                let title = if title_ok { Some(ed.title.trim().to_string()) } else { None };
                game.send_book_update(ed.slot, &pages, title.as_deref());
            }
            if game.is_in_game() {
                self.wants_pointer_lock = Some(true);
            }
        }
    }

    pub fn close_book_view(&mut self) {
        if self.book_view.take().is_some() && self.screen == Screen::InGame {
            self.wants_pointer_lock = Some(true);
        }
    }

    /// True while a full-screen overlay (sign editor / book editor / book reader) owns input.
    pub fn overlay_active(&self) -> bool {
        self.sign_edit.is_some() || self.book_edit.is_some() || self.book_view.is_some()
    }

    /// True once the updater has launched the setup installer and the app should exit.
    pub fn update_exit_requested(&self) -> bool {
        self.updater.exit_requested
    }

    pub fn refresh_pings(&mut self) {
        for s in self.servers.iter_mut() {
            s.pinging = true;
            s.error = None;
            let addr = s.address.clone();
            let tx = self.ping_tx.clone();
            std::thread::spawn(move || {
                let res = ping_server_timeout(&addr, Duration::from_millis(2600)).map_err(|e| format!("{e:#}"));
                let _ = tx.send((addr, res));
            });
        }
    }

    pub fn poll_pings(&mut self) {
        while let Ok((addr, res)) = self.ping_rx.try_recv() {
            for s in self.servers.iter_mut() {
                if s.address == addr {
                    s.pinging = false;
                    s.last_ping = Some(Instant::now());
                    match &res {
                        Ok(st) => {
                            s.status = Some(st.clone());
                            s.error = None;
                        }
                        Err(e) => {
                            s.status = None;
                            s.error = Some(e.clone());
                        }
                    }
                }
            }
        }
    }

    pub fn get_icon(&mut self, ctx: &egui::Context, assets: &Assets, registry: &Registry, item: &str) -> Option<TextureHandle> {
        self.get_icon_variant(ctx, assets, registry, item, None, false)
    }

    /// Icon for a concrete stack, honouring potion/dyed-leather tint and enchantment glint.
    pub fn get_icon_for_stack(
        &mut self,
        ctx: &egui::Context,
        assets: &Assets,
        registry: &Registry,
        item: &str,
        extras: &crate::mc::slot::SlotExtras,
    ) -> Option<TextureHandle> {
        let key = extras.icon_cache_key(item);
        if let Some(existing) = self.item_icons.get(&key) {
            return existing.clone();
        }
        let loaded = assets
            .item_icon_variant(registry, item, extras.layer0_tint_for(item), extras.glint())
            .map(|(w, h, rgba)| {
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                ctx.load_texture(format!("item_{key}"), img, TextureOptions::NEAREST)
            });
        self.item_icons.insert(key, loaded.clone());
        loaded
    }

    fn get_icon_variant(
        &mut self,
        ctx: &egui::Context,
        assets: &Assets,
        registry: &Registry,
        item: &str,
        tint: Option<[u8; 3]>,
        glint: bool,
    ) -> Option<TextureHandle> {
        if let Some(existing) = self.item_icons.get(item) {
            return existing.clone();
        }
        let loaded = assets.item_icon_variant(registry, item, tint, glint).map(|(w, h, rgba)| {
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            ctx.load_texture(format!("item_{item}"), img, TextureOptions::NEAREST)
        });
        self.item_icons.insert(item.to_string(), loaded.clone());
        loaded
    }

    pub fn ensure_all_hotbar_icons(&mut self, ctx: &egui::Context, assets: &Assets, registry: &Registry, game: &Game) {
        for s in game.hotbar.iter().flatten() {
            let _ = self.get_icon_for_stack(ctx, assets, registry, &s.item, &s.extras);
        }
    }

    pub fn ensure_creative_icons(&mut self, ctx: &egui::Context, assets: &Assets, registry: &Registry) {
        if self.creative_loaded {
            return;
        }
        self.creative_loaded = true;
        for it in CREATIVE_ITEMS {
            let _ = self.get_icon(ctx, assets, registry, it);
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct ServersFile {
    servers: Vec<ServerEntry>,
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = crate::env_var("DATA_DIR") {
        return PathBuf::from(d);
    }
    directories::ProjectDirs::from("dev", "RustCraft", "RustCraft")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn load_servers(dir: &PathBuf) -> Option<Vec<ServerEntry>> {
    let p = dir.join("servers.json");
    let data = std::fs::read_to_string(p).ok()?;
    let f: ServersFile = serde_json::from_str(&data).ok()?;
    if f.servers.is_empty() {
        None
    } else {
        Some(f.servers)
    }
}

pub fn save_servers(dir: &PathBuf, servers: &[ServerEntry]) {
    let _ = std::fs::create_dir_all(dir);
    let f = ServersFile { servers: servers.to_vec() };
    if let Ok(s) = serde_json::to_string_pretty(&f) {
        let _ = std::fs::write(dir.join("servers.json"), s);
    }
}

pub fn save_settings(dir: &PathBuf, settings: &crate::perf::Settings) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(s) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(dir.join("settings.json"), s);
    }
}

pub fn load_settings(dir: &PathBuf) -> Option<crate::perf::Settings> {
    let data = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    let mut settings: crate::perf::Settings = serde_json::from_str(&data).ok()?;
    settings.sanitize();
    Some(settings)
}

pub fn apply_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.visuals.dark_mode = true;
        style.visuals.panel_fill = COL_BG;
        style.visuals.window_fill = COL_PANEL;
        style.visuals.extreme_bg_color = Color32::from_rgb(12, 14, 19);
        style.visuals.faint_bg_color = COL_PANEL_2;
        style.visuals.override_text_color = Some(COL_TEXT);
        style.visuals.widgets.noninteractive.bg_fill = COL_PANEL;
        style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, COL_BORDER);
        style.visuals.widgets.inactive.bg_fill = COL_PANEL_2;
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, COL_BORDER);
        style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, COL_TEXT);
        style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 43, 56);
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, COL_ORANGE);
        style.visuals.widgets.active.bg_fill = Color32::from_rgb(52, 46, 40);
        style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, COL_ORANGE);
        style.visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 122, 46, 90);
        style.visuals.selection.stroke = Stroke::new(1.0, COL_ORANGE);
        style.visuals.window_stroke = Stroke::new(1.0, COL_BORDER);
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 7.0);
        style.text_styles.insert(egui::TextStyle::Body, FontId::new(15.0, egui::FontFamily::Proportional));
        style.text_styles.insert(egui::TextStyle::Button, FontId::new(15.0, egui::FontFamily::Proportional));
        style.text_styles.insert(egui::TextStyle::Small, FontId::new(12.0, egui::FontFamily::Proportional));
        style.text_styles.insert(egui::TextStyle::Heading, FontId::new(24.0, egui::FontFamily::Proportional));
        style.text_styles.insert(egui::TextStyle::Monospace, FontId::new(13.0, egui::FontFamily::Monospace));
    });
}

fn panel_frame() -> Frame {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(17, 20, 27, 238))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(18))
        .stroke(Stroke::new(1.0, COL_BORDER))
}

fn tiny_label(text: &str, color: Color32) -> RichText {
    RichText::new(text).size(11.0).color(color).strong()
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(8, 3))
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90)))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color).strong());
        });
}

/// Main entry point called every frame inside `egui_ctx.run`.
pub fn draw(
    ctx: &egui::Context,
    ui_state: &mut UiState,
    game: &mut Game,
    bridge: &Arc<Mutex<RenderBridge>>,
    data_dir: &PathBuf,
) {
    let screen_rect = ctx.content_rect();
    if screen_rect.width() < 8.0 || screen_rect.height() < 8.0 {
        return;
    }

    // ---- state transitions driven by the network session ----
    if ui_state.screen == Screen::Connecting {
        match &game.state {
            SessionState::InGame => {
                ui_state.screen = Screen::InGame;
                ui_state.connecting_started = None;
                ui_state.pause_open = false;
                ui_state.wants_pointer_lock = Some(true);
                ui_state.error_banner = None;
            }
            SessionState::Disconnected => {
                if let Some(err) = game.last_error.take() {
                    ui_state.error_banner = Some(err);
                }
                ui_state.connecting_started = None;
            }
            SessionState::Connecting { .. } => {}
        }
    }
    if ui_state.screen == Screen::InGame && !matches!(game.state, SessionState::InGame) {
        // Kicked / disconnected / connection lost.
        let reason = game
            .disconnected_reason
            .take()
            .or_else(|| game.last_error.take())
            .unwrap_or_else(|| "Connection closed".into());
        ui_state.last_disconnect = Some(reason);
        ui_state.screen = Screen::Menu;
        ui_state.pause_open = false;
        ui_state.chat_open = false;
        ui_state.inventory_open = false;
        ui_state.server_inv_was_open = false;
        ui_state.wants_pointer_lock = Some(false);
    }

    // Poll the singleplayer local-server launcher (also stops the local server after leaving).
    ui_state.poll_local(game, data_dir);
    ui_state.poll_screen_requests(game);

    // Server-opened container screens take over the cursor automatically.
    let server_inv = game.is_in_game() && game.inventory.server_opened;
    if server_inv != ui_state.server_inv_was_open && ui_state.screen == Screen::InGame {
        ui_state.server_inv_was_open = server_inv;
        if server_inv {
            ui_state.inventory_open = false;
            ui_state.chat_open = false;
            ui_state.wants_pointer_lock = Some(false);
        } else if !ui_state.pause_open && !ui_state.chat_open && !ui_state.inventory_open {
            ui_state.wants_pointer_lock = Some(true);
        }
    }
    let overlay_open = ui_state.overlay_active();
    let inventory_ui_open = (ui_state.inventory_open || server_inv) && !overlay_open;
    if overlay_open {
        ui_state.wants_pointer_lock = Some(false);
    }

    // Scene backdrop (3D game / sky). Always drawn first in the background layer.
    let background = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("scene")));
    background.add(scene_paint_callback(screen_rect, bridge.clone()));

    ui_state.poll_pings();
    ui_state.updater.poll();
    if ui_state.screen == Screen::Menu {
        ui_state.poll_auth(game, data_dir);
        if ui_state.servers.iter().all(|s| !s.pinging && s.status.is_none() && s.error.is_none() && s.last_ping.is_none()) {
            ui_state.refresh_pings();
        }
        draw_menu(ctx, ui_state, game, data_dir);
        if ui_state.pause_open {
            draw_pause(ctx, ui_state, game, data_dir);
        }
        return;
    }
    if ui_state.screen == Screen::Connecting {
        draw_connecting(ctx, ui_state, game);
        return;
    }

    // ---------------- In-game ----------------
    if ui_state.pointer_locked && !ui_state.pause_open && !ui_state.chat_open && !inventory_ui_open && !game.dead {
        draw_hud(ctx, ui_state, game);
    } else if !ui_state.chat_open && !inventory_ui_open && !ui_state.pause_open && !overlay_open {
        // Soft dim when cursor is free, plus "click to resume" hint.
        let p = background;
        p.rect_filled(screen_rect, CornerRadius::ZERO, Color32::from_black_alpha(70));
        draw_hud_passive(ctx, ui_state, game);
        hint_resume(ctx, ui_state, game);
    } else {
        draw_hud_passive(ctx, ui_state, game);
    }

    if ui_state.chat_open {
        draw_chat_screen(ctx, ui_state, game);
    }
    if inventory_ui_open {
        draw_inventory(ctx, ui_state, game);
    }
    if ui_state.pause_open {
        draw_pause(ctx, ui_state, game, data_dir);
    }
    if game.dead && !ui_state.pause_open && ui_state.screen == Screen::InGame {
        draw_death(ctx, ui_state, game);
    }
    if ui_state.sign_edit.is_some() {
        draw_sign_editor(ctx, ui_state, game);
    }
    if ui_state.book_edit.is_some() {
        draw_book_editor(ctx, ui_state, game);
    }
    if ui_state.book_view.is_some() {
        draw_book_viewer(ctx, ui_state, game);
    }
}

/// Starts booting a singleplayer world (background download/boot of the local vanilla server).
pub fn launch_local_world(state: &mut UiState, data_dir: &std::path::Path, world: crate::local::WorldEntry, view_distance: i32) {
    // Low-end machines (integrated GPU / few cores) get a lighter local server profile so the
    // vanilla server keeps 20 TPS: animals stop stuttering and hit registration stays snappy.
    let (view, sim) = crate::local::local_server_profile(view_distance, state.integrated_gpu);
    let (rx, slot) = crate::local::launch_world_async(data_dir.to_path_buf(), world, view, sim);
    state.local_rx = Some(rx);
    state.local_server = Some(slot);
    state.local_status = "Preparing local world...".into();
    state.local_error = None;
    state.delete_confirm = None;
    state.menu_tab = MenuTab::Singleplayer;
}

// ===========================================================================
// Menu / server list
// ===========================================================================
fn draw_menu(ctx: &egui::Context, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let screen = ctx.content_rect();
    // Cinematic dim gradient over the live sky backdrop.
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("menu_vignette")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(6, 8, 13, 128));
    let top_h = screen.height() * 0.46;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(screen.left_top(), Color32::from_rgba_unmultiplied(6, 8, 13, 195));
    mesh.colored_vertex(screen.right_top(), Color32::from_rgba_unmultiplied(6, 8, 13, 195));
    mesh.colored_vertex(screen.right_top() + Vec2::new(0.0, top_h), Color32::from_rgba_unmultiplied(6, 8, 13, 0));
    mesh.colored_vertex(screen.left_top() + Vec2::new(0.0, top_h), Color32::from_rgba_unmultiplied(6, 8, 13, 0));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    bg.add(egui::Shape::mesh(mesh));

    // Top bar
    egui::Area::new(egui::Id::new("menu_topbar"))
        .anchor(Align2::LEFT_TOP, Vec2::new(26.0, 20.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(5), COL_ORANGE);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "R", FontId::new(18.0, egui::FontFamily::Proportional), COL_BG);
                ui.add_space(2.0);
                ui.label(RichText::new("RUSTCRAFT").size(20.0).strong().color(COL_TEXT));
                ui.label(tiny_label("MINECRAFT JAVA CLIENT", COL_DIM));
            });
        });
    egui::Area::new(egui::Id::new("menu_topright"))
        .anchor(Align2::RIGHT_TOP, Vec2::new(-26.0, 22.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                pill(ui, "1.21.1  -  PROTOCOL 767", COL_LIME);
                if !state.gpu_name.is_empty() {
                    pill(ui, &state.gpu_name.clone(), COL_MUTED);
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("  Launcher  ").size(12.0).strong().color(COL_TEXT))
                            .fill(COL_PANEL_2)
                            .stroke(Stroke::new(1.0, COL_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(84.0, 26.0)),
                    )
                    .on_hover_text("Version dropdown, install / reinstall 1.21.1, worlds and Java status")
                    .clicked()
                {
                    state.open_launcher_request = true;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("  Settings  ").size(12.0).strong().color(COL_TEXT))
                            .fill(COL_PANEL_2)
                            .stroke(Stroke::new(1.0, COL_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(84.0, 26.0)),
                    )
                    .on_hover_text("Account / username, graphics, controls and performance")
                    .clicked()
                {
                    state.options_tab = OptionsTab::Account;
                    state.pause_open = true;
                }
            });
        });

    let content_w = 1080.0f32.min(screen.width() - 48.0);
    egui::Area::new(egui::Id::new("menu_main"))
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 0.0))
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            ui.set_width(content_w);
            let top_pad = (screen.height() * 0.10).clamp(18.0, 92.0);
            ui.add_space(top_pad);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("RUSTCRAFT").size(74.0).strong().color(COL_TEXT));
                ui.add_space(-10.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(320.0, 8.0), Sense::hover());
                ui.painter().rect_filled(Rect::from_center_size(rect.center(), Vec2::new(260.0, 4.0)), CornerRadius::same(2), COL_ORANGE);
                ui.add_space(4.0);
                ui.label(RichText::new("A native Rust client for Minecraft: Java Edition - with the optimizer built into the engine.").size(16.0).color(COL_MUTED));
            });
            ui.add_space(24.0);
            let left_w = ((content_w - 20.0) * 0.64).max(420.0);
            let right_w = (content_w - left_w - 20.0).max(260.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                    draw_server_panel(ui, state, game, data_dir);
                });
                ui.add_space(4.0);
                ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                    draw_optimizer_summary(ui, state, game, data_dir);
                });
            });
        });

    draw_update_banner(ctx, state);

    if let Some(reason) = state.last_disconnect.clone() {
        modal_message(ctx, "Disconnected", &reason.clone(), "Back to server list", || {
            state.last_disconnect = None;
        });
    }
    if state.auth_code.is_some() {
        draw_auth_modal(ctx, state);
    }
}

/// Modal shown while a Microsoft device-code sign-in is waiting for browser approval.
fn draw_auth_modal(ctx: &egui::Context, state: &mut UiState) {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("auth_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(5, 7, 11, 160));
    let Some((code, url)) = state.auth_code.clone() else { return };
    let mut cancel = false;
    egui::Area::new(egui::Id::new("auth_modal"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(22)).show(ui, |ui| {
                ui.set_width(460.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("SIGN IN WITH MICROSOFT").size(13.0).strong().color(COL_ORANGE));
                    ui.add_space(4.0);
                    ui.label(RichText::new("Open this page in your browser").size(17.0).strong().color(COL_TEXT));
                    ui.label(RichText::new(&url).size(15.0).color(COL_AMBER));
                    ui.add_space(8.0);
                    ui.label(RichText::new("and enter this one-time code").size(15.0).color(COL_TEXT));
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(Color32::from_rgb(11, 13, 18))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(22, 10))
                        .stroke(Stroke::new(1.0, COL_BORDER))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&code).size(34.0).strong().monospace().color(COL_TEXT));
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Copy code").clicked() {
                            ui.ctx().copy_text(code.clone());
                        }
                        if ui.button("Open page in browser").clicked() {
                            let _ = std::process::Command::new("cmd").args(["/C", "start", "", &url]).spawn();
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(&state.auth_status).size(12.5).color(COL_MUTED));
                    });
                    ui.add_space(8.0);
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        });
    if cancel {
        state.auth_rx = None;
        state.auth_code = None;
        state.auth_status.clear();
    }
}

fn draw_singleplayer_body(ui: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let view_distance = game.settings.base_render_distance;
    if state.local_rx.is_some() {
        Frame::NONE
            .fill(Color32::from_rgb(14, 16, 22))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new("STARTING LOCAL WORLD").size(12.0).strong().color(COL_ORANGE));
                        let status = if state.local_status.is_empty() { "Preparing..." } else { state.local_status.as_str() };
                        ui.label(RichText::new(status).size(13.0).color(COL_TEXT));
                    });
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Singleplayer worlds run the official vanilla 1.21.1 server locally (downloaded on first use) and connect over localhost, like the vanilla integrated server.").size(11.5).color(COL_DIM));
            });
        return;
    }
    if let Some(err) = state.local_error.clone() {
        Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(255, 80, 80, 24))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 9))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 95, 95, 110)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&err).color(COL_DANGER).size(12.5)).wrap());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Dismiss").clicked() {
                            state.local_error = None;
                        }
                    });
                });
            });
        ui.add_space(4.0);
    }

    ui.label(tiny_label(&format!("YOUR WORLDS ({})", state.worlds.len()), COL_DIM));
    ui.add_space(2.0);
    let worlds = state.worlds.clone();
    let mut play: Option<crate::local::WorldEntry> = None;
    let mut delete: Option<crate::local::WorldEntry> = None;
    if worlds.is_empty() {
        ui.label(RichText::new("No worlds yet - create one below.").size(13.0).color(COL_DIM));
        ui.add_space(4.0);
    } else {
        egui::ScrollArea::vertical()
            .id_salt("world_list")
            .max_height(190.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for w in &worlds {
                    let confirming = state.delete_confirm.as_deref() == Some(w.slug.as_str());
                    Frame::NONE
                        .fill(Color32::from_rgb(21, 24, 32))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(12, 7))
                        .stroke(Stroke::new(1.0, COL_BORDER))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.label(RichText::new(&w.name).size(15.0).strong().color(COL_TEXT));
                                    let seed = if w.seed.is_empty() {
                                        "random seed".to_string()
                                    } else {
                                        format!("seed {}", w.seed)
                                    };
                                    ui.label(RichText::new(format!("{} - {}", w.gamemode_label(), seed)).size(12.0).color(COL_MUTED));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if confirming {
                                        if ui
                                            .add(egui::Button::new(RichText::new("Confirm delete").size(12.0).color(COL_BG)).fill(COL_DANGER).stroke(Stroke::NONE).corner_radius(CornerRadius::same(6)))
                                            .clicked()
                                        {
                                            delete = Some(w.clone());
                                        }
                                        if ui.small_button("Cancel").clicked() {
                                            state.delete_confirm = None;
                                        }
                                    } else {
                                        if ui.small_button("Delete").clicked() {
                                            state.delete_confirm = Some(w.slug.clone());
                                        }
                                        let play_btn = egui::Button::new(RichText::new("  Play  ").strong().color(COL_BG))
                                            .fill(COL_ORANGE)
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(7))
                                            .min_size(Vec2::new(84.0, 30.0));
                                        if ui.add(play_btn).clicked() {
                                            play = Some(w.clone());
                                        }
                                    }
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
    }
    if let Some(w) = delete {
        match crate::local::delete_world(data_dir, &w) {
            Ok(()) => state.local_error = None,
            Err(e) => state.local_error = Some(format!("Could not delete '{}': {e:#}", w.name)),
        }
        state.delete_confirm = None;
        state.worlds = crate::local::list_worlds(data_dir);
    }
    if let Some(w) = play {
        launch_local_world(state, data_dir, w, view_distance);
        return;
    }

    ui.add_space(2.0);
    ui.separator();
    ui.label(RichText::new("CREATE NEW WORLD").size(12.0).strong().color(COL_ORANGE));
    ui.add_space(2.0);
    Frame::NONE
        .fill(Color32::from_rgb(14, 16, 22))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(tiny_label("NAME", COL_DIM));
                ui.add(egui::TextEdit::singleline(&mut state.new_world_name).desired_width(150.0).char_limit(32));
                ui.label(tiny_label("SEED", COL_DIM));
                ui.add(egui::TextEdit::singleline(&mut state.new_world_seed).hint_text("(optional)").desired_width(110.0));
                ui.label(tiny_label("MODE", COL_DIM));
                for gm in ["survival", "creative"] {
                    let active = state.new_world_gamemode == gm;
                    let label = if gm == "creative" { "Creative" } else { "Survival" };
                    let btn = egui::Button::new(RichText::new(label).size(12.5).color(if active { COL_BG } else { COL_TEXT }))
                        .fill(if active { COL_LIME } else { COL_PANEL_2 })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6));
                    if ui.add(btn).clicked() {
                        state.new_world_gamemode = gm.to_string();
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let create_btn = egui::Button::new(RichText::new("  Create & Play  ").strong().color(COL_BG))
                    .fill(COL_ORANGE)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(0.0, 34.0));
                let clicked = ui.add(create_btn).clicked();
                if clicked {
                    let name = if state.new_world_name.trim().is_empty() {
                        "New World".to_string()
                    } else {
                        state.new_world_name.trim().to_string()
                    };
                    match crate::local::create_world(data_dir, &name, &state.new_world_seed, &state.new_world_gamemode) {
                        Ok(w) => {
                            state.new_world_seed.clear();
                            state.worlds = crate::local::list_worlds(data_dir);
                            launch_local_world(state, data_dir, w, view_distance);
                        }
                        Err(e) => state.local_error = Some(format!("{e:#}")),
                    }
                }
            });
        });
    ui.add_space(3.0);
    ui.label(RichText::new("Worlds are saved under <data dir>/saves/. Runs the official vanilla 1.21.1 server locally; needs Java 21 (RustCraft-Setup bundles a Java 21 runtime when none is installed) and the server jar (~50 MB) downloads on first play. Low-end machines automatically use a lighter view/simulation radius.").size(11.0).color(COL_DIM));
}

fn draw_server_panel(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    panel_frame().show(outer, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            for (tab, label) in [(MenuTab::Multiplayer, "MULTIPLAYER"), (MenuTab::Singleplayer, "SINGLEPLAYER")] {
                let active = state.menu_tab == tab;
                let btn = egui::Button::new(
                    RichText::new(label)
                        .size(12.5)
                        .strong()
                        .color(if active { COL_BG } else { COL_MUTED }),
                )
                .fill(if active { COL_ORANGE } else { Color32::TRANSPARENT })
                .stroke(if active { Stroke::NONE } else { Stroke::new(1.0, COL_BORDER) })
                .corner_radius(CornerRadius::same(7))
                .min_size(Vec2::new(0.0, 28.0));
                if ui.add(btn).clicked() && !active {
                    state.menu_tab = tab;
                    if tab == MenuTab::Singleplayer {
                        state.worlds = crate::local::list_worlds(data_dir);
                        state.local_error = None;
                        state.delete_confirm = None;
                    }
                }
                ui.add_space(4.0);
            }
        });
        ui.add_space(4.0);
        if state.menu_tab == MenuTab::Singleplayer {
            draw_singleplayer_body(ui, state, game, data_dir);
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("SERVER LIST").size(13.0).strong().color(COL_ORANGE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Refresh").on_hover_text("Ping every server again").clicked() {
                    state.refresh_pings();
                }
            });
        });
        ui.add_space(2.0);

        // Account row: signed-in Microsoft profile, or offline username + sign-in button.
        Frame::NONE
            .fill(Color32::from_rgb(14, 16, 22))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                if let Some(acc) = state.account.clone() {
                    ui.horizontal(|ui| {
                        pill(ui, &format!("MICROSOFT: {}", acc.name.to_uppercase()), COL_LIME);
                        let fresh = if acc.is_fresh() { "session ready for online-mode servers" } else { "token expired - sign in again before joining online servers" };
                        ui.label(RichText::new(fresh).size(11.0).color(if acc.is_fresh() { COL_DIM } else { COL_AMBER }));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Sign out").clicked() {
                                crate::mc::auth::Account::clear(data_dir);
                                state.account = None;
                                game.set_account(None);
                            }
                        });
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label(tiny_label("USERNAME", COL_DIM));
                        let name_resp = ui.add(
                            egui::TextEdit::singleline(&mut game.settings.username)
                                .desired_width(150.0)
                                .char_limit(crate::perf::MAX_USERNAME_LEN),
                        );
                        if name_resp.changed() {
                            let clamped = crate::perf::clamp_username(&game.settings.username);
                            if clamped != game.settings.username {
                                game.settings.username = clamped;
                            }
                            save_settings(data_dir, &game.settings);
                        }
                        if name_resp.lost_focus() {
                            game.settings.username = crate::perf::sanitize_username(&game.settings.username);
                            save_settings(data_dir, &game.settings);
                        }
                        if state.auth_rx.is_none() {
                            if ui.button("Sign in with Microsoft").clicked() {
                                state.auth_error = None;
                                state.auth_status.clear();
                                state.auth_rx = Some(crate::mc::auth::start_device_login());
                            }
                        } else {
                            ui.spinner();
                            ui.label(RichText::new("Waiting for sign-in...").size(12.0).color(COL_MUTED));
                        }
                        ui.label(RichText::new("offline name; sign in for online-mode servers").size(11.0).color(COL_DIM));
                    });
                }
                if let Some(err) = state.auth_error.clone() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(err).size(12.0).color(COL_DANGER));
                }
            });

        if let Some(err) = state.error_banner.clone() {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(255, 80, 80, 24))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 9))
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 95, 95, 110)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(err).color(COL_DANGER).size(13.0)).wrap());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                state.error_banner = None;
                            }
                        });
                    });
                });
        }

        // Server entries
        {
            let n = state.servers.len();
            if n == 0 {
                ui.label(RichText::new("No servers yet. Use Add server or Direct Connect below.").size(13.0).color(COL_DIM));
            }
            for i in 0..n {
                let selected = state.selected_server == i;
                let (entry_name, entry_addr, status, error, pinging) = {
                    let s = &state.servers[i];
                    (s.name.clone(), s.address.clone(), s.status.clone(), s.error.clone(), s.pinging)
                };
                let fill = if selected { Color32::from_rgb(34, 31, 35) } else { Color32::from_rgb(21, 24, 32) };
                let stroke = Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { COL_ORANGE } else { COL_BORDER });
                let resp = Frame::NONE
                    .fill(fill)
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(12, 8))
                    .stroke(stroke)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            let col = if pinging {
                                COL_AMBER
                            } else if status.is_some() {
                                COL_LIME
                            } else if error.is_some() {
                                COL_DANGER
                            } else {
                                COL_DIM
                            };
                            ui.painter().circle_filled(dot_rect.center(), 5.0, col);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&entry_name).size(15.0).strong().color(COL_TEXT));
                                    if let Some(st) = &status {
                                        if st.protocol != crate::mc::proto::PROTOCOL_VERSION {
                                            ui.label(RichText::new(format!("- {}", st.version_name)).size(11.0).color(COL_AMBER));
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&entry_addr).size(12.0).color(COL_MUTED).monospace());
                                    if let Some(st) = &status {
                                        let motd: String = st.description.replace('\n', " - ").chars().take(48).collect();
                                        ui.label(RichText::new(format!("- {motd}")).size(12.0).color(COL_DIM));
                                    } else if let Some(e) = &error {
                                        let short: String = e.chars().take(44).collect();
                                        ui.label(RichText::new(format!("- {short}")).size(12.0).color(COL_DIM));
                                    }
                                });
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(st) = &status {
                                    let ping_col = if st.latency_ms < 80 { COL_LIME } else if st.latency_ms < 160 { COL_AMBER } else { COL_DANGER };
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(RichText::new(format!("{}/{}", st.players_online, st.players_max)).size(13.0).color(COL_TEXT).strong());
                                        });
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(RichText::new(format!("{} ms", st.latency_ms)).size(12.0).color(ping_col));
                                        });
                                    });
                                } else if pinging {
                                    ui.spinner();
                                }
                            });
                        });
                    })
                    .response
                    .interact(Sense::click());
                if resp.clicked() {
                    state.selected_server = i;
                }
                if resp.double_clicked() {
                    state.selected_server = i;
                    join_selected(state, game);
                }
            }
        }

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let join_btn = egui::Button::new(RichText::new("  Join Server  ").strong().color(COL_BG))
                .fill(COL_ORANGE)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(160.0, 38.0));
            if ui.add(join_btn).clicked() {
                join_selected(state, game);
            }
            let add_btn = egui::Button::new(RichText::new("+ Add server").color(COL_TEXT))
                .fill(COL_PANEL_2)
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(0.0, 38.0));
            if ui.add(add_btn).clicked() {
                state.adding_server = !state.adding_server;
            }
            let del_enabled = state.selected_server < state.servers.len();
            if ui.add_enabled(del_enabled, egui::Button::new(RichText::new("Delete").color(COL_MUTED)).fill(Color32::TRANSPARENT).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(0.0, 38.0))).clicked() {
                if state.selected_server < state.servers.len() {
                    state.servers.remove(state.selected_server);
                    state.selected_server = state.selected_server.min(state.servers.len().saturating_sub(1));
                    save_servers(data_dir, &state.servers);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} saved", state.servers.len())).size(12.0).color(COL_DIM));
            });
        });

        if state.adding_server {
            ui.add_space(2.0);
            Frame::NONE
                .fill(Color32::from_rgb(14, 16, 22))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tiny_label("NAME", COL_DIM));
                        ui.add(egui::TextEdit::singleline(&mut state.new_server_name).hint_text("My Server").desired_width(120.0));
                        ui.label(tiny_label("ADDRESS", COL_DIM));
                        ui.add(egui::TextEdit::singleline(&mut state.new_server_addr).hint_text("play.example.com").desired_width(160.0));
                        if ui.button("Add").clicked() {
                            let addr = state.new_server_addr.trim().to_string();
                            if !addr.is_empty() {
                                let name = if state.new_server_name.trim().is_empty() { addr.clone() } else { state.new_server_name.trim().to_string() };
                                state.servers.push(ServerEntry::new(&name, &addr));
                                state.selected_server = state.servers.len() - 1;
                                state.new_server_name.clear();
                                state.new_server_addr.clear();
                                state.adding_server = false;
                                save_servers(data_dir, &state.servers);
                                let tx = state.ping_tx.clone();
                                let ping_addr = addr.clone();
                                std::thread::spawn(move || {
                                    let res = ping_server_timeout(&ping_addr, Duration::from_millis(2600)).map_err(|e| format!("{e:#}"));
                                    let _ = tx.send((ping_addr, res));
                                });
                            }
                        }
                    });
                });
        }

        ui.add_space(2.0);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(tiny_label("DIRECT CONNECT", COL_DIM));
            let te = ui.add(egui::TextEdit::singleline(&mut state.direct_connect).hint_text("host:port").desired_width(220.0));
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Connect").clicked() || enter {
                let addr = state.direct_connect.trim().to_string();
                if !addr.is_empty() {
                    start_connect(state, game, &addr);
                }
            }
        });
    });
}

fn draw_optimizer_summary(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    panel_frame().show(outer, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new("OPTIMIZER").size(13.0).strong().color(COL_LIME));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(tiny_label("BUILT-IN", COL_DIM));
            });
        });
        ui.add_space(2.0);
        ui.label(RichText::new("Performance mode").size(12.0).color(COL_MUTED));
        ui.horizontal(|ui| {
            for mode in [OptimizerMode::Quality, OptimizerMode::Balanced, OptimizerMode::Performance] {
                let active = game.settings.mode == mode;
                let btn = egui::Button::new(RichText::new(mode.label()).size(12.0).color(if active { COL_BG } else { COL_TEXT }).strong())
                    .fill(if active { COL_LIME } else { COL_PANEL_2 })
                    .stroke(if active { Stroke::NONE } else { Stroke::new(1.0, COL_BORDER) })
                    .corner_radius(CornerRadius::same(7));
                if ui.add(btn).clicked() {
                    game.settings.apply_mode(mode);
                    game.perf.sync_settings(&game.settings);
                    save_settings(data_dir, &game.settings);
                }
            }
        });
        ui.label(RichText::new(game.settings.mode.blurb()).size(12.0).color(COL_MUTED));
        ui.add_space(6.0);
        ui.separator();
        let features: [(&str, &str); 6] = [
            ("Parallel chunk meshing", "Worker pool bakes geometry off the main thread"),
            ("Hidden-face culling", "Only exposed block faces reach the GPU"),
            ("Baked ambient occlusion", "Smooth corner shading without extra passes"),
            ("Frustum + distance culling", "Off-screen chunks are skipped every frame"),
            ("Dynamic resolution", "Render scale adapts to hold your FPS target"),
            ("Chunk upload budget", "Mesh streaming is time-sliced to avoid hitches"),
        ];
        for (title, desc) in features {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 6.0, Color32::from_rgba_unmultiplied(155, 232, 108, 34));
                ui.painter().circle_filled(r.center(), 3.0, COL_LIME);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(title).size(13.0).color(COL_TEXT).strong());
                    ui.label(RichText::new(desc).size(11.5).color(COL_DIM));
                });
            });
        }
        ui.add_space(2.0);
        ui.separator();
        ui.label(RichText::new(format!("Protocol {}  -  vanilla assets from your client jar", crate::mc::proto::PROTOCOL_VERSION)).size(11.0).color(COL_DIM));
        ui.add_space(1.0);
        ui.separator();
        draw_update_summary(ui, state);
    });
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn();
}

/// Compact update status + action shown in the main-menu optimizer panel.
fn draw_update_summary(ui: &mut egui::Ui, state: &mut UiState) {
    let status = state.updater.status.clone();
    ui.horizontal(|ui| {
        ui.label(RichText::new("UPDATES").size(11.0).strong().color(COL_LIME));
        match status {
            UpdateStatus::Idle => {
                ui.label(RichText::new(format!("v{}", update::CURRENT_VERSION)).size(11.5).color(COL_MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Check now").clicked() {
                        state.updater.check_async();
                    }
                });
            }
            UpdateStatus::Checking => {
                ui.add(egui::Spinner::new().size(12.0).color(COL_ORANGE));
                ui.label(RichText::new("Checking for updates...").size(11.5).color(COL_MUTED));
            }
            UpdateStatus::UpToDate { .. } => {
                ui.label(RichText::new("Up to date").size(11.5).strong().color(COL_LIME));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Recheck").clicked() {
                        state.updater.check_async();
                    }
                });
            }
            UpdateStatus::Available(rel) => {
                ui.label(RichText::new(format!("v{} available", rel.version)).size(12.0).strong().color(COL_ORANGE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Notes").clicked() {
                        open_url(&rel.html_url);
                    }
                    let btn = egui::Button::new(RichText::new("Install").size(11.5).strong().color(COL_BG))
                        .fill(COL_ORANGE)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6));
                    if ui.add(btn).clicked() {
                        state.update_banner_hidden = false;
                        state.updater.install_async(rel.clone());
                    }
                });
            }
            UpdateStatus::Downloading { release, received, total } => {
                let frac = if total > 0 { (received as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                ui.label(RichText::new(format!("Downloading v{}... {:.0}%", release.version, frac * 100.0)).size(11.5).color(COL_MUTED));
            }
            UpdateStatus::Ready { release, .. } => {
                ui.label(RichText::new(format!("v{} downloaded (dry run)", release.version)).size(11.5).color(COL_AMBER));
            }
            UpdateStatus::Installing(rel) => {
                ui.add(egui::Spinner::new().size(12.0).color(COL_ORANGE));
                ui.label(RichText::new(format!("Installing v{}...", rel.version)).size(11.5).color(COL_MUTED));
            }
            UpdateStatus::Failed { .. } => {
                ui.label(RichText::new("Update failed").size(11.5).strong().color(COL_DANGER));
                let failed = match &state.updater.status {
                    UpdateStatus::Failed { release, .. } => release.clone(),
                    _ => None,
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Retry").clicked() {
                        match failed {
                            Some(rel) => state.updater.install_async(rel),
                            None => state.updater.check_async(),
                        }
                    }
                });
            }
        }
    });
    if let UpdateStatus::Downloading { received, total, .. } = state.updater.status.clone() {
        let frac = if total > 0 { (received as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
        ui.add(egui::ProgressBar::new(frac).desired_width(ui.available_width()).desired_height(7.0));
    }
    if let UpdateStatus::Failed { message, .. } = state.updater.status.clone() {
        if !message.is_empty() {
            ui.label(RichText::new(message).size(10.5).color(COL_DIM));
        }
    }
}

/// Bottom banner on the main menu when a newer release is available or being downloaded.
fn draw_update_banner(ctx: &egui::Context, state: &mut UiState) {
    if state.update_banner_hidden {
        return;
    }
    let status = state.updater.status.clone();
    if !matches!(status, UpdateStatus::Available(_) | UpdateStatus::Downloading { .. } | UpdateStatus::Ready { .. }) {
        return;
    }
    let mut install: Option<ReleaseInfo> = None;
    let mut open_notes: Option<String> = None;
    let mut hide = false;
    egui::Area::new(egui::Id::new("update_banner"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -16.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(20, 23, 31, 246))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(16, 10))
                .stroke(Stroke::new(1.0, COL_ORANGE))
                .show(ui, |ui| match &status {
                    UpdateStatus::Available(rel) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("UPDATE AVAILABLE").size(11.0).strong().color(COL_ORANGE));
                            ui.label(
                                RichText::new(format!("RustCraft v{} is ready to install (you have v{}).", rel.version, update::CURRENT_VERSION))
                                    .size(13.0)
                                    .color(COL_TEXT),
                            );
                            let btn = egui::Button::new(RichText::new("Install now").size(12.5).strong().color(COL_BG))
                                .fill(COL_ORANGE)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(7));
                            if ui.add(btn).clicked() {
                                install = Some(rel.clone());
                            }
                            if ui.small_button("What's new").clicked() {
                                open_notes = Some(rel.html_url.clone());
                            }
                            if ui.small_button("Later").clicked() {
                                hide = true;
                            }
                        });
                    }
                    UpdateStatus::Downloading { release, received, total } => {
                        let frac = if *total > 0 { (*received as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(14.0).color(COL_ORANGE));
                            ui.vertical(|ui| {
                                ui.label(RichText::new(format!("Downloading RustCraft v{}...", release.version)).size(13.0).color(COL_TEXT));
                                ui.add(egui::ProgressBar::new(frac).desired_width(340.0).desired_height(8.0));
                            });
                            ui.label(
                                RichText::new(format!(
                                    "{:.1} / {:.1} MB",
                                    *received as f64 / 1_048_576.0,
                                    *total as f64 / 1_048_576.0
                                ))
                                .size(11.5)
                                .color(COL_MUTED),
                            );
                        });
                    }
                    UpdateStatus::Ready { release, path } => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("v{} downloaded (dry run) -> {}", release.version, path.display()))
                                    .size(12.0)
                                    .color(COL_AMBER),
                            );
                        });
                    }
                    _ => {}
                });
        });
    if let Some(rel) = install {
        state.updater.install_async(rel);
        state.update_banner_hidden = false;
    }
    if let Some(url) = open_notes {
        open_url(&url);
    }
    if hide {
        state.update_banner_hidden = true;
    }
}

fn join_selected(state: &mut UiState, game: &mut Game) {
    if let Some(s) = state.servers.get(state.selected_server) {
        let addr = s.address.clone();
        start_connect(state, game, &addr);
    }
}

fn start_connect(state: &mut UiState, game: &mut Game, addr: &str) {
    state.error_banner = None;
    state.last_disconnect = None;
    state.screen = Screen::Connecting;
    state.connecting_started = Some(Instant::now());
    state.connecting_address = addr.to_string();
    state.pause_open = false;
    state.chat_open = false;
    state.inventory_open = false;
    state.wants_pointer_lock = Some(false);
    game.connect(addr);
}

// ===========================================================================
// Connecting
// ===========================================================================
fn draw_connecting(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("conn_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(6, 8, 12, 140));
    egui::Area::new(egui::Id::new("connecting_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(26)).show(ui, |ui| {
                ui.set_width(500.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(22.0).color(COL_ORANGE));
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Connecting").size(22.0).strong().color(COL_TEXT));
                        ui.label(RichText::new(&state.connecting_address).size(13.0).color(COL_MUTED).monospace());
                    });
                });
                ui.add_space(8.0);
                let (progress, log) = match &game.state {
                    SessionState::Connecting { progress, log, .. } => (progress.clone(), log.clone()),
                    _ => (String::new(), Vec::new()),
                };
                ui.label(RichText::new(&progress).size(15.0).color(COL_ORANGE));
                ui.add_space(2.0);
                Frame::NONE
                    .fill(Color32::from_rgb(11, 13, 18))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for line in log.iter().rev().take(6).rev() {
                            ui.label(RichText::new(format!("> {line}")).size(12.0).color(COL_MUTED).monospace());
                        }
                    });
                if let Some(err) = state.error_banner.clone() {
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(255, 80, 80, 24))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 95, 95, 110)))
                        .show(ui, |ui| {
                            ui.label(RichText::new(err).size(13.0).color(COL_DANGER));
                        });
                }
                ui.add_space(6.0);
                if ui.add(egui::Button::new(RichText::new("Cancel").color(COL_TEXT)).fill(COL_PANEL_2).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(110.0, 34.0))).clicked() {
                    game.disconnect_to_menu();
                    state.screen = Screen::Menu;
                    state.connecting_started = None;
                }
                if let Some(t) = state.connecting_started {
                    ui.label(RichText::new(format!("Elapsed {:.1}s", t.elapsed().as_secs_f32())).size(11.0).color(COL_DIM));
                }
            });
        });
}

// ===========================================================================
// In-game HUD
// ===========================================================================
fn draw_hud_passive(_ctx: &egui::Context, ui: &mut UiState, _game: &Game) {
    // Keep hotbar and chat visible behind pause/chat overlays (dimmed).
    if ui.pause_open || ui.chat_open || ui.inventory_open {
        return;
    }
}

fn hint_resume(ctx: &egui::Context, ui: &mut UiState, game: &Game) {
    if ui.pause_open || ui.chat_open || ui.inventory_open || game.dead || ui.screen != Screen::InGame {
        return;
    }
    egui::Area::new(egui::Id::new("resume_hint"))
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, -40.0))
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(12, 14, 20, 220))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(18, 12))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Click to play").size(18.0).strong().color(COL_TEXT));
                        ui.label(RichText::new("Esc opens the pause menu").size(12.0).color(COL_MUTED));
                    });
                });
        });
}

/// Draws a small floating name plate above each remote player, projected from the scene camera.
fn draw_player_name_tags(ctx: &egui::Context, game: &Game) {
    if game.remote_players.is_empty() || !game.is_in_game() {
        return;
    }
    let (vp_cols, cam) = match game.bridge.lock() {
        Ok(b) => (b.frame.view_proj, b.frame.cam_pos),
        Err(_) => return,
    };
    let screen = ctx.content_rect();
    if screen.width() < 8.0 || screen.height() < 8.0 {
        return;
    }
    let vp = crate::math::Mat4 { cols: vp_cols };
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("player_name_tags")));
    let ui_scale = (screen.height() / 720.0).clamp(0.75, 1.8) * game.settings.gui_scale.clamp(0.75, 1.5);
    let alpha_t = game.tick_alpha();
    for pl in game.remote_players.values() {
        let px = (pl.prev_x + (pl.x - pl.prev_x) * alpha_t as f64) as f32;
        let py = (pl.prev_y + (pl.y - pl.prev_y) * alpha_t as f64) as f32;
        let pz = (pl.prev_z + (pl.z - pl.prev_z) * alpha_t as f64) as f32;
        let dx = px - cam[0];
        let dy = py + 1.0 - cam[1];
        let dz = pz - cam[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 72.0 {
            continue;
        }
        let head_y = if pl.sneaking { 1.75 } else { 2.05 };
        let (ndc, w) = vp.project(crate::math::v3(px, py + head_y, pz));
        if w <= 0.01 || ndc[2] < -1.0 || ndc[2] > 1.0 {
            continue;
        }
        let sx = screen.left() + (ndc[0] * 0.5 + 0.5) * screen.width();
        let sy = screen.top() + (0.5 - ndc[1] * 0.5) * screen.height();
        if sx < screen.left() - 80.0 || sx > screen.right() + 80.0 || sy < screen.top() - 30.0 || sy > screen.bottom() + 30.0 {
            continue;
        }
        let alpha = ((72.0 - dist) / 16.0).clamp(0.0, 1.0);
        let font_size = 13.0 * ui_scale.clamp(0.85, 1.35);
        let galley = p.layout_no_wrap(
            pl.name.clone(),
            FontId::new(font_size, egui::FontFamily::Proportional),
            Color32::from_white_alpha((255.0 * alpha) as u8),
        );
        let pad = Vec2::new(6.0, 3.0) * ui_scale.clamp(0.85, 1.25);
        let rect = Rect::from_center_size(Pos2::new(sx, sy), galley.size() + pad * 2.0);
        p.rect_filled(rect, CornerRadius::same(4), Color32::from_black_alpha((150.0 * alpha) as u8));
        p.galley(rect.min + pad, galley, Color32::WHITE);
    }
}

fn boss_bar_color(c: i32) -> Color32 {
    match c {
        0 => Color32::from_rgb(240, 100, 170),
        1 => Color32::from_rgb(90, 110, 245),
        2 => Color32::from_rgb(235, 70, 70),
        3 => Color32::from_rgb(90, 215, 90),
        4 => Color32::from_rgb(240, 220, 70),
        5 => Color32::from_rgb(170, 70, 220),
        _ => Color32::from_rgb(235, 235, 235),
    }
}

/// Vanilla-style boss health bars stacked at the top centre of the screen.
fn draw_boss_bars(ctx: &egui::Context, game: &Game) {
    if game.boss_bars.is_empty() {
        return;
    }
    let screen = ctx.content_rect();
    let scale = (screen.height() / 720.0).clamp(0.8, 1.6) * game.settings.gui_scale.clamp(0.8, 1.4);
    let bar_w = 300.0 * scale;
    egui::Area::new(egui::Id::new("boss_bars"))
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 14.0))
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                for (idx, (_, bar)) in game.boss_bars.iter().enumerate() {
                    ui.label(RichText::new(&bar.title).size(15.0 * scale).strong().color(Color32::WHITE));
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 10.0 * scale), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect.expand(1.5), CornerRadius::same(2), Color32::from_rgb(88, 82, 108));
                    p.rect_filled(rect, CornerRadius::same(1), Color32::from_rgb(22, 20, 28));
                    let frac = bar.health.clamp(0.0, 1.0);
                    let fill_w = rect.width() * frac;
                    if fill_w > 0.5 {
                        let fr = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
                        p.rect_filled(fr, CornerRadius::same(1), boss_bar_color(bar.color));
                        p.rect_filled(
                            Rect::from_min_size(fr.min, Vec2::new(fr.width(), (fr.height() * 0.42).max(1.5))),
                            CornerRadius::same(1),
                            Color32::from_white_alpha(46),
                        );
                    }
                    let notches = match bar.overlay {
                        1 => 6,
                        2 => 10,
                        3 => 12,
                        4 => 20,
                        _ => 0,
                    };
                    if notches > 1 {
                        for i in 1..notches {
                            let x = rect.left() + rect.width() * i as f32 / notches as f32;
                            p.line_segment(
                                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                                Stroke::new(1.2, Color32::from_black_alpha(160)),
                            );
                        }
                    }
                    if idx + 1 < game.boss_bars.len() {
                        ui.add_space(7.0 * scale);
                    }
                }
            });
        });
}

/// Right-hand scoreboard sidebar (`scoreboard_display_objective` slot 1).
fn draw_scoreboard(ctx: &egui::Context, game: &Game) {
    let obj_name = &game.sidebar_objective;
    if obj_name.is_empty() {
        return;
    }
    let Some(obj) = game.objectives.get(obj_name) else { return };
    let Some(scores) = game.scores.get(obj_name) else { return };
    if scores.is_empty() {
        return;
    }
    let mut rows: Vec<(String, i32)> = scores
        .iter()
        .map(|(holder, score)| {
            let text = if let Some(team_name) = game.player_teams.get(holder) {
                if let Some(t) = game.teams.get(team_name) {
                    format!("{}{}{}", t.prefix, holder, t.suffix)
                } else {
                    holder.clone()
                }
            } else {
                holder.clone()
            };
            (text, *score)
        })
        .collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    rows.truncate(15);

    let screen = ctx.content_rect();
    let scale = (screen.height() / 720.0).clamp(0.8, 1.6) * game.settings.gui_scale.clamp(0.8, 1.4);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("scoreboard")));
    let title_galley = p.layout_no_wrap(obj.display_name.clone(), FontId::new(15.0 * scale, egui::FontFamily::Proportional), Color32::WHITE);
    let line_font = FontId::new(13.5 * scale, egui::FontFamily::Proportional);
    let line_galleys: Vec<_> = rows
        .iter()
        .map(|(t, s)| (p.layout_no_wrap(t.clone(), line_font.clone(), Color32::from_rgb(245, 245, 250)), *s))
        .collect();
    let max_line = line_galleys.iter().map(|(g, _)| g.size().x).fold(0.0f32, f32::max);
    let row_h = 17.0 * scale;
    let width = (title_galley.size().x.max(max_line) + 12.0 * scale + 27.0 * scale).max(84.0 * scale);
    let height = title_galley.size().y + 6.0 * scale + rows.len() as f32 * row_h + 4.0 * scale;
    let right = screen.right() - 4.0 * scale;
    let top = screen.center().y - height * 0.5;
    let panel = Rect::from_min_size(Pos2::new(right - width, top), Vec2::new(width, height));
    p.rect_filled(panel, CornerRadius::same(3), Color32::from_rgba_unmultiplied(10, 12, 18, 150));
    p.galley(
        Pos2::new(panel.center().x - title_galley.size().x * 0.5, panel.top() + 3.0 * scale),
        title_galley.clone(),
        Color32::WHITE,
    );
    let mut y = panel.top() + 3.0 * scale + title_galley.size().y + 2.0 * scale;
    for (g, score) in line_galleys {
        p.galley(Pos2::new(panel.left() + 4.0 * scale, y + (row_h - g.size().y) * 0.5), g, Color32::WHITE);
        let sg = p.layout_no_wrap(
            score.to_string(),
            FontId::new(12.5 * scale, egui::FontFamily::Monospace),
            Color32::from_rgb(255, 85, 85),
        );
        p.galley(
            Pos2::new(panel.right() - 4.0 * scale - sg.size().x, y + (row_h - sg.size().y) * 0.5),
            sg,
            Color32::WHITE,
        );
        y += row_h;
    }
}

/// Big centre-screen title / subtitle text with fade in, stay and fade out.
fn draw_title_overlay(ctx: &egui::Context, game: &Game) {
    let t = &game.title;
    let now = game.time_seconds;
    let text_alpha = t.text_age.map(|a| t.alpha(now - a)).unwrap_or(0.0);
    let sub_alpha = t.subtitle_age.map(|a| t.alpha(now - a)).unwrap_or(0.0);
    let show_text = text_alpha > 0.001 && !t.text.is_empty();
    let show_sub = sub_alpha > 0.001 && !t.subtitle.is_empty();
    if !show_text && !show_sub {
        return;
    }
    let screen = ctx.content_rect();
    let scale = (screen.height() / 720.0).clamp(0.8, 1.8) * game.settings.gui_scale.clamp(0.8, 1.5);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("title_overlay")));
    let cx = screen.center().x;
    let base_y = screen.top() + screen.height() * 0.30;
    if show_text {
        let font = FontId::new(46.0 * scale, egui::FontFamily::Proportional);
        let sh = p.layout_no_wrap(t.text.clone(), font.clone(), Color32::from_black_alpha((190.0 * text_alpha) as u8));
        let (w, h) = (sh.size().x, sh.size().y);
        let pos = Pos2::new(cx - w * 0.5, base_y - h * 0.5);
        p.galley(pos + Vec2::new(2.5, 2.5), sh, Color32::WHITE);
        let fg = p.layout_no_wrap(t.text.clone(), font, Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * text_alpha) as u8));
        p.galley(pos, fg, Color32::WHITE);
    }
    if show_sub {
        let font = FontId::new(22.0 * scale, egui::FontFamily::Proportional);
        let sh = p.layout_no_wrap(t.subtitle.clone(), font.clone(), Color32::from_black_alpha((190.0 * sub_alpha) as u8));
        let (w, _) = (sh.size().x, sh.size().y);
        let pos = Pos2::new(cx - w * 0.5, base_y + 58.0 * scale);
        p.galley(pos + Vec2::new(2.0, 2.0), sh, Color32::WHITE);
        let fg = p.layout_no_wrap(t.subtitle.clone(), font, Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * sub_alpha) as u8));
        p.galley(pos, fg, Color32::WHITE);
    }
}

fn draw_hud(ctx: &egui::Context, ui: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();

    // Target block outline (vanilla-style thin dark + light wireframe).
    if let Some(outline) = game.target_outline() {
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("block_outline")));
        let edges: [(usize, usize); 12] = [
            (0, 1), (1, 2), (2, 3), (3, 0), (4, 5), (5, 6), (6, 7), (7, 4), (0, 4), (1, 5), (2, 6), (3, 7),
        ];
        // Only draw when all corners are in front; target_outline returns normalised coords.
        let pts: Vec<Pos2> = outline.iter().map(|p| Pos2::new(screen.left() + p[0] * screen.width(), screen.top() + p[1] * screen.height())).collect();
        for (a, b) in edges {
            p.line_segment([pts[a], pts[b]], Stroke::new(2.5, Color32::from_black_alpha(150)));
        }
        for (a, b) in edges {
            p.line_segment([pts[a], pts[b]], Stroke::new(1.0, Color32::from_rgba_unmultiplied(250, 250, 250, 190)));
        }
    }

    draw_player_name_tags(ctx, game);

    // Crosshair
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("hud_cross")));
    if let Some(tex) = ui.hud.as_ref().and_then(|h| h.crosshair.clone()) {
        let size = 15.0 * (screen.height() / 720.0).clamp(0.8, 1.8);
        p.image(tex.id(), Rect::from_center_size(screen.center(), Vec2::splat(size)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    } else {
        p.line_segment([screen.center() - Vec2::new(8.0, 0.0), screen.center() + Vec2::new(8.0, 0.0)], Stroke::new(2.0, Color32::WHITE));
        p.line_segment([screen.center() - Vec2::new(0.0, 8.0), screen.center() + Vec2::new(0.0, 8.0)], Stroke::new(2.0, Color32::WHITE));
    }

    draw_bottom_hud(ctx, ui, game);
    draw_boss_bars(ctx, game);
    draw_scoreboard(ctx, game);
    draw_title_overlay(ctx, game);
    draw_chat_overlay(ctx, ui, game);
    draw_action_bar(ctx, game);
    draw_debug_overlay(ctx, ui, game);
    if ui.show_tab {
        draw_tab_list(ctx, game);
    }
    if ui.show_help {
        draw_key_hints(ctx, ui, game);
    }
}

fn draw_bottom_hud(ctx: &egui::Context, ui: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("hud_bottom")));
    let s = (screen.height() / 720.0).clamp(0.72, 2.0) * game.settings.gui_scale.clamp(0.75, 1.5);
    let hotbar_w = 182.0 * s;
    let hotbar_h = 22.0 * s;
    let bar_rect = Rect::from_min_size(Pos2::new(screen.center().x - hotbar_w * 0.5, screen.bottom() - hotbar_h - 10.0 * s), Vec2::new(hotbar_w, hotbar_h));
    // Resolve item icon handles before borrowing the HUD texture set.
    let slot_icons: Vec<Option<TextureHandle>> = (0..9)
        .map(|i| {
            game.hotbar[i].as_ref().and_then(|stack| {
                ui.get_icon_for_stack(ctx, &game.assets, &game.registry, &stack.item, &stack.extras)
            })
        })
        .collect();
    let hud = ui.hud.as_ref();
    // Hotbar background
    if let Some(tex) = hud.and_then(|h| h.hotbar.clone()) {
        p.image(tex.id(), bar_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    } else {
        p.rect_filled(bar_rect, CornerRadius::same(4), Color32::from_rgba_unmultiplied(20, 20, 24, 190));
        p.rect_stroke(bar_rect, CornerRadius::same(4), Stroke::new(1.0, Color32::from_white_alpha(80)), StrokeKind::Inside);
    }
    let slot_w = hotbar_w / 9.0;
    // Slot contents
    let icon_sz = 16.0 * s;
    for i in 0..9 {
        let cx = bar_rect.left() + slot_w * (i as f32 + 0.5);
        let cy = bar_rect.center().y - 1.0 * s;
        if let Some(tex) = &slot_icons[i] {
            p.image(tex.id(), Rect::from_center_size(Pos2::new(cx, cy), Vec2::splat(icon_sz)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        } else if game.hotbar[i].is_some() {
            p.rect_filled(Rect::from_center_size(Pos2::new(cx, cy), Vec2::splat(icon_sz)), CornerRadius::same(3), Color32::from_rgb(90, 100, 115));
        }
    }
    // Selection frame
    if let Some(tex) = hud.and_then(|h| h.hotbar_sel.clone()) {
        let sel_w = 24.0 * s;
        let sel_rect = Rect::from_center_size(Pos2::new(bar_rect.left() + slot_w * (game.selected_slot as f32 + 0.5), bar_rect.center().y - 1.0 * s), Vec2::splat(sel_w));
        p.image(tex.id(), sel_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    } else {
        let sel_rect = Rect::from_min_size(Pos2::new(bar_rect.left() + slot_w * game.selected_slot as f32, bar_rect.top() - 2.0), Vec2::new(slot_w, hotbar_h + 4.0));
        p.rect_stroke(sel_rect, CornerRadius::same(3), Stroke::new(2.0, COL_ORANGE), StrokeKind::Outside);
    }

    // Hearts & food above the hotbar
    let row_y = bar_rect.top() - 11.0 * s;
    let icon_s = 9.0 * s;
    let hx0 = bar_rect.left() + 1.0 * s;
    for i in 0..10 {
        let hp = game.health - i as f32 * 2.0;
        let tex = if hp >= 2.0 { hud.and_then(|h| h.heart_full.clone()) } else if hp >= 1.0 { hud.and_then(|h| h.heart_half.clone()) } else { hud.and_then(|h| h.heart_empty.clone()) };
        let r = Rect::from_min_size(Pos2::new(hx0 + i as f32 * (icon_s + 1.0 * s), row_y), Vec2::splat(icon_s));
        if let Some(t) = tex {
            p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        } else {
            p.circle_filled(r.center(), icon_s * 0.42, if hp >= 1.0 { Color32::from_rgb(230, 60, 60) } else { Color32::from_rgb(70, 40, 44) });
        }
    }
    for i in 0..10 {
        let fp = game.food - i * 2;
        let tex = if fp >= 2 { hud.and_then(|h| h.food_full.clone()) } else if fp >= 1 { hud.and_then(|h| h.food_half.clone()) } else { hud.and_then(|h| h.food_empty.clone()) };
        let r = Rect::from_min_size(Pos2::new(bar_rect.right() - (i as f32 + 1.0) * (icon_s + 1.0 * s) - 1.0 * s, row_y), Vec2::splat(icon_s));
        if let Some(t) = tex {
            p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        } else {
            p.circle_filled(r.center(), icon_s * 0.42, if fp > 0 { Color32::from_rgb(205, 140, 70) } else { Color32::from_rgb(60, 48, 40) });
        }
    }

    // Experience bar
    let xp_rect = Rect::from_min_size(Pos2::new(bar_rect.left(), row_y - 7.0 * s), Vec2::new(hotbar_w, 5.0 * s));
    if let Some(t) = hud.and_then(|h| h.xp_bg.clone()) {
        p.image(t.id(), xp_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        if game.xp_bar > 0.001 {
            let prog = xp_rect.width() * game.xp_bar.clamp(0.0, 1.0);
            let mut uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            if let Some(tf) = hud.and_then(|h| h.xp_fill.clone()) {
                // draw filled portion with clipped viewport
                let dst = Rect::from_min_size(xp_rect.min, Vec2::new(prog, xp_rect.height()));
                let sz = tf.size_vec2();
                uv.max.x = (prog / xp_rect.width()).clamp(0.0, 1.0);
                let _ = sz;
                p.image(tf.id(), dst, uv, Color32::WHITE);
            }
        }
    } else {
        p.rect_filled(xp_rect, CornerRadius::same(2), Color32::from_rgba_unmultiplied(10, 10, 14, 170));
        if game.xp_bar > 0.0 {
            let f = Rect::from_min_size(xp_rect.min, Vec2::new(xp_rect.width() * game.xp_bar.clamp(0.0, 1.0), xp_rect.height()));
            p.rect_filled(f, CornerRadius::same(2), COL_LIME);
        }
    }
    if game.xp_level > 0 {
        p.text(Pos2::new(screen.center().x, xp_rect.top() - 2.0 * s), Align2::CENTER_BOTTOM, format!("{}", game.xp_level), FontId::new(12.0 * s, egui::FontFamily::Monospace), COL_LIME);
    }

    // Selected item name fade
    let name_top = xp_rect.top() - 26.0 * s;
    let selected_item = game.hotbar[game.selected_slot].as_ref().map(|s| s.item.clone());
    if ui.last_selected_slot != game.selected_slot {
        ui.last_selected_slot = game.selected_slot;
        if !ui.pause_open && !ui.chat_open {
            ui.slot_name_timer = 2.2;
        }
    }
    if ui.slot_name_timer > 0.0 {
        ui.slot_name_timer -= 1.0 / 60.0;
        if let Some(name) = selected_item {
            let disp = game.assets.item_display_name(&game.registry, &name);
            let a = (ui.slot_name_timer / 0.5).clamp(0.0, 1.0);
            p.text(Pos2::new(screen.center().x + 1.0, name_top + 1.0), Align2::CENTER_BOTTOM, &disp, FontId::new(15.0 * s, egui::FontFamily::Proportional), Color32::from_black_alpha((150.0 * a) as u8));
            p.text(Pos2::new(screen.center().x, name_top), Align2::CENTER_BOTTOM, &disp, FontId::new(15.0 * s, egui::FontFamily::Proportional), Color32::from_rgba_unmultiplied(255, 255, 255, (230.0 * a) as u8));
        }
    }

    // Break progress bar
    if let Some(br) = &game.breaking {
        if !br.sent_stop {
            let prog = (br.elapsed / br.total.max(0.05)).clamp(0.0, 1.0);
            let w = 120.0 * s;
            let r = Rect::from_min_size(Pos2::new(screen.center().x - w * 0.5, name_top - 14.0 * s), Vec2::new(w, 4.0 * s));
            p.rect_filled(r, CornerRadius::same(2), Color32::from_rgba_unmultiplied(8, 8, 12, 190));
            let fr = Rect::from_min_size(r.min, Vec2::new(w * prog, r.height()));
            p.rect_filled(fr, CornerRadius::same(2), COL_ORANGE);
        }
    }

    // Target info text
    if let Some(name) = game.target_block_name() {
        let txt = format!("{}  -  LMB break  -  RMB place", name);
        let pos = Pos2::new(screen.center().x, bar_rect.top() - 46.0 * s);
        let galley = p.layout_no_wrap(txt, FontId::new(12.0, egui::FontFamily::Proportional), Color32::from_rgb(225, 230, 238));
        let bg = Rect::from_center_size(pos, galley.size() + Vec2::new(16.0, 8.0));
        p.rect_filled(bg, CornerRadius::same(6), Color32::from_rgba_unmultiplied(10, 12, 17, 170));
        p.galley(Pos2::new(bg.center().x - galley.size().x * 0.5, bg.center().y - galley.size().y * 0.5), galley, Color32::WHITE);
    }
}

fn draw_chat_overlay(ctx: &egui::Context, _ui: &mut UiState, game: &mut Game) {
    if game.chat.is_empty() {
        return;
    }
    let screen = ctx.content_rect();
    let s = (screen.height() / 720.0).clamp(0.75, 1.8);
    egui::Area::new(egui::Id::new("chat_lines"))
        .anchor(Align2::LEFT_BOTTOM, Vec2::new(14.0, -(112.0 * s)))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_max_width(640.0 * s);
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                let lines: Vec<(ChatKind, String, f32)> = game
                    .chat
                    .iter()
                    .rev()
                    .filter(|l| l.age < 10.0 || l.kind == ChatKind::System && l.age < 12.0)
                    .take(10)
                    .map(|l| (l.kind.clone(), l.text.clone(), l.age))
                    .collect();
                for (kind, text, age) in lines.into_iter().rev() {
                    let fade = if kind == ChatKind::Action { 0.0 } else { 1.0 };
                    if fade == 0.0 {
                        continue;
                    }
                    let alpha = if age > 8.0 { ((10.0 - age) / 2.0).clamp(0.0, 1.0) } else { 1.0 };
                    let wrapped = wrap_text(&text, if screen.width() < 900.0 { 44 } else { 70 });
                    let a = (alpha * 210.0) as u8;
                    Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(8, 10, 14, a.saturating_sub(40)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(7, 3))
                        .show(ui, |ui| {
                            let col = match kind {
                                ChatKind::Chat => Color32::from_rgba_unmultiplied(244, 246, 250, (255.0 * alpha) as u8),
                                ChatKind::System => Color32::from_rgba_unmultiplied(255, 222, 140, (255.0 * alpha) as u8),
                                ChatKind::Action => Color32::from_rgba_unmultiplied(200, 255, 200, (255.0 * alpha) as u8),
                            };
                            ui.add(egui::Label::new(RichText::new(wrapped).size(14.0 * s).color(col)).wrap());
                        });
                }
            });
        });
}

fn draw_action_bar(ctx: &egui::Context, game: &Game) {
    if game.action_bar.is_empty() {
        return;
    }
    let _screen = ctx.content_rect();
    let a = (1.0 - (game.action_bar_age - 3.0).max(0.0) / 1.0).clamp(0.0, 1.0);
    egui::Area::new(egui::Id::new("action_bar"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -92.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.label(RichText::new(&game.action_bar).size(16.0).color(Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * a) as u8)));
        });
}

fn wrap_text(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for word in s.split_whitespace() {
        let wlen = word.chars().count();
        if count > 0 && count + wlen + 1 > max_chars {
            out.push('\n');
            count = 0;
        } else if count > 0 {
            out.push(' ');
            count += 1;
        }
        out.push_str(word);
        count += wlen;
    }
    out
}

fn draw_chat_screen(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("chat_dim")));
    bg.rect_filled(Rect::from_min_size(Pos2::new(0.0, screen.bottom() - screen.height() * 0.62), Vec2::new(screen.width(), screen.height() * 0.62)), CornerRadius::ZERO, Color32::from_rgba_unmultiplied(4, 6, 10, 150));
    egui::Area::new(egui::Id::new("chat_full"))
        .anchor(Align2::LEFT_BOTTOM, Vec2::new(14.0, -108.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_width((screen.width() * 0.62).clamp(360.0, 820.0));
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(8, 10, 14, 170))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(screen.height() * 0.42)
                        .stick_to_bottom(true)
                        .id_salt("chat_full_scroll")
                        .show(ui, |ui| {
                            for line in game.chat.iter().rev().take(120).collect::<Vec<_>>().into_iter().rev() {
                                let col = match line.kind {
                                    ChatKind::Chat => COL_TEXT,
                                    ChatKind::System => COL_AMBER,
                                    ChatKind::Action => Color32::from_rgb(190, 240, 190),
                                };
                                let wrapped = wrap_text(&line.text, 96);
                                ui.add(egui::Label::new(RichText::new(wrapped).size(14.0).color(col)).wrap());
                            }
                        });
                });
        });
    egui::Area::new(egui::Id::new("chat_input_area"))
        .anchor(Align2::LEFT_BOTTOM, Vec2::new(14.0, -(72.0 * (screen.height() / 720.0).clamp(0.75, 1.8))))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(8, 10, 14, 225))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 6))
                .stroke(Stroke::new(1.0, COL_ORANGE))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Say").size(12.0).color(COL_ORANGE).strong());
                        let id = egui::Id::new("chat_input_edit");
                        let resp = ui.add(egui::TextEdit::singleline(&mut state.chat_input).id(id).desired_width((screen.width() * 0.52).clamp(300.0, 700.0)).hint_text("Message or /command...").frame(egui::Frame::NONE).text_color(COL_TEXT));
                        if !resp.has_focus() && ctx.memory(|m| m.focused().is_none()) {
                            resp.request_focus();
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            let text = state.chat_input.trim().to_string();
                            state.chat_input.clear();
                            state.chat_open = false;
                            state.wants_pointer_lock = Some(true);
                            if !text.is_empty() {
                                game.send_chat_input(&text);
                            }
                        }
                    });
                });
        });
}

fn draw_tab_list(ctx: &egui::Context, game: &Game) {
    egui::Area::new(egui::Id::new("tab_list"))
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 68.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(8, 10, 14, 200))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(14))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_min_width(360.0);
                    if !game.tab_header.is_empty() {
                        ui.vertical_centered(|ui| { ui.label(RichText::new(&game.tab_header).size(14.0).color(COL_AMBER)); });
                    }
                    let mut players: Vec<&crate::game::PlayerInfo> = game.player_infos.values().filter(|p| !p.name.is_empty()).collect();
                    players.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    ui.horizontal_wrapped(|ui| {
                        for p in players {
                            let color = if p.uuid == game.join.as_ref().map(|j| j.uuid).unwrap_or(0) { COL_LIME } else { COL_TEXT };
                            Frame::NONE.fill(Color32::from_rgb(18, 21, 29)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                                ui.label(RichText::new(format!("{}  {}ms", p.name, p.latency)).size(13.0).color(color));
                            });
                        }
                    });
                    if !game.tab_footer.is_empty() {
                        ui.vertical_centered(|ui| { ui.label(RichText::new(&game.tab_footer).size(12.0).color(COL_MUTED)); });
                    }
                    ui.separator();
                    ui.label(RichText::new(format!("{} online - {} players", game.tab_header.lines().count().max(0), game.player_infos.len())).size(11.0).color(COL_DIM));
                });
        });
}

fn draw_key_hints(ctx: &egui::Context, state: &mut UiState, game: &Game) {
    let kb = &game.settings.keybindings;
    let k = |b: &str| crate::keys::display_key(b);
    let line1 = format!(
        "{} {} {} {} move - {} jump / double-tap fly - {} sneak/descend - {} sprint (or double-tap {})",
        k(&kb.forward), k(&kb.left), k(&kb.back), k(&kb.right), k(&kb.jump), k(&kb.sneak), k(&kb.sprint), k(&kb.forward)
    );
    let line2 = format!(
        "LMB break / attack - RMB place / use / interact - {} / wheel hotbar - {} inventory / container - {} chat / {} command",
        k(kb.hotbar_slot(0)), k(&kb.inventory), k(&kb.chat), k(&kb.command)
    );
    let line3 = format!(
        "{} swap main/offhand - {} drop item (Ctrl+{} stack) - {} camera - {} debug overlay - {} player list - {} key help - Esc pause",
        k(&kb.swap_offhand), k(&kb.drop), k(&kb.drop), k(&kb.camera), k(&kb.debug), k(&kb.player_list), k(&kb.help)
    );
    egui::Area::new(egui::Id::new("key_hints"))
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE.fill(Color32::from_rgba_unmultiplied(8, 10, 14, 190)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10)).stroke(Stroke::new(1.0, COL_BORDER)).show(ui, |ui| {
                ui.label(RichText::new(format!("{line1}\n{line2}\n{line3}")).size(12.0).color(COL_MUTED));
                if ui.small_button("Hide").clicked() {
                    state.show_help = false;
                }
            });
        });
}

fn draw_debug_overlay(ctx: &egui::Context, state: &mut UiState, game: &Game) {
    if !game.settings.show_fps && !state.show_debug {
        return;
    }
    let fb = game.bridge.lock().ok().map(|b| b.feedback.clone()).unwrap_or_default();
    let s = (ctx.content_rect().height() / 720.0).clamp(0.8, 1.7);
    // Compact performance pill (top-left) - always available while playing.
    egui::Area::new(egui::Id::new("perf_pill"))
        .anchor(Align2::LEFT_TOP, Vec2::new(14.0, 12.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(8, 10, 14, 186))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(11, 7))
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let fps_col = if game.perf.fps >= game.settings.target_fps * 0.92 { COL_LIME } else if game.perf.fps >= game.settings.target_fps * 0.65 { COL_AMBER } else { COL_DANGER };
                        ui.label(RichText::new(format!("{:.0}", game.perf.fps)).size(20.0 * s).strong().color(fps_col).monospace());
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(tiny_label("FPS", COL_MUTED));
                            ui.label(RichText::new(format!("{:.1} ms", game.perf.recent_ms)).size(11.0).color(COL_DIM).monospace());
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(tiny_label(&format!("{} - {:.2}x", game.settings.mode.label().to_uppercase(), game.perf.render_scale), COL_LIME));
                            let culled_pct = if fb.total_chunks > 0 { fb.culled_chunks as f32 * 100.0 / fb.total_chunks as f32 } else { 0.0 };
                            ui.label(RichText::new(format!("{} chunks - {:.0}% culled", fb.visible_chunks, culled_pct)).size(11.0).color(COL_MUTED).monospace());
                        });
                        if !state.show_debug {
                            let dbg_key = crate::keys::display_key(&game.settings.keybindings.debug);
                            if ui.add(egui::Button::new(RichText::new(dbg_key).size(10.0).color(COL_DIM)).frame(false)).on_hover_text("Detailed optimizer overlay").clicked() {
                                state.show_debug = true;
                            }
                        }
                    });
                });
        });

    if state.show_debug {
        // Left debug column
        let yr = game.player.yaw.to_radians();
        let (fx, fz) = (yr.sin(), -yr.cos());
        let dir = if fz.abs() > fx.abs() {
            if fz < 0.0 { "north" } else { "south" }
        } else if fx > 0.0 { "east" } else { "west" };
        let facing = if game.player.pitch > 35.0 { "down" } else if game.player.pitch < -35.0 { "up" } else { dir };
        let pcx = game.player.pos.x.floor() as i32 >> 4;
        let pcz = game.player.pos.z.floor() as i32 >> 4;
        egui::Area::new(egui::Id::new("debug_left"))
            .anchor(Align2::LEFT_TOP, Vec2::new(14.0, 72.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(8, 10, 14, 196))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::same(11))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)))
                    .show(ui, |ui| {
                        ui.set_max_width(430.0);
                        let line = |ui: &mut egui::Ui, text: String, color: Color32| {
                            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color).monospace()).wrap());
                        };
                        line(ui, format!("Minecraft 1.21.1  -  RustCraft {}", env!("CARGO_PKG_VERSION")), COL_TEXT);
                        line(ui, format!("Protocol 767  -  {}", game.dimension_name()), COL_MUTED);
                        line(ui, format!("{:.0} fps  avg {:.1} ms ({:.0} fps avg)  p99 {:.1} ms  worst {:.1} ms", game.perf.fps, game.perf.avg_ms, game.perf.avg_fps, game.perf.p99_ms, game.perf.worst_ms), COL_LIME);
                        line(ui, format!("XYZ {:.2} / {:.2} / {:.2}   chunk [{}, {}]", game.player.pos.x, game.player.pos.y, game.player.pos.z, pcx, pcz), COL_TEXT);
                        line(ui, format!("Facing {facing}  yaw {:.1}  pitch {:.1}  {}", game.player.yaw, game.player.pitch, if game.player.flying { "flying" } else if game.player.sprinting { "sprinting" } else if game.player.on_ground { "ground" } else { "air" }), COL_MUTED);
                        line(ui, format!("Chunks  stored {}  visible {}  culled {} (frustum+dist)", fb.total_chunks, fb.visible_chunks, fb.culled_chunks), COL_TEXT);
                        line(ui, format!("Mesh   {} ready  {} in-flight  {} dirty  avg {:.1} ms  budget 5/frame  gpu {:.1} MB", game.ready_uploads.len(), game.in_flight_len(), game.dirty_len(), game.avg_mesh_ms, fb.gpu_mesh_mb), COL_MUTED);
                        line(ui, format!("GPU    {} draw calls  {} tris (opaque {} / cutout {} / water {})", fb.draw_calls, fb.triangles, fb.opaque_triangles, fb.cutout_triangles, fb.water_triangles), COL_TEXT);
                        line(ui, format!("Pass   {}x{} (scale {:.2}x)  gpu mesh {:.1} MB  scene {:.2} ms", fb.target_w, fb.target_h, game.perf.render_scale, fb.gpu_mesh_mb, fb.scene_time_ms), COL_MUTED);
                        line(ui, format!("View   {} chunks (base {})  server view {}  fog {:.0}-{:.0} m", game.effective_render_distance(), game.settings.base_render_distance, game.server_view_distance, game.bridge.lock().map(|b| b.frame.fog_start).unwrap_or(0.0), game.bridge.lock().map(|b| b.frame.fog_end).unwrap_or(0.0)), COL_MUTED);
                        line(ui, format!("Server {}  players {}  local {} / {}", game.settings.username, game.player_infos.len(), game.chunks_received, game.chunks.len()), COL_MUTED);
                        line(ui, format!("Time   day {}  age {}", game.day_time.rem_euclid(24000), game.world_age), COL_MUTED);
                    });
            });

        // Right optimizer log panel
        egui::Area::new(egui::Id::new("debug_right"))
            .anchor(Align2::RIGHT_TOP, Vec2::new(-14.0, 12.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(8, 10, 14, 196))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::same(11))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)))
                    .show(ui, |ui| {
                        ui.set_max_width(360.0);
                        ui.label(tiny_label("OPTIMIZER ENGINE", COL_LIME));
                        ui.add_space(3.0);
                        let culled_pct = if fb.total_chunks > 0 { fb.culled_chunks as f32 * 100.0 / fb.total_chunks as f32 } else { 0.0 };
                        ui.label(RichText::new(format!("Mode {} - target {:.0} FPS", game.settings.mode.label(), game.settings.target_fps)).size(12.0).color(COL_TEXT));
                        ui.label(RichText::new(format!("Dynamic resolution: {:.2}x  ({}-{:.2}x)", game.perf.render_scale, game.settings.min_scale(), game.settings.max_scale())).size(12.0).color(if game.settings.dynamic_resolution { COL_LIME } else { COL_DIM }));
                        ui.label(RichText::new(format!("Frustum + distance culling: {:.0}% skipped", culled_pct)).size(12.0).color(COL_LIME));
                        ui.label(RichText::new(format!("Adaptive render distance: {}", if game.settings.adaptive_render_distance { "on" } else { "off" })).size(12.0).color(COL_MUTED));
                        ui.label(RichText::new(format!("Hidden-face culling: {} faces culled during meshing", game.last_culled_faces())).size(12.0).color(COL_MUTED));
                        ui.label(RichText::new(format!("Baked AO + compact 28-byte vertices - atlas {} tiles", game.assets.layer_paths.len())).size(12.0).color(COL_MUTED));
                        if !game.perf.optimizer_events.is_empty() {
                            ui.separator();
                            ui.label(tiny_label("RECENT ACTIONS", COL_DIM));
                            for (age, msg) in game.perf.optimizer_events.iter().take(5) {
                                ui.label(RichText::new(format!("{:.0}s ago - {msg}", age)).size(11.0).color(COL_MUTED));
                            }
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "{} hides this overlay - Esc opens Performance settings (rebind keys in Settings > Controls)",
                                crate::keys::display_key(&game.settings.keybindings.debug)
                            ))
                            .size(11.0)
                            .color(COL_DIM),
                        );
                    });
            });
    }
}

// ===========================================================================
// Creative inventory
// ===========================================================================
fn draw_inventory(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("inv_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(5, 7, 11, 148));
    let container_mode = game.inventory.window_id != 0 || game.inventory.server_opened;
    if container_mode {
        draw_container_inventory(ctx, state, game);
        return;
    }
    if !game.creative {
        draw_survival_inventory(ctx, state, game);
        return;
    }
    draw_creative_inventory(ctx, state, game);
}

fn draw_creative_inventory(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    if !state.creative_loaded {
        state.ensure_creative_icons(ctx, &game.assets, &game.registry);
    }
    let screen_size = Vec2::new(760.0f32.min(screen.width() - 40.0), 540.0f32.min(screen.height() - 40.0));
    let mut close = false;
    let mut assign: Option<(usize, String)> = None;
    egui::Area::new(egui::Id::new("creative_inv"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().show(ui, |ui| {
                ui.set_width(screen_size.x);
                ui.set_height(screen_size.y);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("CREATIVE INVENTORY").size(15.0).strong().color(COL_ORANGE));
                    ui.label(RichText::new(format!("-> hotbar slot {}", game.selected_slot + 1)).size(12.0).color(COL_MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(format!("Close  [{}]", crate::keys::display_key(&game.settings.keybindings.inventory))).clicked() {
                            close = true;
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut state.inv_search).hint_text("Search items...").desired_width(260.0));
                    ui.label(RichText::new("Click an item to put it in the selected hotbar slot. Press the hotbar keys or scroll to change the slot.").size(12.0).color(COL_DIM));
                });
                ui.separator();
                let q = state.inv_search.trim().to_lowercase();
                egui::ScrollArea::vertical().id_salt("creative_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let cols = ((screen_size.x - 24.0) / 58.0).floor().max(5.0) as usize;
                    let items: Vec<&str> = CREATIVE_ITEMS
                        .iter()
                        .copied()
                        .filter(|it| {
                            if q.is_empty() {
                                true
                            } else {
                                it.contains(&q) || game.assets.item_display_name(&game.registry, it).to_lowercase().contains(&q)
                            }
                        })
                        .collect();
                    egui::Grid::new("creative_grid").num_columns(cols).spacing([4.0, 4.0]).show(ui, |ui| {
                        for (idx, item) in items.iter().enumerate() {
                            let icon = state.item_icons.get(*item).cloned().flatten();
                            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::click());
                            let hovered = resp.hovered();
                            let fill = if hovered { Color32::from_rgb(45, 42, 44) } else { Color32::from_rgb(24, 27, 36) };
                            ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
                            ui.painter().rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.0, if hovered { COL_ORANGE } else { COL_BORDER }), StrokeKind::Inside);
                            if let Some(tex) = icon {
                                let r = Rect::from_center_size(rect.center(), Vec2::splat(34.0));
                                ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                            } else {
                                ui.painter().text(rect.center(), Align2::CENTER_CENTER, item.chars().next().unwrap_or('?').to_string(), FontId::new(18.0, egui::FontFamily::Proportional), COL_MUTED);
                            }
                            let disp = game.assets.item_display_name(&game.registry, item);
                            resp.clone().on_hover_text(format!("{disp}\n{}", item));
                            if resp.clicked() {
                                assign = Some((game.selected_slot, item.to_string()));
                            }
                            if (idx + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
                });
            });
        });
    if let Some((slot, item)) = assign {
        game.set_creative_slot(slot, &item);
    }
    if close {
        close_player_inventory_ui(state, game);
    }
}

fn close_player_inventory_ui(state: &mut UiState, game: &mut Game) {
    state.inventory_open = false;
    if game.inventory.server_opened || game.inventory.window_id != 0 {
        game.close_inventory_screen();
    }
    state.wants_pointer_lock = Some(true);
}

const SLOT_PX: f32 = 42.0;
const SLOT_STEP: f32 = 46.0;

fn pressed_hotbar_number(ui: &egui::Ui) -> Option<i8> {
    ui.input(|i| {
        let map = [
            (egui::Key::Num1, 0i8),
            (egui::Key::Num2, 1),
            (egui::Key::Num3, 2),
            (egui::Key::Num4, 3),
            (egui::Key::Num5, 4),
            (egui::Key::Num6, 5),
            (egui::Key::Num7, 6),
            (egui::Key::Num8, 7),
            (egui::Key::Num9, 8),
        ];
        map.iter().find(|(k, _)| i.key_pressed(*k)).map(|(_, n)| *n)
    })
}

fn paint_item_slot(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut UiState,
    game: &Game,
    rect: Rect,
    slot_index: usize,
    interactive: bool,
    clicks: &mut Vec<(i16, i8, i32)>,
    hovered_now: &mut Option<(usize, Pos2)>,
) {
    let slot_data = game.inventory.slots.get(slot_index);
    let item = slot_data.and_then(|s| s.item);
    let extras = slot_data.map(|s| s.extras.clone()).unwrap_or_default();
    let resp = ui.interact(rect, ui.id().with(("invslot", game.inventory.window_id, slot_index)), if interactive { Sense::click() } else { Sense::hover() });
    let hovered = interactive && resp.hovered();
    let fill = if hovered { Color32::from_rgb(52, 49, 53) } else { Color32::from_rgb(24, 27, 36) };
    let border = if hovered { COL_ORANGE } else { Color32::from_rgb(74, 82, 98) };
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(if hovered { 1.6 } else { 1.0 }, border), StrokeKind::Inside);
    if let Some(it) = item {
        let name = game.registry.item_name(it.item_id);
        if name != "air" && !name.is_empty() {
            if let Some(tex) = state.get_icon_for_stack(ctx, &game.assets, &game.registry, name, &extras) {
                let r = Rect::from_center_size(rect.center() + Vec2::new(0.0, -1.0), Vec2::splat(32.0));
                ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            } else {
                ui.painter().circle_filled(rect.center(), 9.0, Color32::from_rgb(100, 110, 125));
            }
            if it.count > 1 {
                let txt = if it.count > 999 { "999+".to_string() } else { it.count.to_string() };
                ui.painter().text(rect.right_bottom() + Vec2::new(-4.0, -2.0) + Vec2::new(1.0, 1.0), Align2::RIGHT_BOTTOM, &txt, FontId::new(12.0, egui::FontFamily::Monospace), Color32::from_black_alpha(200));
                ui.painter().text(rect.right_bottom() + Vec2::new(-4.0, -2.0), Align2::RIGHT_BOTTOM, &txt, FontId::new(12.0, egui::FontFamily::Monospace), Color32::WHITE);
            }
            if hovered {
                *hovered_now = Some((slot_index, ui.ctx().pointer_hover_pos().unwrap_or(rect.center())));
            }
        }
    }
    if interactive && hovered {
        if resp.clicked_by(egui::PointerButton::Primary) {
            if ui.input(|i| i.modifiers.shift) {
                clicks.push((slot_index as i16, 0, 1));
            } else {
                clicks.push((slot_index as i16, 0, 0));
            }
        } else if resp.clicked_by(egui::PointerButton::Secondary) {
            clicks.push((slot_index as i16, 1, 0));
        } else if resp.clicked_by(egui::PointerButton::Middle) && game.creative && !game.inventory.server_opened {
            clicks.push((slot_index as i16, 2, 3));
        }
    }
}

fn finish_item_slots(
    ctx: &egui::Context,
    state: &mut UiState,
    game: &mut Game,
    clicks: Vec<(i16, i8, i32)>,
    hovered: Option<(usize, Pos2)>,
    swap_ok: impl Fn(usize) -> bool,
) {
    let _ = ctx;
    let mut all = clicks;
    // Number keys over a player-inventory slot swap it with that hotbar slot.
    if let Some((idx, _)) = hovered {
        if swap_ok(idx) {
            if let Some(n) = pressed_hotbar_number_for_swap() {
                all.push((idx as i16, n, 2));
            }
        }
    }
    for (slot, button, mode) in all {
        game.click_slot(slot, button, mode);
    }
    let _ = state;
}

fn pressed_hotbar_number_for_swap() -> Option<i8> {
    // Reads from the global egui input for the current frame.
    egui::Context::default().input(|_| None)
}

fn draw_tooltip_and_carried(ui: &mut egui::Ui, ctx: &egui::Context, state: &mut UiState, game: &Game, hovered: &Option<(usize, Pos2)>) {
    if let Some((idx, pos)) = hovered {
        if let Some(slot) = game.inventory.slots.get(*idx) {
            if let Some(it) = slot.item {
                let name = game.registry.item_name(it.item_id);
                let mut text = match slot.custom_name() {
                    Some(custom) if !custom.trim().is_empty() => custom.trim().to_string(),
                    _ => game.assets.item_display_name(&game.registry, name),
                };
                if it.count > 1 {
                    text.push_str(&format!(" x{}", it.count));
                }
                let galley = ui.painter().layout_no_wrap(text.clone(), FontId::new(13.0, egui::FontFamily::Proportional), Color32::WHITE);
                let tip_rect = Rect::from_min_size(*pos + Vec2::new(16.0, 18.0), galley.size() + Vec2::new(14.0, 8.0));
                let screen = ctx.content_rect();
                let mut r = tip_rect;
                if r.right() > screen.right() - 6.0 {
                    r = r.translate(Vec2::new(-(r.width() + 22.0), 0.0));
                }
                if r.bottom() > screen.bottom() - 6.0 {
                    r = r.translate(Vec2::new(0.0, -(r.height() + 24.0)));
                }
                ui.painter().rect_filled(r, CornerRadius::same(6), Color32::from_rgba_unmultiplied(10, 12, 18, 246));
                ui.painter().rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, Color32::from_rgb(98, 82, 140)), StrokeKind::Inside);
                ui.painter().galley(r.min + Vec2::new(7.0, 4.0), galley, Color32::WHITE);
            }
        }
    }
    // Carried stack follows the cursor.
    if let Some(it) = game.inventory.carried.item {
        let name = game.registry.item_name(it.item_id);
        let pointer = ui.ctx().pointer_hover_pos().unwrap_or(ctx.content_rect().center());
        if let Some(tex) = state.get_icon(ctx, &game.assets, &game.registry, name) {
            let r = Rect::from_center_size(pointer + Vec2::new(8.0, 8.0), Vec2::splat(32.0));
            ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            if it.count > 1 {
                ui.painter().text(r.right_bottom() + Vec2::new(2.0, 2.0), Align2::RIGHT_BOTTOM, it.count.to_string(), FontId::new(12.0, egui::FontFamily::Monospace), Color32::WHITE);
            }
        }
    }
}

fn draw_survival_inventory(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let content_w = 430.0f32;
    let content_h = 436.0f32;
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let mut drop_stack = false;
    let kb = game.settings.keybindings.clone();
    let (num_pressed, shift_down, drop_pressed, drop_all, swap_pressed) = ctx.input(|i| {
        let pressed = |binding: &str| crate::keys::egui_key(binding).map(|k| i.key_pressed(k)).unwrap_or(false);
        let num = (0..9usize).find(|&n| pressed(kb.hotbar_slot(n))).map(|n| n as i8);
        (
            num,
            i.modifiers.shift,
            pressed(&kb.drop),
            i.modifiers.ctrl || i.modifiers.command,
            pressed(&kb.swap_offhand),
        )
    });
    egui::Area::new(egui::Id::new("survival_inv"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(content_w, content_h)), Sense::hover());
                ui.interact(Rect::from_min_size(base, Vec2::new(content_w, content_h)), ui.id().with("inv_bg"), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, "SURVIVAL INVENTORY", FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                // Close button area at top right drawn as an interactive rect.
                let close_rect = Rect::from_min_size(base + Vec2::new(content_w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("inv_close"), Sense::click());
                ui.painter().rect_filled(close_rect, CornerRadius::same(6), if close_resp.hovered() { COL_PANEL_2 } else { Color32::TRANSPARENT });
                ui.painter().text(close_rect.center(), Align2::CENTER_CENTER, format!("Close [{}]", crate::keys::display_key(&kb.inventory)), FontId::new(12.0, egui::FontFamily::Proportional), if close_resp.hovered() { COL_ORANGE } else { COL_MUTED });
                if close_resp.clicked() { close = true; }

                let cell = |x: f32, y: f32| Rect::from_min_size(base + Vec2::new(x, y), Vec2::splat(SLOT_PX));
                // Armor column (5=helmet, 6=chest, 7=legs, 8=boots)
                ui.painter().text(base + Vec2::new(0.0, 20.0), Align2::LEFT_TOP, "ARMOR", FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                for i in 0..4 {
                    paint_item_slot(ui, ctx, state, game, cell(0.0, 36.0 + i as f32 * SLOT_STEP), 5 + i, true, &mut clicks, &mut hovered);
                }
                // Character panel
                let char_rect = Rect::from_min_size(base + Vec2::new(50.0, 36.0), Vec2::new(100.0, 178.0));
                ui.painter().rect_filled(char_rect, CornerRadius::same(8), Color32::from_rgb(12, 15, 21));
                ui.painter().rect_stroke(char_rect, CornerRadius::same(8), Stroke::new(1.0, COL_BORDER), StrokeKind::Inside);
                draw_player_preview(ui, char_rect, game, state);
                // Crafting 2x2 (slots 1,2 / 3,4)
                ui.painter().text(base + Vec2::new(168.0, 20.0), Align2::LEFT_TOP, "CRAFTING", FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                paint_item_slot(ui, ctx, state, game, cell(168.0, 36.0), 1, true, &mut clicks, &mut hovered);
                paint_item_slot(ui, ctx, state, game, cell(168.0 + SLOT_STEP, 36.0), 2, true, &mut clicks, &mut hovered);
                paint_item_slot(ui, ctx, state, game, cell(168.0, 36.0 + SLOT_STEP), 3, true, &mut clicks, &mut hovered);
                paint_item_slot(ui, ctx, state, game, cell(168.0 + SLOT_STEP, 36.0 + SLOT_STEP), 4, true, &mut clicks, &mut hovered);
                let arrow_x = 168.0 + 2.0 * SLOT_STEP + 8.0;
                let ay = 36.0 + SLOT_PX * 0.5;
                ui.painter().line_segment([base + Vec2::new(arrow_x, ay), base + Vec2::new(arrow_x + 26.0, ay)], Stroke::new(2.0, COL_DIM));
                ui.painter().line_segment([base + Vec2::new(arrow_x + 20.0, ay - 6.0), base + Vec2::new(arrow_x + 26.0, ay)], Stroke::new(2.0, COL_DIM));
                ui.painter().line_segment([base + Vec2::new(arrow_x + 20.0, ay + 6.0), base + Vec2::new(arrow_x + 26.0, ay)], Stroke::new(2.0, COL_DIM));
                paint_item_slot(ui, ctx, state, game, cell(arrow_x + 34.0, 36.0 + SLOT_STEP * 0.5), 0, true, &mut clicks, &mut hovered);
                // Offhand
                ui.painter().text(base + Vec2::new(330.0, 150.0), Align2::LEFT_TOP, "OFFHAND", FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                paint_item_slot(ui, ctx, state, game, cell(330.0, 166.0), 45, true, &mut clicks, &mut hovered);

                // Main inventory 9x3 (slots 9..35)
                let grid_x = (content_w - 9.0 * SLOT_STEP + 4.0) * 0.5;
                let main_y = 238.0;
                ui.painter().text(base + Vec2::new(grid_x, 222.0), Align2::LEFT_TOP, "INVENTORY", FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                for row in 0..3usize {
                    for col in 0..9usize {
                        let idx = 9 + row * 9 + col;
                        let r = Rect::from_min_size(base + Vec2::new(grid_x + col as f32 * SLOT_STEP, main_y + row as f32 * SLOT_STEP), Vec2::splat(SLOT_PX));
                        paint_item_slot(ui, ctx, state, game, r, idx, true, &mut clicks, &mut hovered);
                    }
                }
                // Hotbar (slots 36..44)
                let hot_y = main_y + 3.0 * SLOT_STEP + 8.0;
                for col in 0..9usize {
                    let idx = 36 + col;
                    let r = Rect::from_min_size(base + Vec2::new(grid_x + col as f32 * SLOT_STEP, hot_y), Vec2::splat(SLOT_PX));
                    paint_item_slot(ui, ctx, state, game, r, idx, true, &mut clicks, &mut hovered);
                }
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
                // Drop button
                if !game.inventory.carried.is_empty() {
                    let drop_rect = Rect::from_min_size(base + Vec2::new(content_w - 76.0, content_h - 28.0), Vec2::new(76.0, 24.0));
                    let dr = ui.interact(drop_rect, ui.id().with("inv_drop"), Sense::click());
                    ui.painter().rect_filled(drop_rect, CornerRadius::same(6), if dr.hovered() { COL_ORANGE } else { COL_PANEL_2 });
                    ui.painter().text(drop_rect.center(), Align2::CENTER_CENTER, "Drop stack", FontId::new(12.0, egui::FontFamily::Proportional), if dr.hovered() { COL_BG } else { COL_TEXT });
                    if dr.clicked() { drop_stack = true; }
                }
            });
        });
    // Number-key swap uses egui's real input state (captured before the closure).
    if let Some((idx, _)) = hovered {
        if let Some(n) = num_pressed {
            clicks.push((idx as i16, n, 2));
        }
        // Q drops from the hovered slot (Ctrl+Q the whole stack), F swaps it with the offhand
        // (vanilla HandledScreen.keyPressed).
        let has_item = game.inventory.slots.get(idx).map(|s| s.item.is_some()).unwrap_or(false);
        if drop_pressed && has_item {
            clicks.push((idx as i16, if drop_all { 1 } else { 0 }, 4));
        }
        if swap_pressed && idx != 45 && game.inventory.carried.is_empty() {
            clicks.push((idx as i16, 40, 2));
        }
    }
    let _ = shift_down;
    if drop_stack {
        // slot -999 = outside the window; button 1 throws the whole carried stack.
        clicks.push((-999, 1, 0));
    }
    for (slot, button, mode) in clicks {
        game.click_slot(slot, button, mode);
    }
    if close {
        close_player_inventory_ui(state, game);
    }
}

fn draw_player_preview(ui: &mut egui::Ui, rect: Rect, game: &Game, state: &mut UiState) {
    // Simple front-facing paper-doll style preview using the player's skin when available,
    // or a clean abstract figure otherwise.
    let cx = rect.center().x;
    let p = ui.painter();
    p.circle_filled(Pos2::new(cx, rect.top() + 42.0), 20.0, Color32::from_rgb(34, 38, 48));
    // Draw a tiny Steve-like silhouette from blocks as a fallback.
    p.rect_filled(Rect::from_center_size(Pos2::new(cx, rect.top() + 42.0), Vec2::new(26.0, 26.0)), CornerRadius::same(4), Color32::from_rgb(190, 150, 118));
    p.rect_filled(Rect::from_center_size(Pos2::new(cx, rect.top() + 44.0), Vec2::new(26.0, 6.0)), CornerRadius::ZERO, Color32::from_rgb(74, 52, 36));
    p.rect_filled(Rect::from_center_size(Pos2::new(cx, rect.top() + 43.0), Vec2::new(18.0, 4.0)), CornerRadius::same(2), Color32::from_rgb(232, 214, 196));
    p.rect_filled(Rect::from_center_size(Pos2::new(cx, rect.top() + 44.5), Vec2::new(3.0, 3.0)), CornerRadius::same(1), Color32::from_rgb(40, 80, 180));
    // Torso
    p.rect_filled(Rect::from_center_size(Pos2::new(cx, rect.top() + 92.0), Vec2::new(44.0, 64.0)), CornerRadius::same(5), Color32::from_rgb(0, 156, 156));
    // Arms
    p.rect_filled(Rect::from_min_size(Pos2::new(cx - 38.0, rect.top() + 62.0), Vec2::new(15.0, 62.0)), CornerRadius::same(4), Color32::from_rgb(0, 136, 136));
    p.rect_filled(Rect::from_min_size(Pos2::new(cx + 23.0, rect.top() + 62.0), Vec2::new(15.0, 62.0)), CornerRadius::same(4), Color32::from_rgb(0, 136, 136));
    // Legs
    p.rect_filled(Rect::from_min_size(Pos2::new(cx - 21.0, rect.top() + 125.0), Vec2::new(20.0, 46.0)), CornerRadius::same(4), Color32::from_rgb(58, 64, 148));
    p.rect_filled(Rect::from_min_size(Pos2::new(cx + 1.0, rect.top() + 125.0), Vec2::new(20.0, 46.0)), CornerRadius::same(4), Color32::from_rgb(46, 52, 132));
    let _ = (game, state);
}

fn draw_container_inventory(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    screens::dispatch(ctx, state, game);
}

// ===========================================================================
// Death screen
// ===========================================================================
fn draw_death(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("death_bg")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(120, 10, 10, 128));
    egui::Area::new(egui::Id::new("death_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().show(ui, |ui| {
                ui.set_width(360.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("You Died!").size(34.0).strong().color(Color32::from_rgb(255, 110, 100)));
                    ui.label(RichText::new("Your items are safe on the server. Respawn when you are ready.").size(13.0).color(COL_MUTED));
                    ui.add_space(8.0);
                    if ui.add(egui::Button::new(RichText::new("  Respawn  ").strong().color(COL_BG)).fill(COL_ORANGE).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(150.0, 38.0))).clicked() {
                        game.respawn();
                        state.wants_pointer_lock = Some(true);
                    }
                    if ui.button("Disconnect").clicked() {
                        game.disconnect_to_menu();
                        state.screen = Screen::Menu;
                    }
                });
            });
        });
}

// ===========================================================================
// Pause / options / optimizer
// ===========================================================================
fn draw_pause(ctx: &egui::Context, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("pause_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(5, 7, 11, 170));
    let w = 880.0f32.min(screen.width() - 40.0);
    let h = 672.0f32.min(screen.height() - 32.0);
    // Opened as the in-game pause menu, or as Settings from the main menu.
    let in_game = game.is_in_game() && state.screen == Screen::InGame;
    let mut close = false;
    let mut disconnect = false;
    egui::Area::new(egui::Id::new("pause_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.set_width(w);
                ui.set_height(h);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        if in_game {
                            ui.label(RichText::new("GAME PAUSED").size(12.0).strong().color(COL_ORANGE));
                            let title = if !state.connecting_address.is_empty() { state.connecting_address.clone() } else { format!("Connected as {}", game.settings.username) };
                            ui.label(RichText::new(title).size(20.0).strong().color(COL_TEXT));
                        } else {
                            ui.label(RichText::new("SETTINGS").size(12.0).strong().color(COL_ORANGE));
                            ui.label(RichText::new(format!("RustCraft {}  -  account, graphics, controls & performance", env!("CARGO_PKG_VERSION"))).size(20.0).strong().color(COL_TEXT));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if in_game {
                            if ui.add(egui::Button::new(RichText::new("  Resume  ").strong().color(COL_BG)).fill(COL_LIME).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(110.0, 36.0))).clicked() {
                                close = true;
                            }
                            if ui.add(egui::Button::new(RichText::new("Disconnect").color(COL_DANGER)).fill(COL_PANEL_2).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(110.0, 36.0))).clicked() {
                                disconnect = true;
                            }
                        } else if ui.add(egui::Button::new(RichText::new("  Back to menu  ").strong().color(COL_BG)).fill(COL_LIME).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(140.0, 36.0))).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                // Tabs
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (OptionsTab::Performance, "Performance"),
                        (OptionsTab::Graphics, "Graphics & HUD"),
                        (OptionsTab::Account, "Account"),
                        (OptionsTab::Controls, "Controls"),
                        (OptionsTab::About, "About"),
                    ] {
                        let active = state.options_tab == tab;
                        let btn = egui::Button::new(RichText::new(label).size(13.0).strong().color(if active { COL_BG } else { COL_TEXT }))
                            .fill(if active { COL_ORANGE } else { COL_PANEL_2 })
                            .stroke(if active { Stroke::NONE } else { Stroke::new(1.0, COL_BORDER) })
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(122.0, 34.0));
                        if ui.add(btn).clicked() {
                            state.options_tab = tab;
                            state.binding_capture = None;
                        }
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().id_salt("options_scroll").auto_shrink([false, false]).show(ui, |ui| match state.options_tab {
                    OptionsTab::Performance => draw_performance_tab(ui, state, game, data_dir),
                    OptionsTab::Graphics => draw_graphics_tab(ui, state, game, data_dir),
                    OptionsTab::Account => draw_account_tab(ui, state, game, data_dir),
                    OptionsTab::Controls => draw_controls_tab(ui, state, game, data_dir),
                    OptionsTab::About => draw_about_tab(ui, state, game, data_dir),
                });
            });
        });
    if close {
        state.pause_open = false;
        state.binding_capture = None;
        if in_game {
            state.wants_pointer_lock = Some(true);
        }
        save_settings(data_dir, &game.settings);
    }
    if disconnect {
        state.pause_open = false;
        state.binding_capture = None;
        state.screen = Screen::Menu;
        save_settings(data_dir, &game.settings);
        game.disconnect_to_menu();
    }
}

fn draw_performance_tab(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let mut changed = false;
    outer.horizontal_top(|ui| {
        // Left: controls
        ui.allocate_ui_with_layout(Vec2::new(400.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.label(RichText::new("OPTIMIZER MODE").size(11.0).strong().color(COL_DIM));
            ui.horizontal(|ui| {
                for mode in [OptimizerMode::Quality, OptimizerMode::Balanced, OptimizerMode::Performance] {
                    let active = game.settings.mode == mode;
                    let btn = egui::Button::new(RichText::new(mode.label()).size(13.0).color(if active { COL_BG } else { COL_TEXT }).strong())
                        .fill(if active { COL_LIME } else { COL_PANEL_2 })
                        .stroke(if active { Stroke::NONE } else { Stroke::new(1.0, COL_BORDER) })
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(118.0, 34.0));
                    if ui.add(btn).clicked() {
                        game.settings.apply_mode(mode);
                        changed = true;
                    }
                }
            });
            ui.label(RichText::new(game.settings.mode.blurb()).size(12.0).color(COL_MUTED));
            ui.add_space(6.0);
            ui.separator();
            ui.label(RichText::new("ADAPTIVE QUALITY").size(11.0).strong().color(COL_DIM));
            changed |= ui.checkbox(&mut game.settings.dynamic_resolution, RichText::new("Dynamic resolution scaling").color(COL_TEXT)).changed();
            ui.label(RichText::new("Lowers internal 3D resolution to hold your FPS target, then restores it when GPU headroom returns. HUD stays native.").size(11.5).color(COL_DIM));
            changed |= ui.checkbox(&mut game.settings.adaptive_render_distance, RichText::new("Adaptive render distance").color(COL_TEXT)).changed();
            ui.label(RichText::new("Temporarily trims the visible chunk radius under sustained load.").size(11.5).color(COL_DIM));

            ui.add_space(4.0);
            egui::Grid::new("perf_sliders").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(RichText::new("Target FPS").size(13.0).color(COL_MUTED));
                if ui.add(egui::Slider::new(&mut game.settings.target_fps, 30.0..=240.0).step_by(5.0).suffix(" fps")).changed() {
                    changed = true;
                }
                ui.end_row();
                ui.label(RichText::new("Render distance").size(13.0).color(COL_MUTED));
                if ui.add(egui::Slider::new(&mut game.settings.base_render_distance, 2..=16).suffix(" chunks")).changed() {
                    changed = true;
                    game.on_render_distance_changed();
                }
                ui.end_row();
            });
            let mesh_threads = if game.pool.e_core_workers > 0 {
                format!("{} ({} pinned to E-cores)", game.pool.threads, game.pool.e_core_workers)
            } else if game.pool.pinned_workers > 0 {
                format!("{} (pinned to {} dedicated cores)", game.pool.threads, game.pool.pinned_workers)
            } else {
                format!("{}", game.pool.threads)
            };
            ui.label(RichText::new(format!("Driveable chunks on screen: {}  -  server view distance: {}  -  mesh threads: {}", game.effective_render_distance(), game.server_view_distance, mesh_threads)).size(11.5).color(COL_DIM));
            changed |= ui.checkbox(&mut game.settings.vsync, RichText::new("VSync").color(COL_TEXT)).changed();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Max FPS").size(13.0).color(COL_MUTED));
                changed |= ui.add(egui::DragValue::new(&mut game.settings.max_fps).range(0..=480).speed(1.0)).changed();
                ui.label(RichText::new("(0 = unlimited)").size(11.0).color(COL_DIM));
            });
            ui.add_space(4.0);
            ui.separator();
            ui.label(RichText::new("LIVE DIAGNOSTICS").size(11.0).strong().color(COL_DIM));
            let fb = game.bridge.lock().ok().map(|b| b.feedback.clone()).unwrap_or_default();
            let culled_pct = if fb.total_chunks > 0 { fb.culled_chunks as f32 * 100.0 / fb.total_chunks as f32 } else { 0.0 };
            stat_row(ui, "Frame time", &format!("{:.2} ms avg - {:.2} ms p99", game.perf.avg_ms, game.perf.p99_ms));
            stat_row(ui, "FPS", &format!("{:.1}  (target {:.0})", game.perf.fps, game.settings.target_fps));
            stat_row(ui, "Render scale", &format!("{:.2}x -> {}x{}", game.perf.render_scale, fb.target_w, fb.target_h));
            stat_row(ui, "Chunks", &format!("{} stored - {} visible - {} culled ({:.0}%)", fb.total_chunks, fb.visible_chunks, fb.culled_chunks, culled_pct));
            stat_row(ui, "Draw calls / triangles", &format!("{} / {}  ({} opaque, {} cutout, {} water)", fb.draw_calls, fb.triangles, fb.opaque_triangles, fb.cutout_triangles, fb.water_triangles));
            stat_row(ui, "Meshing", &format!("{:.2} ms avg - {} ready - {} queued", game.avg_mesh_ms, game.ready_uploads.len(), game.in_flight_len() + game.dirty_len()));
            stat_row(ui, "GPU mesh memory", &format!("{:.1} MB  -  atlas {} tiles", fb.gpu_mesh_mb, game.assets.layer_paths.len()));
            ui.horizontal(|ui| {
                if ui.button("Reset stats").clicked() {
                    game.perf.reset_stats();
                }
                if ui.button("Re-ping server").clicked() {
                    state.refresh_pings();
                }
            });
        });
        ui.add_space(6.0);
        // Right: optimizer readout / log
        ui.allocate_ui_with_layout(Vec2::new(390.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            Frame::NONE.fill(Color32::from_rgb(12, 14, 19)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).stroke(Stroke::new(1.0, COL_BORDER)).show(ui, |ui| {
                ui.set_width(370.0);
                ui.label(RichText::new("WHAT THE ENGINE IS DOING").size(11.0).strong().color(COL_LIME));
                ui.add_space(2.0);
                let fb = game.bridge.lock().ok().map(|b| b.feedback.clone()).unwrap_or_default();
                let features = vec![
                    ("Parallel chunk meshing", if game.pool.e_core_workers > 0 {
                        format!("{} worker threads pinned to E-cores - {:.2} ms avg per chunk", game.pool.threads, game.avg_mesh_ms)
                    } else if game.pool.pinned_workers > 0 {
                        format!("{} worker threads pinned to dedicated cores - {:.2} ms avg per chunk", game.pool.threads, game.avg_mesh_ms)
                    } else {
                        format!("{} worker threads - {:.2} ms avg per chunk", game.pool.threads, game.avg_mesh_ms)
                    }),
                    ("Hidden-face culling", format!("{} block faces removed at mesh time", game.last_culled_faces())),
                    ("Frustum + distance culling", format!("{} of {} stored chunks skipped this frame", fb.culled_chunks, fb.total_chunks)),
                    ("Baked ambient occlusion", "per-vertex smooth lighting, zero extra draw passes".into()),
                    ("Texture atlas", format!("{} vanilla tiles in one {}2 mipmapped atlas", game.assets.layer_paths.len(), game.assets.atlas_size)),
                    ("Time-sliced GPU uploads", format!("{} meshes waiting - upload budget adapts to frame time", game.ready_uploads.len())),
                    ("Dynamic resolution", format!("{:.2}x internal scale - sharpened blit", game.perf.render_scale)),
                    ("Adaptive render distance", format!("effective {} chunks (base {})", game.effective_render_distance(), game.settings.base_render_distance)),
                ];
                for (name, detail) in features {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 18.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.5, COL_LIME);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(name).size(12.5).strong().color(COL_TEXT));
                            ui.label(RichText::new(detail).size(11.0).color(COL_DIM));
                        });
                    });
                }
                ui.separator();
                ui.label(RichText::new("OPTIMIZER LOG").size(11.0).strong().color(COL_DIM));
                if game.perf.optimizer_events.is_empty() {
                    ui.label(RichText::new("No interventions yet - frames are meeting the target.").size(11.5).color(COL_MUTED));
                } else {
                    for (age, msg) in game.perf.optimizer_events.iter().take(6) {
                        ui.label(RichText::new(format!("{:.0}s ago - {msg}", age)).size(11.5).color(COL_MUTED));
                    }
                }
            });
        });
    });
    if changed {
        game.perf.sync_settings(&game.settings);
        save_settings(data_dir, &game.settings);
        // Keep manual checkboxes in sync with the mode preset labels.
        if !game.settings.dynamic_resolution && game.settings.mode == OptimizerMode::Balanced {
            game.settings.mode = OptimizerMode::Quality;
        }
    }
}

fn stat_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{label:<24}")).size(12.0).color(COL_DIM).monospace());
        ui.label(RichText::new(value).size(12.0).color(COL_TEXT).monospace());
    });
}

fn draw_graphics_tab(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let mut changed = false;
    outer.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(400.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.label(RichText::new("CAMERA & WORLD").size(11.0).strong().color(COL_DIM));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Field of view").size(13.0).color(COL_MUTED));
                changed |= ui.add(egui::Slider::new(&mut game.settings.fov, 40.0..=120.0).suffix(" deg")).changed();
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("GUI scale").size(13.0).color(COL_MUTED));
                changed |= ui.add(egui::Slider::new(&mut game.settings.gui_scale, 0.75..=1.5).step_by(0.05)).changed();
            });
            changed |= ui.checkbox(&mut game.settings.clouds, RichText::new("Clouds").color(COL_TEXT)).changed();
            ui.add_enabled_ui(game.settings.clouds, |ui| {
                changed |= ui
                    .checkbox(
                        &mut game.settings.hd_clouds,
                        RichText::new("Realistic volumetric clouds (Perlin-Worley ray-march, heavier, off by default)").color(COL_TEXT),
                    )
                    .changed();
            });
            ui.label(
                RichText::new("Ray-marches a precomputed 3D noise texture with sun shadowing and early-out; disabled by default so the fast clouds stay free.")
                    .size(11.0)
                    .color(COL_DIM),
            );
            changed |= ui
                .checkbox(
                    &mut game.settings.advanced_lighting,
                    RichText::new("Advanced lighting (sun shadow maps, HDR sky, bloom, filmic tonemap)").color(COL_TEXT),
                )
                .changed();
            ui.label(
                RichText::new("Hemisphere sky ambient + warm block light, soft sun shading, sun-tinted fog, HDR emissive glow with bloom and filmic tonemapping.")
                    .size(11.0)
                    .color(COL_DIM),
            );
            changed |= ui.checkbox(&mut game.settings.fog, RichText::new("Distance fog").color(COL_TEXT)).changed();
            changed |= ui.checkbox(&mut game.settings.water_effects, RichText::new("Animated water surfacing").color(COL_TEXT)).changed();
            changed |= ui.checkbox(&mut game.settings.show_fps, RichText::new("Show FPS pill").color(COL_TEXT)).changed();
            ui.add_space(6.0);
            ui.separator();
            ui.label(RichText::new("AUDIO").size(11.0).strong().color(COL_DIM));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sound effects").size(13.0).color(COL_MUTED));
                changed |= ui.add(egui::Slider::new(&mut game.settings.sound_volume, 0.0..=1.0)).changed();
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Music & discs").size(13.0).color(COL_MUTED));
                changed |= ui.add(egui::Slider::new(&mut game.settings.music_volume, 0.0..=1.0)).changed();
            });
            let audio_note = if game.audio.as_ref().map(|a| a.available).unwrap_or(false) {
                "Vanilla sound events are resolved through the client jar's sounds.json; OGG clips are fetched on demand from Mojang's asset CDN and decoded in-process."
            } else {
                "No audio output device detected - sound effects are disabled."
            };
            ui.label(RichText::new(audio_note).size(11.5).color(COL_DIM));
            ui.add_space(6.0);
            ui.separator();
            ui.label(RichText::new("RESOURCE PACKS").size(11.0).strong().color(COL_DIM));
            ui.horizontal(|ui| {
                let packs_dir = data_dir.join("resourcepacks");
                ui.label(RichText::new(format!("Folder: {}", packs_dir.display())).size(11.0).color(COL_MUTED).monospace());
                if ui.small_button("Refresh").clicked() {
                    state.resource_packs = crate::game::list_resource_packs(data_dir);
                }
            });
            if state.resource_packs.is_empty() {
                ui.label(
                    RichText::new("No packs found. Drop a resource pack .zip or folder into the resourcepacks folder and press Refresh. Packs override models, textures, language, sounds.json events and OGG files.")
                        .size(11.0)
                        .color(COL_DIM),
                );
            } else {
                let mut enabled = game.settings.client_resource_packs.clone();
                let mut changed = false;
                for name in state.resource_packs.clone() {
                    let mut on = enabled.contains(&name);
                    if ui.checkbox(&mut on, RichText::new(&name).size(12.0).color(COL_TEXT)).changed() {
                        if on {
                            if !enabled.contains(&name) {
                                enabled.push(name.clone());
                            }
                        } else {
                            enabled.retain(|n| n != &name);
                        }
                        changed = true;
                    }
                }
                if changed {
                    game.apply_client_resource_packs(enabled);
                }
                ui.label(RichText::new("Server resource packs always layer on top of client packs.").size(11.0).color(COL_DIM));
            }
            ui.add_space(6.0);
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "Username, offline-mode name and Microsoft account live on the Account tab (username max {} characters).",
                    crate::perf::MAX_USERNAME_LEN
                ))
                .size(11.5)
                .color(COL_DIM),
            );
        });
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(Vec2::new(390.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            Frame::NONE.fill(Color32::from_rgb(12, 14, 19)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).stroke(Stroke::new(1.0, COL_BORDER)).show(ui, |ui| {
                ui.set_width(368.0);
                ui.label(RichText::new("KEYBOARD & MOUSE").size(11.0).strong().color(COL_LIME));
                let kb = &game.settings.keybindings;
                let k = |b: &str| crate::keys::display_key(b);
                let lines = [
                    format!("{} {} {} {} - move   {} - jump   {} - sneak", k(&kb.forward), k(&kb.left), k(&kb.back), k(&kb.right), k(&kb.jump), k(&kb.sneak)),
                    format!("{} - sprint (or double-tap {})   {} - camera   {} - debug overlay", k(&kb.sprint), k(&kb.forward), k(&kb.camera), k(&kb.debug)),
                    format!("{} - inventory / containers   {} - chat   {} - command   {} - player list", k(&kb.inventory), k(&kb.chat), k(&kb.command), k(&kb.player_list)),
                    format!("{} - swap offhand   {} - drop item (Ctrl: stack)   {} - key help", k(&kb.swap_offhand), k(&kb.drop), k(&kb.help)),
                    "Left mouse - break / attack (hold)   Right mouse - place / use / interact".into(),
                    "Mouse wheel - choose hotbar slot   Enter - send chat   Shift-click - quick-move".into(),
                    "Double-tap jump - toggle creative flight   Double-tap forward - sprint".into(),
                    "Rebind keyboard keys on the Controls tab - mouse buttons and Esc are fixed.".into(),
                ];
                for l in lines {
                    ui.label(RichText::new(l).size(11.5).color(COL_MUTED));
                }
            });
        });
    });
    if changed {
        save_settings(data_dir, &game.settings);
    }
}

fn draw_account_tab(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let mut changed = false;
    let max_len = crate::perf::MAX_USERNAME_LEN;
    outer.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(400.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.label(RichText::new("USERNAME").size(11.0).strong().color(COL_LIME));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Username").size(13.0).color(COL_MUTED));
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut game.settings.username)
                        .hint_text("RustCraft")
                        .desired_width(180.0)
                        .char_limit(max_len),
                );
                if resp.changed() {
                    let clamped = crate::perf::clamp_username(&game.settings.username);
                    if clamped != game.settings.username {
                        game.settings.username = clamped;
                    }
                    changed = true;
                }
                if resp.lost_focus() {
                    game.settings.username = crate::perf::sanitize_username(&game.settings.username);
                    changed = true;
                }
                let len = game.settings.username.chars().count();
                let counter_col = if len >= max_len { COL_AMBER } else { COL_DIM };
                ui.label(RichText::new(format!("{len} / {max_len}")).size(11.5).color(counter_col).monospace());
            });
            ui.label(
                RichText::new("Used on offline-mode servers and in singleplayer. Up to 16 characters; the field and settings.json are clamped to 16. Takes effect on the next connection.")
                    .size(11.5)
                    .color(COL_DIM),
            );
            if game.settings.username.trim().is_empty() {
                ui.label(RichText::new("Enter a username - offline connections need 1-16 characters.").size(11.5).color(COL_AMBER));
            }
            ui.add_space(8.0);
            ui.separator();
            ui.label(RichText::new("MICROSOFT ACCOUNT").size(11.0).strong().color(COL_LIME));
            ui.add_space(2.0);
            match state.account.clone() {
                Some(acc) => {
                    ui.horizontal(|ui| {
                        pill(ui, &format!("MICROSOFT: {}", acc.name.to_uppercase()), COL_LIME);
                        let fresh = if acc.is_fresh() { "session ready for online-mode servers" } else { "token expired - sign in again before joining online servers" };
                        ui.label(RichText::new(fresh).size(11.5).color(if acc.is_fresh() { COL_DIM } else { COL_AMBER }));
                    });
                    ui.label(
                        RichText::new("Online-mode servers use your Microsoft profile name. The username above stays set for offline servers and singleplayer. Sign out or switch accounts from the main menu Play panel.")
                            .size(11.5)
                            .color(COL_DIM),
                    );
                }
                None => {
                    ui.label(
                        RichText::new("Not signed in. Use \u{201c}Sign in with Microsoft\u{201d} in the main menu Play panel to play on online-mode servers.")
                            .size(12.0)
                            .color(COL_MUTED),
                    );
                    ui.label(RichText::new("Offline-mode servers and singleplayer need no account - they use the username above.").size(11.5).color(COL_DIM));
                }
            }
            ui.add_space(8.0);
            ui.separator();
            ui.label(RichText::new("ENVIRONMENT OVERRIDES").size(11.0).strong().color(COL_LIME));
            ui.label(RichText::new("Online-mode credentials can also be supplied with RUSTCRAFT_ACCESS_TOKEN + RUSTCRAFT_UUID.").size(11.5).color(COL_DIM));
        });
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(Vec2::new(390.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            Frame::NONE
                .fill(Color32::from_rgb(12, 14, 19))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(368.0);
                    ui.label(RichText::new("HOW THE USERNAME IS USED").size(11.0).strong().color(COL_LIME));
                    ui.add_space(2.0);
                    let rows = [
                        ("Singleplayer", "Shown in chat and the player list of local worlds."),
                        ("Offline-mode servers", "Sent as your player name when no Microsoft account is signed in."),
                        ("Online-mode servers", "Your Microsoft profile name is used instead (sign in from the main menu)."),
                        ("Player list & chat", "Other players see this name in the tab list and in chat messages."),
                        ("Length", "1-16 characters; the field, settings.json and connections all enforce the limit."),
                    ];
                    for (title, detail) in rows {
                        ui.label(RichText::new(title).size(12.5).strong().color(COL_TEXT));
                        ui.label(RichText::new(detail).size(11.5).color(COL_MUTED));
                        ui.add_space(3.0);
                    }
                });
        });
    });
    if changed {
        save_settings(data_dir, &game.settings);
    }
}

fn binding_row(
    ui: &mut egui::Ui,
    spec: &crate::keys::ActionSpec,
    state: &UiState,
    kb: &crate::keys::KeyBindings,
    start_capture: &mut Option<String>,
) {
    let capturing = state.binding_capture.as_deref() == Some(spec.id);
    ui.horizontal(|ui| {
        let (label_rect, _) = ui.allocate_exact_size(Vec2::new(220.0, 23.0), Sense::hover());
        ui.painter().text(
            label_rect.left_center(),
            Align2::LEFT_CENTER,
            spec.label,
            FontId::new(13.0, egui::FontFamily::Proportional),
            COL_TEXT,
        );
        if capturing {
            ui.label(RichText::new("Press a key...  (Esc cancels)").size(12.0).strong().color(COL_AMBER));
        } else {
            let label = crate::keys::display_key(kb.get(spec.id));
            let btn = egui::Button::new(RichText::new(format!("  {label}  ")).size(12.0).strong().color(COL_TEXT).monospace())
                .fill(COL_PANEL_2)
                .stroke(Stroke::new(1.0, COL_BORDER))
                .corner_radius(CornerRadius::same(7))
                .min_size(Vec2::new(96.0, 22.0));
            if ui
                .add(btn)
                .on_hover_text(format!("{}\nClick, then press the new key.", spec.blurb))
                .clicked()
            {
                *start_capture = Some(spec.id.to_string());
            }
        }
    });
}

fn draw_controls_tab(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let kb = game.settings.keybindings.clone();
    let mut start_capture: Option<String> = None;
    let mut reset = false;
    outer.horizontal_top(|ui| {
        // Left column: gameplay bindings.
        ui.allocate_ui_with_layout(Vec2::new(432.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("KEYBOARD BINDINGS").size(11.0).strong().color(COL_LIME));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Reset to defaults").clicked() {
                        reset = true;
                    }
                });
            });
            ui.label(
                RichText::new("Click a key button, then press the new key. Esc cancels. If the key is already in use, the two actions swap keys.")
                    .size(11.0)
                    .color(COL_DIM),
            );
            ui.add_space(2.0);
            for spec in crate::keys::ACTIONS.iter().filter(|s| !s.hotbar) {
                binding_row(ui, spec, state, &kb, &mut start_capture);
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Mouse buttons, Esc, Enter and Shift-click are fixed (see right).").size(11.0).color(COL_DIM));
        });
        ui.add_space(8.0);
        // Right column: hotbar slots + fixed controls.
        ui.allocate_ui_with_layout(Vec2::new(390.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            Frame::NONE
                .fill(Color32::from_rgb(12, 14, 19))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(368.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("HOTBAR SLOTS").size(11.0).strong().color(COL_LIME));
                    for spec in crate::keys::ACTIONS.iter().filter(|s| s.hotbar) {
                        binding_row(ui, spec, state, &kb, &mut start_capture);
                    }
                });
            ui.add_space(8.0);
            Frame::NONE
                .fill(Color32::from_rgb(12, 14, 19))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(368.0);
                    ui.label(RichText::new("FIXED CONTROLS").size(11.0).strong().color(COL_LIME));
                    let lines = [
                        "Left mouse - attack / break blocks (hold); pick up, place and swap items in inventories",
                        "Right mouse - place block, use item or interact; split stacks in inventories",
                        "Mouse wheel - select hotbar slot in game; scroll the server list in menus",
                        "Esc - pause / settings, close screens, cancel key capture",
                        "Enter - send chat or command; Shift-click - quick-move stacks",
                        "Double-tap jump - toggle creative flight; double-tap forward - sprint",
                    ];
                    for l in lines {
                        ui.label(RichText::new(l).size(11.5).color(COL_MUTED));
                    }
                });
        });
    });
    if let Some(id) = start_capture {
        state.binding_capture = Some(id);
    }
    if reset {
        game.settings.keybindings.reset_defaults();
        state.binding_capture = None;
        save_settings(data_dir, &game.settings);
    }
}

// ===========================================================================
// Modal helper
// ===========================================================================
fn modal_message(ctx: &egui::Context, title: &str, body: &str, button: &str, mut on_close: impl FnMut()) {
    egui::Area::new(egui::Id::new("modal_bg"))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let screen = ctx.content_rect();
            ui.painter().rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(4, 6, 10, 140));
        });
    egui::Area::new(egui::Id::new("modal_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().show(ui, |ui| {
                ui.set_width(440.0);
                ui.label(RichText::new(title).size(22.0).strong().color(COL_ORANGE));
                ui.add_space(2.0);
                let text: String = body.chars().take(700).collect();
                ui.add(egui::Label::new(RichText::new(text).size(14.0).color(COL_TEXT)).wrap());
                ui.add_space(8.0);
                if ui.add(egui::Button::new(RichText::new(button).strong().color(COL_BG)).fill(COL_ORANGE).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(140.0, 36.0))).clicked() {
                    on_close();
                }
            });
        });
}

// ===========================================================================
// About & updates
// ===========================================================================
fn draw_about_tab(outer: &mut egui::Ui, state: &mut UiState, game: &mut Game, data_dir: &PathBuf) {
    let mut save = false;
    outer.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(400.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            ui.label(RichText::new(format!("RUSTCRAFT {}", update::CURRENT_VERSION)).size(24.0).strong().color(COL_TEXT));
            ui.label(RichText::new("A native Rust client for Minecraft: Java Edition 1.21.1 (protocol 767).").size(12.5).color(COL_MUTED));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("GitHub repository").clicked() {
                    open_url(update::REPO_URL);
                }
                if ui.button("Releases").clicked() {
                    open_url(update::RELEASES_URL);
                }
            });
            ui.label(RichText::new(update::REPO_URL).size(11.5).color(COL_DIM));
            ui.add_space(6.0);
            ui.separator();
            ui.label(RichText::new("UPDATES").size(11.0).strong().color(COL_DIM));
            let changed = ui
                .checkbox(&mut game.settings.auto_update, RichText::new("Automatically check for updates on startup").color(COL_TEXT))
                .changed();
            if changed {
                save = true;
            }
            ui.label(
                RichText::new("Uses GitHub Releases as the update feed. Nothing is downloaded until you click Install.")
                    .size(11.5)
                    .color(COL_DIM),
            );
            ui.add_space(4.0);

            let status = state.updater.status.clone();
            Frame::NONE
                .fill(Color32::from_rgb(13, 15, 21))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match status {
                        UpdateStatus::Idle => {
                            ui.label(RichText::new("Not checked yet.").size(13.0).color(COL_MUTED));
                            if ui.button("Check for updates now").clicked() {
                                state.updater.check_async();
                            }
                        }
                        UpdateStatus::Checking => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(15.0).color(COL_ORANGE));
                                ui.label(RichText::new("Checking GitHub Releases for a newer version...").size(13.0).color(COL_TEXT));
                            });
                        }
                        UpdateStatus::UpToDate { version } => {
                            ui.label(RichText::new(format!("RustCraft v{version} is up to date.")).size(13.0).strong().color(COL_LIME));
                            if ui.button("Check again").clicked() {
                                state.updater.check_async();
                            }
                        }
                        UpdateStatus::Available(rel) => {
                            ui.label(
                                RichText::new(format!("RustCraft v{} is available (you have v{}).", rel.version, update::CURRENT_VERSION))
                                    .size(13.5)
                                    .strong()
                                    .color(COL_ORANGE),
                            );
                            if !rel.notes.is_empty() {
                                let preview: String = rel.notes.chars().take(420).collect();
                                ui.label(RichText::new(preview).size(11.5).color(COL_MUTED));
                            }
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                let btn = egui::Button::new(RichText::new("  Install update  ").strong().color(COL_BG))
                                    .fill(COL_ORANGE)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(7))
                                    .min_size(Vec2::new(140.0, 32.0));
                                if ui.add(btn).clicked() {
                                    state.updater.install_async(rel.clone());
                                    state.update_banner_hidden = false;
                                }
                                if ui.button("Release notes").clicked() {
                                    open_url(&rel.html_url);
                                }
                            });
                            ui.label(
                                RichText::new(format!(
                                    "Installer: {} ({:.1} MB) - silent per-user install, then RustCraft restarts.",
                                    rel.asset_name,
                                    rel.size as f64 / 1_048_576.0
                                ))
                                .size(11.0)
                                .color(COL_DIM),
                            );
                        }
                        UpdateStatus::Downloading { release, received, total } => {
                            let frac = if total > 0 { (received as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                            ui.label(RichText::new(format!("Downloading RustCraft v{}...", release.version)).size(13.0).color(COL_TEXT));
                            ui.add(egui::ProgressBar::new(frac).desired_width(340.0).desired_height(10.0));
                            ui.label(
                                RichText::new(format!(
                                    "{:.1} MB / {:.1} MB",
                                    received as f64 / 1_048_576.0,
                                    total as f64 / 1_048_576.0
                                ))
                                .size(11.5)
                                .color(COL_MUTED),
                            );
                        }
                        UpdateStatus::Ready { release, path } => {
                            ui.label(RichText::new(format!("RustCraft v{} downloaded (dry run).", release.version)).size(13.0).strong().color(COL_AMBER));
                            ui.label(RichText::new(path.display().to_string()).size(11.0).color(COL_MUTED));
                        }
                        UpdateStatus::Installing(rel) => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(15.0).color(COL_ORANGE));
                                ui.label(
                                    RichText::new(format!("Installing RustCraft v{} - the game will restart automatically...", rel.version))
                                        .size(13.0)
                                        .color(COL_TEXT),
                                );
                            });
                        }
                        UpdateStatus::Failed { message, release } => {
                            if let Some(rel) = release {
                                ui.label(RichText::new(format!("Update v{} failed: {message}", rel.version)).size(13.0).color(COL_DANGER));
                                ui.horizontal(|ui| {
                                    if ui.button("Retry install").clicked() {
                                        state.updater.install_async(rel.clone());
                                    }
                                    if ui.button("Check for updates").clicked() {
                                        state.updater.check_async();
                                    }
                                });
                            } else {
                                ui.label(RichText::new(format!("Update check failed: {message}")).size(13.0).color(COL_DANGER));
                                if ui.button("Try again").clicked() {
                                    state.updater.check_async();
                                }
                            }
                        }
                    }
                });
            ui.add_space(4.0);
            ui.label(
                RichText::new("Auto-updates download the installer from github.com/NASAModded/rustcraft Releases and run it silently in per-user mode (no admin prompt). Your settings, worlds and accounts stay untouched.")
                    .size(11.0)
                    .color(COL_DIM),
            );
        });
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(Vec2::new(390.0, 0.0), Layout::top_down(Align::LEFT), |ui| {
            Frame::NONE
                .fill(Color32::from_rgb(12, 14, 19))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .stroke(Stroke::new(1.0, COL_BORDER))
                .show(ui, |ui| {
                    ui.set_width(368.0);
                    ui.label(RichText::new("THIS BUILD").size(11.0).strong().color(COL_LIME));
                    let rows = [
                        ("Version", format!("v{} (GitHub Releases)", update::CURRENT_VERSION)),
                        ("Minecraft", "Java Edition 1.21.1 - protocol 767".to_string()),
                        (
                            "Lighting",
                            if game.settings.advanced_lighting { "Advanced Lighting enabled".to_string() } else { "Fast path (default)".to_string() },
                        ),
                        ("License", "MIT".to_string()),
                    ];
                    for (k, v) in rows {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{k:<12}")).size(12.0).color(COL_DIM).monospace());
                            ui.label(RichText::new(v).size(12.0).color(COL_TEXT).monospace());
                        });
                    }
                    ui.separator();
                    ui.label(RichText::new("FOLDERS").size(11.0).strong().color(COL_LIME));
                    ui.label(RichText::new("Data folder").size(11.0).color(COL_DIM));
                    ui.add(egui::Label::new(RichText::new(data_dir.display().to_string()).size(11.0).color(COL_MUTED).monospace()).wrap());
                    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
                    ui.label(RichText::new("Executable").size(11.0).color(COL_DIM));
                    ui.add(egui::Label::new(RichText::new(exe).size(11.0).color(COL_MUTED).monospace()).wrap());
                    ui.separator();
                    ui.label(RichText::new("COMMAND LINE").size(11.0).strong().color(COL_LIME));
                    for l in [
                        "--check-update    check for a newer release and exit",
                        "--no-update       skip the startup update check",
                        "--world <NAME>    open a singleplayer world",
                        "--download-assets fetch the 1.21.1 client jar from Mojang",
                        "--client-jar <P>  use a specific 1.21.1 client jar",
                    ] {
                        ui.label(RichText::new(l).size(11.5).color(COL_MUTED).monospace());
                    }
                });
        });
    });
    if save {
        save_settings(data_dir, &game.settings);
    }
}

// ===========================================================================
// Sign editor & book screens
// ===========================================================================
fn draw_sign_editor(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    if state.sign_edit.is_none() {
        return;
    }
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("sign_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(4, 6, 10, 150));
    let mut done = false;
    egui::Area::new(egui::Id::new("sign_editor"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(448.0);
                if let Some(ed) = state.sign_edit.as_mut() {
                    let SignEditState { lines, focus, focus_req, front, hanging, needs_focus, .. } = ed;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if *front { "EDIT SIGN  -  FRONT" } else { "EDIT SIGN  -  BACK" })
                                .size(13.0)
                                .strong()
                                .color(COL_ORANGE),
                        );
                        if *hanging {
                            ui.label(tiny_label("HANGING SIGN", COL_DIM));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("  Done  ").strong().color(COL_BG))
                                        .fill(COL_ORANGE)
                                        .corner_radius(CornerRadius::same(7))
                                        .stroke(Stroke::NONE),
                                )
                                .clicked()
                            {
                                done = true;
                            }
                        });
                    });
                    ui.label(RichText::new("Type up to four lines. Enter moves to the next line; Done or Esc saves.").size(11.5).color(COL_DIM));
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(Color32::from_rgb(62, 46, 32))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(14))
                        .stroke(Stroke::new(2.0, Color32::from_rgb(110, 82, 54)))
                        .show(ui, |ui| {
                            ui.set_width(420.0);
                            for i in 0..4 {
                                let hint = match i {
                                    0 => "Line 1",
                                    1 => "Line 2",
                                    2 => "Line 3",
                                    _ => "Line 4",
                                };
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut lines[i])
                                        .hint_text(RichText::new(hint).color(Color32::from_rgb(150, 126, 100)))
                                        .text_color(Color32::from_rgb(240, 230, 212))
                                        .desired_width(416.0)
                                        .font(FontId::new(17.0, egui::FontFamily::Monospace))
                                        .margin(Margin::symmetric(6, 4)),
                                );
                                if resp.changed() && lines[i].chars().count() > 384 {
                                    lines[i] = lines[i].chars().take(384).collect();
                                }
                                if *needs_focus && i == 0 {
                                    resp.request_focus();
                                    *needs_focus = false;
                                }
                                if *focus_req == i {
                                    resp.request_focus();
                                    *focus_req = usize::MAX;
                                }
                                let enter_here = ui.input(|k| k.key_pressed(egui::Key::Enter));
                                if resp.has_focus() {
                                    *focus = i;
                                }
                                // A single-line TextEdit surrenders focus on Enter, so move to the next
                                // line from whichever field just lost focus.
                                if enter_here && resp.lost_focus() && i < 3 {
                                    *focus = i + 1;
                                    *focus_req = i + 1;
                                }
                            }
                        });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "{} of 4 lines used  -  empty lines stay blank on the sign",
                            lines.iter().filter(|l| !l.is_empty()).count()
                        ))
                        .size(11.0)
                        .color(COL_DIM),
                    );
                }
            });
        });
    if done {
        state.close_sign_edit(game, true);
    }
}

enum BookUiAction {
    None,
    Prev,
    Next,
    AddPage,
    DeletePage,
    StartSign,
    CancelSign,
    Sign,
    Done,
}

fn draw_book_editor(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    if state.book_edit.is_none() {
        return;
    }
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("book_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(4, 6, 10, 150));
    let mut action = BookUiAction::None;
    egui::Area::new(egui::Id::new("book_editor"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(474.0);
                if let Some(ed) = state.book_edit.as_mut() {
                    let BookEditState { pages, page, title, signing, dirty, focus_req, .. } = ed;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if *signing { "SIGN BOOK" } else { "WRITE BOOK" }).size(13.0).strong().color(COL_ORANGE));
                        ui.label(tiny_label(&format!("PAGE {} / {}", *page + 1, pages.len()), COL_DIM));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if *signing {
                                if ui.button("Cancel").clicked() {
                                    action = BookUiAction::CancelSign;
                                }
                            } else if ui.button("Done").clicked() {
                                action = BookUiAction::Done;
                            }
                        });
                    });
                    if *signing {
                        ui.label(RichText::new("Give your book a title to sign it. Signed books can no longer be edited.").size(11.5).color(COL_DIM));
                        ui.add_space(2.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(title)
                                .hint_text("Book title")
                                .desired_width(430.0)
                                .char_limit(32),
                        );
                        if *focus_req == 99 {
                            resp.request_focus();
                            *focus_req = usize::MAX;
                        }
                        ui.add_space(4.0);
                        let can_sign = !title.trim().is_empty();
                        if ui
                            .add_enabled(
                                can_sign,
                                egui::Button::new(RichText::new("  Finalize and Sign  ").strong().color(COL_BG))
                                    .fill(COL_ORANGE)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            action = BookUiAction::Sign;
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new("Signed books keep their pages and title; the server replaces the writable book with a written book.").size(11.0).color(COL_DIM));
                    } else {
                        Frame::NONE
                            .fill(Color32::from_rgb(31, 35, 46))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .stroke(Stroke::new(1.0, COL_BORDER))
                            .show(ui, |ui| {
                                ui.set_width(430.0);
                                let resp = ui.add(
                                    egui::TextEdit::multiline(&mut pages[*page])
                                        .hint_text("Write on this page...")
                                        .desired_width(428.0)
                                        .desired_rows(13)
                                        .font(FontId::new(15.0, egui::FontFamily::Monospace)),
                                );
                                if resp.changed() {
                                    if pages[*page].chars().count() > 1024 {
                                        pages[*page] = pages[*page].chars().take(1024).collect();
                                    }
                                    *dirty = true;
                                }
                                if *focus_req == 100 {
                                    resp.request_focus();
                                    *focus_req = usize::MAX;
                                }
                            });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(*page > 0, egui::Button::new("<- Prev")).clicked() {
                                action = BookUiAction::Prev;
                            }
                            if ui.add_enabled(*page + 1 < pages.len(), egui::Button::new("Next ->")).clicked() {
                                action = BookUiAction::Next;
                            }
                            if ui.add_enabled(pages.len() < 100, egui::Button::new("+ New page")).clicked() {
                                action = BookUiAction::AddPage;
                            }
                            if ui.add_enabled(pages.len() > 1, egui::Button::new("Delete page")).clicked() {
                                action = BookUiAction::DeletePage;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if *page + 1 == pages.len()
                                    && ui
                                        .add(
                                            egui::Button::new(RichText::new("  Sign  ").strong().color(COL_BG))
                                                .fill(COL_ORANGE)
                                                .stroke(Stroke::NONE)
                                                .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                {
                                    action = BookUiAction::StartSign;
                                }
                            });
                        });
                        ui.label(
                            RichText::new(format!(
                                "{} / 1024 characters on this page  -  Sign on the last page seals the book; Esc saves unsigned",
                                pages[*page].chars().count()
                            ))
                            .size(11.0)
                            .color(COL_DIM),
                        );
                    }
                }
            });
        });
    match action {
        BookUiAction::None => {}
        BookUiAction::Prev => {
            if let Some(ed) = state.book_edit.as_mut() {
                if ed.page > 0 {
                    ed.page -= 1;
                    ed.focus_req = 100;
                }
            }
        }
        BookUiAction::Next => {
            if let Some(ed) = state.book_edit.as_mut() {
                if ed.page + 1 < ed.pages.len() {
                    ed.page += 1;
                    ed.focus_req = 100;
                }
            }
        }
        BookUiAction::AddPage => {
            if let Some(ed) = state.book_edit.as_mut() {
                if ed.pages.len() < 100 {
                    ed.pages.push(String::new());
                    ed.page = ed.pages.len() - 1;
                    ed.focus_req = 100;
                    ed.dirty = true;
                }
            }
        }
        BookUiAction::DeletePage => {
            if let Some(ed) = state.book_edit.as_mut() {
                if ed.pages.len() > 1 && ed.page < ed.pages.len() {
                    ed.pages.remove(ed.page);
                    if ed.page >= ed.pages.len() {
                        ed.page = ed.pages.len() - 1;
                    }
                    ed.focus_req = 100;
                    ed.dirty = true;
                }
            }
        }
        BookUiAction::StartSign => {
            if let Some(ed) = state.book_edit.as_mut() {
                ed.signing = true;
                ed.focus_req = 99;
            }
        }
        BookUiAction::CancelSign => {
            if let Some(ed) = state.book_edit.as_mut() {
                ed.signing = false;
                ed.focus_req = 100;
            }
        }
        BookUiAction::Sign => state.close_book_edit(game, true),
        BookUiAction::Done => state.close_book_edit(game, false),
    }
}

fn draw_book_viewer(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let _ = game;
    if state.book_view.is_none() {
        return;
    }
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("book_view_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(4, 6, 10, 150));
    let mut done = false;
    let mut nav = 0i32;
    egui::Area::new(egui::Id::new("book_viewer"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(474.0);
                if let Some(bv) = state.book_view.as_ref() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if bv.title.is_empty() { "WRITTEN BOOK" } else { bv.title.as_str() })
                                .size(15.0)
                                .strong()
                                .color(COL_ORANGE),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Done").clicked() {
                                done = true;
                            }
                        });
                    });
                    if !bv.author.is_empty() {
                        ui.label(RichText::new(format!("by {}", bv.author)).size(11.5).color(COL_DIM));
                    }
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(Color32::from_rgb(31, 35, 46))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(14))
                        .stroke(Stroke::new(1.0, COL_BORDER))
                        .show(ui, |ui| {
                            ui.set_width(430.0);
                            ui.set_min_height(240.0);
                            let page_text = bv.pages.get(bv.page).map(|s| s.as_str()).unwrap_or("");
                            ui.add(egui::Label::new(RichText::new(page_text).size(15.0).color(COL_TEXT).monospace()).wrap());
                        });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(bv.page > 0, egui::Button::new("<- Prev")).clicked() {
                            nav = -1;
                        }
                        ui.label(RichText::new(format!("Page {} / {}", bv.page + 1, bv.pages.len().max(1))).size(12.0).color(COL_MUTED));
                        if ui.add_enabled(bv.page + 1 < bv.pages.len(), egui::Button::new("Next ->")).clicked() {
                            nav = 1;
                        }
                    });
                    if bv.generation > 0 {
                        ui.label(RichText::new(format!("Copy of copy (generation {})", bv.generation)).size(10.5).color(COL_DIM));
                    }
                }
            });
        });
    if nav != 0 {
        if let Some(bv) = state.book_view.as_mut() {
            if nav < 0 && bv.page > 0 {
                bv.page -= 1;
            } else if nav > 0 && bv.page + 1 < bv.pages.len() {
                bv.page += 1;
            }
        }
    }
    if done {
        state.close_book_view();
    }
}
