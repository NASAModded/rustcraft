//! Special container screens for 1.21.1: anvil, beacon, brewing stand, furnace family,
//! crafter, enchanting table, grindstone, lectern, loom, merchant, smithing table,
//! cartography table, stonecutter, horse/mount inventory and the crafting table.
//! Every screen operates on the server-synchronized `Inventory` slots/properties and sends
//! the same container packets vanilla does (button clicks, trade selection, renames, ...).

use super::*;
use crate::game::CONTAINER_HORSE;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn empty_slot(ui: &mut egui::Ui, rect: Rect) {
    ui.painter().rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(24, 27, 36));
    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, Color32::from_rgb(74, 82, 98)), StrokeKind::Inside);
}

#[allow(clippy::too_many_arguments)]
fn cslot(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut UiState,
    game: &Game,
    base: Pos2,
    x: f32,
    y: f32,
    idx: usize,
    clicks: &mut Vec<(i16, i8, i32)>,
    hovered: &mut Option<(usize, Pos2)>,
) -> Rect {
    let rect = Rect::from_min_size(base + Vec2::new(x, y), Vec2::splat(SLOT_PX));
    if idx < game.inventory.slots.len() {
        paint_item_slot(ui, ctx, state, game, rect, idx, true, clicks, hovered);
    } else {
        empty_slot(ui, rect);
    }
    rect
}

fn label_at(ui: &egui::Ui, pos: Pos2, text: &str, color: Color32) {
    ui.painter().text(pos, Align2::LEFT_TOP, text, FontId::new(10.0, egui::FontFamily::Proportional), color);
}

fn title_or<'a>(title: &'a str, fallback: &'a str) -> &'a str {
    if title.trim().is_empty() {
        fallback
    } else {
        title
    }
}

fn close_chip(ui: &mut egui::Ui, rect: Rect, resp: &egui::Response) {
    ui.painter().rect_filled(rect, CornerRadius::same(6), if resp.hovered() { COL_PANEL_2 } else { Color32::TRANSPARENT });
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "Close [Esc]",
        FontId::new(12.0, egui::FontFamily::Proportional),
        if resp.hovered() { COL_ORANGE } else { COL_MUTED },
    );
}

fn paint_bar(ui: &egui::Ui, rect: Rect, frac: f32, color: Color32) {
    ui.painter().rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(16, 19, 27));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(rect.width() * f, rect.height()));
        ui.painter().rect_filled(fill, CornerRadius::same(3), color);
    }
    ui.painter().rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0, COL_BORDER), StrokeKind::Inside);
}

fn paint_vbar(ui: &egui::Ui, rect: Rect, frac: f32, color: Color32) {
    ui.painter().rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(16, 19, 27));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let h = rect.height() * f;
        let fill = Rect::from_min_size(Pos2::new(rect.min.x, rect.max.y - h), Vec2::new(rect.width(), h));
        ui.painter().rect_filled(fill, CornerRadius::same(3), color);
    }
    ui.painter().rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0, COL_BORDER), StrokeKind::Inside);
}

fn paint_arrow_progress(ui: &egui::Ui, from: Pos2, len: f32, frac: f32, color: Color32) {
    let end = from + Vec2::new(len, 0.0);
    ui.painter().line_segment([from, end], Stroke::new(4.0, Color32::from_rgb(44, 50, 64)));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        ui.painter().line_segment([from, from + Vec2::new(len * f, 0.0)], Stroke::new(4.0, color));
    }
    ui.painter().line_segment([end + Vec2::new(-7.0, -7.0), end], Stroke::new(2.5, color));
    ui.painter().line_segment([end + Vec2::new(-7.0, 7.0), end], Stroke::new(2.5, color));
}

#[allow(clippy::too_many_arguments)]
fn draw_player_grid(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut UiState,
    game: &Game,
    base: Pos2,
    x0: f32,
    y0: f32,
    player_start: usize,
    clicks: &mut Vec<(i16, i8, i32)>,
    hovered: &mut Option<(usize, Pos2)>,
) {
    for row in 0..3usize {
        for col in 0..9usize {
            cslot(ui, ctx, state, game, base, x0 + col as f32 * SLOT_STEP, y0 + row as f32 * SLOT_STEP, player_start + row * 9 + col, clicks, hovered);
        }
    }
    let hot_y = y0 + 3.0 * SLOT_STEP + 8.0;
    for col in 0..9usize {
        cslot(ui, ctx, state, game, base, x0 + col as f32 * SLOT_STEP, hot_y, player_start + 27 + col, clicks, hovered);
    }
}

struct SlotKeys {
    num: Option<i8>,
    drop_q: bool,
    drop_all: bool,
    swap_f: bool,
}

fn read_slot_keys(ctx: &egui::Context) -> SlotKeys {
    ctx.input(|i| {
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
        SlotKeys {
            num: map.iter().find(|(k, _)| i.key_pressed(*k)).map(|(_, n)| *n),
            drop_q: i.key_pressed(egui::Key::Q),
            drop_all: i.modifiers.ctrl || i.modifiers.command,
            swap_f: i.key_pressed(egui::Key::F),
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn finish_slots(
    ctx: &egui::Context,
    state: &mut UiState,
    game: &mut Game,
    clicks: &mut Vec<(i16, i8, i32)>,
    hovered: &Option<(usize, Pos2)>,
    player_start: usize,
    pre: &[(i32, bool)],
) {
    let _ = state;
    // Number-key swaps / Q drop / F offhand swap work while hovering a slot, unless a text
    // field currently has keyboard focus.
    if !ctx.egui_wants_keyboard_input() {
        let keys = read_slot_keys(ctx);
        if let Some((idx, _)) = hovered {
            if *idx >= player_start {
                if let Some(n) = keys.num {
                    clicks.push((*idx as i16, n, 2));
                }
            }
            let has_item = game.inventory.slots.get(*idx).map(|s| s.item.is_some()).unwrap_or(false);
            if keys.drop_q && has_item {
                clicks.push((*idx as i16, if keys.drop_all { 1 } else { 0 }, 4));
            }
            if keys.swap_f && game.inventory.slots.len() >= 36 && game.inventory.carried.is_empty() {
                clicks.push((*idx as i16, 40, 2));
            }
        }
    }
    for &(slot, enabled) in pre {
        game.send_slot_state_changed(slot, enabled);
    }
    for &(slot, button, mode) in clicks.iter() {
        game.click_slot(slot, button, mode);
    }
}

fn grid_x_for(w: f32) -> f32 {
    (w - (9.0 * SLOT_STEP - 4.0)) * 0.5
}

/// Adds a small item icon (used by trade rows / recipe tiles).
fn mini_icon(ui: &mut egui::Ui, ctx: &egui::Context, state: &mut UiState, game: &Game, center: Pos2, item_id: i32, size: f32) {
    let name = game.registry.item_name(item_id);
    if name.is_empty() || name == "air" {
        return;
    }
    if let Some(tex) = state.get_icon(ctx, &game.assets, &game.registry, name) {
        let r = Rect::from_center_size(center, Vec2::splat(size));
        ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
}

fn count_text(ui: &egui::Ui, pos: Pos2, count: i32) {
    if count > 1 {
        let txt = if count > 999 { "999+".to_string() } else { count.to_string() };
        ui.painter().text(pos + Vec2::new(1.0, 1.0), Align2::RIGHT_BOTTOM, &txt, FontId::new(11.0, egui::FontFamily::Monospace), Color32::from_black_alpha(200));
        ui.painter().text(pos, Align2::RIGHT_BOTTOM, &txt, FontId::new(11.0, egui::FontFamily::Monospace), Color32::WHITE);
    }
}

fn styled_button(ui: &mut egui::Ui, rect: Rect, label: &str, selected: bool, enabled: bool) -> bool {
    let (fill, text, stroke) = if !enabled {
        (Color32::from_rgb(20, 22, 30), COL_DIM, Stroke::new(1.0, COL_BORDER))
    } else if selected {
        (COL_ORANGE, COL_BG, Stroke::NONE)
    } else {
        (COL_PANEL_2, COL_TEXT, Stroke::new(1.0, COL_BORDER))
    };
    let btn = egui::Button::new(RichText::new(label).size(12.0).strong().color(text))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(7))
        .min_size(rect.size());
    let resp = ui.put(rect, btn);
    enabled && resp.clicked()
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

pub(super) fn dispatch(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let window = game.inventory.window_id;
    let ctype = game.inventory.container_type;
    if state.container_scratch.window != window || state.container_scratch.container_type != ctype {
        state.container_scratch = ContainerScratch::new(window, ctype);
    }
    match ctype {
        7 => crafter(ctx, state, game),
        8 => anvil(ctx, state, game),
        9 => beacon(ctx, state, game),
        10 | 14 | 22 => furnace(ctx, state, game),
        11 => brewing(ctx, state, game),
        12 => crafting_table(ctx, state, game),
        13 => enchanting(ctx, state, game),
        15 => grindstone(ctx, state, game),
        17 => lectern(ctx, state, game),
        18 => loom(ctx, state, game),
        19 => merchant(ctx, state, game),
        21 => smithing(ctx, state, game),
        23 => cartography(ctx, state, game),
        24 => stonecutter(ctx, state, game),
        CONTAINER_HORSE => horse(ctx, state, game),
        _ => generic(ctx, state, game),
    }
}

// ---------------------------------------------------------------------------
// Anvil
// ---------------------------------------------------------------------------

fn anvil(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut scratch = std::mem::take(&mut state.container_scratch);
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let mut rename_send: Option<String> = None;
    let w = 448.0;
    let h = 382.0;
    if !scratch.anvil_init {
        scratch.anvil_init = true;
        scratch.anvil_focus = true;
        let existing = game.inventory.slots.first().and_then(|s| s.custom_name()).unwrap_or("").to_string();
        scratch.anvil_text = existing.clone();
        scratch.anvil_last_sent = existing;
    }
    let title = title_or(&game.inventory.title, "Anvil").to_string();
    let input_name = game
        .inventory
        .slots
        .first()
        .and_then(|s| s.item)
        .map(|it| game.assets.item_display_name(&game.registry, game.registry.item_name(it.item_id)))
        .unwrap_or_default();
    let cost = game.inventory.prop(0) as i32;
    let creative = game.creative;
    let xp_level = game.xp_level;
    let xp_ok = creative || xp_level >= cost;
    let too_expensive = cost >= 40 && !creative;
    egui::Area::new(egui::Id::new("anvil_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(30.0, 16.0), "INPUT", COL_DIM);
                cslot(ui, ctx, state, game, base, 30.0, 34.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 78.0, 34.0, 1, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(138.0, 55.0), 34.0, 1.0, COL_DIM);
                cslot(ui, ctx, state, game, base, 186.0, 34.0, 2, &mut clicks, &mut hovered);
                label_at(ui, base + Vec2::new(30.0, 86.0), "RENAME ITEM", COL_DIM);
                let te_rect = Rect::from_min_size(base + Vec2::new(30.0, 100.0), Vec2::new(388.0, 28.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(te_rect).layout(Layout::left_to_right(Align::Center)));
                let hint = if input_name.is_empty() { "Item name".to_string() } else { input_name.clone() };
                let resp = child.add(egui::TextEdit::singleline(&mut scratch.anvil_text).hint_text(hint).char_limit(50).desired_width(386.0));
                if scratch.anvil_focus {
                    resp.request_focus();
                    scratch.anvil_focus = false;
                }
                if resp.changed() && scratch.anvil_text != scratch.anvil_last_sent {
                    scratch.anvil_last_sent = scratch.anvil_text.clone();
                    rename_send = Some(scratch.anvil_text.clone());
                }
                let (cost_text, cost_color) = if cost <= 0 {
                    ("No change yet".to_string(), COL_DIM)
                } else if too_expensive {
                    ("Too Expensive!".to_string(), COL_DANGER)
                } else {
                    (format!("Enchantment Cost: {cost}"), if xp_ok { COL_LIME } else { COL_DANGER })
                };
                ui.painter().text(base + Vec2::new(30.0, 134.0), Align2::LEFT_TOP, cost_text, FontId::new(12.0, egui::FontFamily::Proportional), cost_color);
                ui.painter().text(
                    base + Vec2::new(388.0, 134.0),
                    Align2::RIGHT_TOP,
                    format!("Your XP level: {xp_level}"),
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                ui.painter().text(
                    base + Vec2::new(30.0, 154.0),
                    Align2::LEFT_TOP,
                    "Combine tools/armor to repair or enchant, or rename any item. Take the result to apply.",
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 180.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 194.0, 3, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    state.container_scratch = scratch;
    if let Some(name) = rename_send {
        game.send_rename_item(&name);
    }
    finish_slots(ctx, state, game, &mut clicks, &hovered, 3, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Enchanting table
// ---------------------------------------------------------------------------

fn enchanting(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut buttons: Vec<i32> = Vec::new();
    let mut close = false;
    let w = 466.0;
    let h = 394.0;
    let title = title_or(&game.inventory.title, "Enchant").to_string();
    let has_item = game.inventory.slots.first().map(|s| !s.is_empty()).unwrap_or(false);
    let lapis_count = game.inventory.slots.get(1).map(|s| s.count()).unwrap_or(0);
    let xp_level = game.xp_level;
    let creative = game.creative;
    let powers: [i32; 3] = [game.inventory.prop(0) as i32, game.inventory.prop(1) as i32, game.inventory.prop(2) as i32];
    egui::Area::new(egui::Id::new("enchant_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(24.0, 20.0), "ITEM", COL_DIM);
                label_at(ui, base + Vec2::new(78.0, 20.0), "LAPIS", COL_DIM);
                cslot(ui, ctx, state, game, base, 24.0, 36.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 78.0, 36.0, 1, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(126.0, 57.0), 26.0, 1.0, COL_DIM);
                let roman = ["I", "II", "III"];
                for i in 0..3 {
                    let power = powers[i];
                    let can = power > 0 && has_item && (creative || (xp_level >= power && lapis_count >= (i as i32 + 1)));
                    let rect = Rect::from_min_size(base + Vec2::new(166.0, 26.0 + i as f32 * 46.0), Vec2::new(276.0, 38.0));
                    let (label, color) = if power <= 0 {
                        (format!("Enchantment {}  -  place an enchantable item", roman[i]), COL_DIM)
                    } else if can {
                        (format!("Enchantment {}   -   {} levels   ({} lapis)", roman[i], power, i + 1), COL_LIME)
                    } else {
                        (format!("Enchantment {}   -   needs {} levels + {} lapis", roman[i], power, i + 1), COL_DANGER)
                    };
                    let fill = if can { Color32::from_rgb(34, 40, 54) } else { Color32::from_rgb(20, 22, 30) };
                    let btn = egui::Button::new(RichText::new(label).size(12.5).strong().color(color))
                        .fill(fill)
                        .stroke(Stroke::new(1.0, if can { COL_ORANGE } else { COL_BORDER }))
                        .corner_radius(CornerRadius::same(8))
                        .min_size(rect.size());
                    let resp = ui.put(rect, btn);
                    if can && resp.clicked() {
                        buttons.push(i as i32);
                    }
                }
                ui.painter().text(
                    base + Vec2::new(24.0, 162.0),
                    Align2::LEFT_TOP,
                    format!("Your XP level: {xp_level}   -   Lapis in slot: {lapis_count}"),
                    FontId::new(12.0, egui::FontFamily::Proportional),
                    COL_MUTED,
                );
                let hint = if !has_item {
                    "Place a tool, weapon, armor piece or book in the left slot to see available enchantments."
                } else if powers.iter().all(|p| *p <= 0) {
                    "This item cannot be enchanted."
                } else {
                    "Pick an enchantment: it consumes lapis lazuli and experience levels."
                };
                ui.painter().text(base + Vec2::new(24.0, 180.0), Align2::LEFT_TOP, hint, FontId::new(11.0, egui::FontFamily::Proportional), COL_DIM);
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 202.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 216.0, 2, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    for b in buttons {
        game.click_button(b);
    }
    finish_slots(ctx, state, game, &mut clicks, &hovered, 2, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Brewing stand
// ---------------------------------------------------------------------------

fn brewing(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 436.0;
    let h = 350.0;
    let title = title_or(&game.inventory.title, "Brewing Stand").to_string();
    let brew_time = game.inventory.prop(0) as f32;
    let fuel = game.inventory.prop(1) as f32;
    let brew_progress = if brew_time > 0.0 { (1.0 - brew_time / 400.0).clamp(0.0, 1.0) } else { 0.0 };
    let fuel_frac = (fuel / 20.0).clamp(0.0, 1.0);
    egui::Area::new(egui::Id::new("brewing_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(72.0, 12.0), "INGREDIENT", COL_DIM);
                label_at(ui, base + Vec2::new(16.0, 12.0), "FUEL", COL_DIM);
                cslot(ui, ctx, state, game, base, 76.0, 26.0, 3, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 22.0, 26.0, 4, &mut clicks, &mut hovered);
                paint_vbar(ui, Rect::from_min_size(base + Vec2::new(66.0, 28.0), Vec2::new(6.0, 36.0)), fuel_frac, COL_AMBER);
                label_at(ui, base + Vec2::new(24.0, 76.0), "POTIONS", COL_DIM);
                cslot(ui, ctx, state, game, base, 24.0, 92.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 76.0, 92.0, 1, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 128.0, 92.0, 2, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(186.0, 113.0), 62.0, brew_progress, COL_AMBER);
                let status = if brew_time > 0.0 {
                    format!("Brewing... {:.0}%", brew_progress * 100.0)
                } else if fuel > 0.0 {
                    "Ready to brew".to_string()
                } else {
                    "Add blaze powder fuel".to_string()
                };
                ui.painter().text(base + Vec2::new(186.0, 80.0), Align2::LEFT_TOP, status, FontId::new(11.5, egui::FontFamily::Proportional), if brew_time > 0.0 { COL_AMBER } else { COL_DIM });
                ui.painter().text(
                    base + Vec2::new(186.0, 128.0),
                    Align2::LEFT_TOP,
                    "Water bottles + ingredient -> potions\nGunpowder -> splash, dragon breath -> lingering",
                    FontId::new(10.5, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 158.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 172.0, 5, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, 5, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Furnace / blast furnace / smoker
// ---------------------------------------------------------------------------

fn furnace(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 430.0;
    let h = 338.0;
    let title = title_or(&game.inventory.title, "Furnace").to_string();
    let lit = game.inventory.prop(0) as f32;
    let lit_duration = (game.inventory.prop(1) as f32).max(1.0);
    let flame_frac = if game.inventory.prop(0) > 0 { (lit / lit_duration).clamp(0.0, 1.0) } else { 0.0 };
    let cook = game.inventory.prop(2) as f32;
    let cook_total = game.inventory.prop(3) as f32;
    let cook_frac = if cook_total > 0.0 { (cook / cook_total).clamp(0.0, 1.0) } else { 0.0 };
    egui::Area::new(egui::Id::new("furnace_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(48.0, 12.0), "SMELT", COL_DIM);
                label_at(ui, base + Vec2::new(168.0, 12.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 48.0, 26.0, 0, &mut clicks, &mut hovered);
                paint_vbar(ui, Rect::from_min_size(base + Vec2::new(24.0, 44.0), Vec2::new(10.0, 58.0)), flame_frac, COL_ORANGE);
                label_at(ui, base + Vec2::new(48.0, 96.0), "FUEL", COL_DIM);
                cslot(ui, ctx, state, game, base, 48.0, 110.0, 1, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(110.0, 76.0), 46.0, cook_frac, COL_AMBER);
                cslot(ui, ctx, state, game, base, 168.0, 56.0, 2, &mut clicks, &mut hovered);
                let status = if cook_total > 0.0 && cook > 0.0 {
                    format!("Smelting {:.0}%  ({} / {} ticks)", cook_frac * 100.0, cook as i32, cook_total as i32)
                } else if flame_frac > 0.0 {
                    "Burning fuel...".to_string()
                } else {
                    "Place a smeltable item and fuel to begin.".to_string()
                };
                ui.painter().text(base + Vec2::new(230.0, 56.0), Align2::LEFT_TOP, status, FontId::new(12.0, egui::FontFamily::Proportional), COL_MUTED);
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 142.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 156.0, 3, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, 3, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Crafter
// ---------------------------------------------------------------------------

fn crafter(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 470.0;
    let h = 382.0;
    let title = title_or(&game.inventory.title, "Crafter").to_string();
    let triggered = game.inventory.prop(9) == 1;
    egui::Area::new(egui::Id::new("crafter_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(24.0, 16.0), "CRAFTING GRID", COL_DIM);
                for idx in 0..9usize {
                    let col = idx % 3;
                    let row = idx / 3;
                    let rect = cslot(ui, ctx, state, game, base, 24.0 + col as f32 * SLOT_STEP, 32.0 + row as f32 * SLOT_STEP, idx, &mut clicks, &mut hovered);
                    if game.inventory.prop(idx) == 1 {
                        ui.painter().rect_filled(rect.shrink(1.0), CornerRadius::same(6), Color32::from_rgba_unmultiplied(10, 12, 18, 135));
                        let c = rect.center();
                        ui.painter().line_segment([c + Vec2::new(-11.0, -11.0), c + Vec2::new(11.0, 11.0)], Stroke::new(2.5, COL_DANGER));
                        ui.painter().line_segment([c + Vec2::new(-11.0, 11.0), c + Vec2::new(11.0, -11.0)], Stroke::new(2.5, COL_DANGER));
                    }
                }
                paint_arrow_progress(ui, base + Vec2::new(168.0, 78.0), 34.0, 1.0, COL_DIM);
                label_at(ui, base + Vec2::new(218.0, 18.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 214.0, 32.0, 45, &mut clicks, &mut hovered);
                let (ind, ind_col) = if triggered { ("POWERED - CRAFTING TRIGGERED", COL_LIME) } else { ("IDLE - waiting for redstone", COL_DIM) };
                ui.painter().text(base + Vec2::new(276.0, 34.0), Align2::LEFT_TOP, ind, FontId::new(12.0, egui::FontFamily::Proportional), ind_col);
                ui.painter().text(
                    base + Vec2::new(276.0, 52.0),
                    Align2::LEFT_TOP,
                    "A redstone signal makes the\ncrafter spit out the result.",
                    FontId::new(10.5, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                ui.painter().text(
                    base + Vec2::new(24.0, 170.0),
                    Align2::LEFT_TOP,
                    "Slots marked with an X are disabled.\nClick an empty slot with an empty hand to enable or disable it.",
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 202.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 216.0, 9, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    // Crafter slot toggling (vanilla CrafterScreen.onMouseClick): empty input slots toggle their
    // disabled state via container_slot_state_changed, then the normal click is sent as well.
    let mut pre: Vec<(i32, bool)> = Vec::new();
    for &(slot, button, mode) in clicks.iter() {
        if (0..9).contains(&slot) {
            let empty = game.inventory.slots.get(slot as usize).map(|s| s.is_empty()).unwrap_or(false);
            if empty {
                let disabled = game.inventory.prop(slot as usize) == 1;
                match mode {
                    0 => {
                        if disabled {
                            pre.push((slot as i32, true));
                        } else if game.inventory.carried.is_empty() {
                            pre.push((slot as i32, false));
                        }
                    }
                    2 => {
                        let hotbar_idx = 36 + (button.clamp(0, 8) as usize);
                        let has = game.inventory.player_slots.get(hotbar_idx).map(|s| !s.is_empty()).unwrap_or(false);
                        if disabled && has {
                            pre.push((slot as i32, true));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    for &(slot, enabled) in &pre {
        log::debug!("crafter toggle slot {slot} enabled={enabled}");
    }
    finish_slots(ctx, state, game, &mut clicks, &hovered, 9, &pre);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Grindstone / cartography / smithing
// ---------------------------------------------------------------------------

fn grindstone(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 420.0;
    let h = 352.0;
    let title = title_or(&game.inventory.title, "Grindstone").to_string();
    egui::Area::new(egui::Id::new("grindstone_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(40.0, 14.0), "ITEMS", COL_DIM);
                cslot(ui, ctx, state, game, base, 40.0, 28.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 40.0, 78.0, 1, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(98.0, 74.0), 42.0, 1.0, COL_DIM);
                label_at(ui, base + Vec2::new(164.0, 32.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 164.0, 50.0, 2, &mut clicks, &mut hovered);
                ui.painter().text(
                    base + Vec2::new(226.0, 50.0),
                    Align2::LEFT_TOP,
                    "Combine two tools/armor to\nrepair them, or remove\nenchantments for XP.",
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 144.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 158.0, 3, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, 3, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

fn cartography(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 420.0;
    let h = 356.0;
    let title = title_or(&game.inventory.title, "Cartography Table").to_string();
    egui::Area::new(egui::Id::new("cartography_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(36.0, 14.0), "MAP", COL_DIM);
                cslot(ui, ctx, state, game, base, 36.0, 28.0, 0, &mut clicks, &mut hovered);
                label_at(ui, base + Vec2::new(36.0, 76.0), "MATERIAL", COL_DIM);
                cslot(ui, ctx, state, game, base, 36.0, 90.0, 1, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(102.0, 86.0), 44.0, 1.0, COL_DIM);
                label_at(ui, base + Vec2::new(170.0, 30.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 170.0, 46.0, 2, &mut clicks, &mut hovered);
                ui.painter().text(
                    base + Vec2::new(230.0, 46.0),
                    Align2::LEFT_TOP,
                    "Paper: zoom out the map\nGlass pane: lock the map\nEmpty map: duplicate the map",
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 146.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 160.0, 3, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, 3, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

fn smithing(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 436.0;
    let h = 332.0;
    let title = title_or(&game.inventory.title, "Smithing Table").to_string();
    egui::Area::new(egui::Id::new("smithing_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(12.0, 14.0), "TEMPLATE", COL_DIM);
                label_at(ui, base + Vec2::new(82.0, 14.0), "BASE", COL_DIM);
                label_at(ui, base + Vec2::new(122.0, 14.0), "ADDITION", COL_DIM);
                label_at(ui, base + Vec2::new(216.0, 14.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 24.0, 30.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 78.0, 30.0, 1, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 132.0, 30.0, 2, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(180.0, 51.0), 26.0, 1.0, COL_DIM);
                cslot(ui, ctx, state, game, base, 218.0, 30.0, 3, &mut clicks, &mut hovered);
                ui.painter().text(
                    base + Vec2::new(274.0, 30.0),
                    Align2::LEFT_TOP,
                    "Upgrade diamond gear to\nnetherite, or apply armor\ntrims with a template\nand the right ingot/gem.",
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 104.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 118.0, 4, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, 4, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Stonecutter
// ---------------------------------------------------------------------------

fn stonecutter(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut scratch = std::mem::take(&mut state.container_scratch);
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut buttons: Vec<i32> = Vec::new();
    let mut close = false;
    let w = 446.0;
    let title = title_or(&game.inventory.title, "Stonecutter").to_string();
    let input_item = game.inventory.slots.first().and_then(|s| s.item).map(|it| it.item_id).unwrap_or(-1);
    if scratch.stonecutter_input_item != input_item {
        scratch.stonecutter_input_item = input_item;
        scratch.stonecutter_page = 0;
    }
    let avail = crate::recipes::available_stonecutting(&game.stonecutter_recipes, &game.registry, if input_item >= 0 { Some(input_item) } else { None });
    let per_page = 16usize;
    let pages = avail.len().div_ceil(per_page).max(1);
    let h = if pages > 1 { 378.0 } else { 356.0 };
    if scratch.stonecutter_page >= pages {
        scratch.stonecutter_page = pages - 1;
    }
    let selected = game.inventory.prop(0) as i32;
    let page = scratch.stonecutter_page;
    egui::Area::new(egui::Id::new("stonecutter_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(22.0, 14.0), "INPUT", COL_DIM);
                cslot(ui, ctx, state, game, base, 20.0, 28.0, 0, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(70.0, 49.0), 36.0, 1.0, COL_DIM);
                label_at(ui, base + Vec2::new(166.0, 14.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 164.0, 28.0, 1, &mut clicks, &mut hovered);
                ui.painter().text(
                    base + Vec2::new(218.0, 30.0),
                    Align2::LEFT_TOP,
                    if avail.is_empty() { "Select a stone block on the left." } else { "Pick a cut from the list below." },
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                // Recipe grid: 8 columns x 2 rows per page
                let start = page * per_page;
                let tx0 = 22.0;
                let ty0 = 84.0;
                let tile = 40.0;
                let step = 44.0;
                ui.painter().text(base + Vec2::new(tx0, ty0 - 16.0), Align2::LEFT_TOP, format!("RECIPES ({})", avail.len()), FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                for (n, &rec_idx) in avail.iter().enumerate().skip(start).take(per_page) {
                    let cell = n - start;
                    let rect = Rect::from_min_size(base + Vec2::new(tx0 + (cell % 8) as f32 * step, ty0 + (cell / 8) as f32 * step), Vec2::splat(tile));
                    let resp = ui.interact(rect, ui.id().with(("stone_rec", n)), Sense::click());
                    // Button ids index the server's filtered + sorted recipe list, i.e. `n`.
                    let is_sel = n as i32 == selected;
                    let fill = if is_sel { Color32::from_rgb(64, 46, 34) } else if resp.hovered() { Color32::from_rgb(44, 44, 54) } else { Color32::from_rgb(24, 27, 36) };
                    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(if is_sel { 2.0 } else { 1.0 }, if is_sel { COL_ORANGE } else if resp.hovered() { COL_ORANGE } else { Color32::from_rgb(74, 82, 98) }), StrokeKind::Inside);
                    let res = &game.stonecutter_recipes[rec_idx].result;
                    if let Some(it) = res.item {
                        mini_icon(ui, ctx, state, game, rect.center(), it.item_id, 30.0);
                        count_text(ui, rect.right_bottom() + Vec2::new(-3.0, -2.0), it.count);
                    }
                    if resp.clicked() {
                        buttons.push(n as i32);
                    }
                    if let Some(it) = res.item {
                        let name = game.assets.item_display_name(&game.registry, game.registry.item_name(it.item_id));
                        resp.on_hover_text(name);
                    }
                }
                if avail.is_empty() && input_item >= 0 {
                    ui.painter().text(base + Vec2::new(tx0 + 4.0, ty0 + 8.0), Align2::LEFT_TOP, "This item has no stonecutting recipes.", FontId::new(12.0, egui::FontFamily::Proportional), COL_MUTED);
                }
                // Paging
                if pages > 1 {
                    let py = ty0 + 2.0 * step + 2.0;
                    if page > 0 && ui.put(Rect::from_min_size(base + Vec2::new(tx0, py), Vec2::new(84.0, 24.0)), egui::Button::new("<- Prev")).clicked() {
                        scratch.stonecutter_page = page - 1;
                    }
                    ui.painter().text(base + Vec2::new(tx0 + 96.0, py + 6.0), Align2::LEFT_TOP, format!("Page {} / {}", page + 1, pages), FontId::new(11.0, egui::FontFamily::Proportional), COL_MUTED);
                    if page + 1 < pages && ui.put(Rect::from_min_size(base + Vec2::new(tx0 + 196.0, py), Vec2::new(84.0, 24.0)), egui::Button::new("Next ->")).clicked() {
                        scratch.stonecutter_page = page + 1;
                    }
                }
                let gx = grid_x_for(w);
                let inv_label_y = if pages > 1 { 208.0 } else { 186.0 };
                label_at(ui, base + Vec2::new(gx, inv_label_y), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, inv_label_y + 14.0, 2, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    state.container_scratch = scratch;
    for b in buttons {
        game.click_button(b);
    }
    finish_slots(ctx, state, game, &mut clicks, &hovered, 2, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Loom
// ---------------------------------------------------------------------------

fn jar_tag_values(assets: &crate::world::assets::Assets, path: &str) -> Vec<String> {
    let Some(bytes) = assets.read_jar_file(path) else { return Vec::new() };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    v.get("values")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim_start_matches('#').trim_start_matches("minecraft:").to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn pretty_id(id: &str) -> String {
    id.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn loom_patterns(game: &Game) -> Vec<String> {
    let pattern_slot = game.inventory.slots.get(2);
    let empty = pattern_slot.map(|s| s.is_empty()).unwrap_or(true);
    if empty {
        return jar_tag_values(&game.assets, "data/minecraft/tags/banner_pattern/no_item_required.json");
    }
    let name = pattern_slot.and_then(|s| s.item).map(|it| game.registry.item_name(it.item_id).to_string()).unwrap_or_default();
    if let Some(key) = name.strip_suffix("_banner_pattern") {
        jar_tag_values(&game.assets, &format!("data/minecraft/tags/banner_pattern/pattern_item/{key}.json"))
    } else {
        Vec::new()
    }
}

fn loom(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut scratch = std::mem::take(&mut state.container_scratch);
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut buttons: Vec<i32> = Vec::new();
    let mut page_delta: i32 = 0;
    let mut close = false;
    let w = 560.0;
    let h = 412.0;
    let title = title_or(&game.inventory.title, "Loom").to_string();
    let patterns = loom_patterns(game);
    let per_page = 10usize;
    let pages = patterns.len().div_ceil(per_page).max(1);
    if scratch.loom_page >= pages {
        scratch.loom_page = pages - 1;
    }
    let page = scratch.loom_page;
    let selected = game.inventory.prop(0) as i32;
    let banner_ok = game.inventory.slots.first().map(|s| !s.is_empty()).unwrap_or(false);
    let dye_ok = game.inventory.slots.get(1).map(|s| !s.is_empty()).unwrap_or(false);
    let layers = game.inventory.slots.first().and_then(|s| s.extras.banner_layers).unwrap_or(0);
    let can_pick = banner_ok && dye_ok && layers < 6 && !patterns.is_empty();
    egui::Area::new(egui::Id::new("loom_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(20.0, 14.0), "BANNER", COL_DIM);
                label_at(ui, base + Vec2::new(66.0, 14.0), "DYE", COL_DIM);
                cslot(ui, ctx, state, game, base, 20.0, 28.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 66.0, 28.0, 1, &mut clicks, &mut hovered);
                label_at(ui, base + Vec2::new(24.0, 78.0), "PATTERN", COL_DIM);
                cslot(ui, ctx, state, game, base, 43.0, 92.0, 2, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(98.0, 113.0), 34.0, 1.0, COL_DIM);
                label_at(ui, base + Vec2::new(144.0, 14.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, 142.0, 40.0, 3, &mut clicks, &mut hovered);
                let info = if !banner_ok {
                    "Place a banner in the top-left slot."
                } else if !dye_ok {
                    "Add a dye to colour the pattern."
                } else if layers >= 6 {
                    "This banner already has 6 pattern layers."
                } else if patterns.is_empty() {
                    "That item is not a banner pattern."
                } else {
                    "Pick a pattern, then take the result."
                };
                ui.painter().text(base + Vec2::new(20.0, 148.0), Align2::LEFT_TOP, info, FontId::new(11.0, egui::FontFamily::Proportional), if can_pick { COL_DIM } else { COL_AMBER });
                if layers > 0 {
                    ui.painter().text(base + Vec2::new(20.0, 164.0), Align2::LEFT_TOP, format!("Banner layers: {layers}/6"), FontId::new(10.5, egui::FontFamily::Proportional), COL_DIM);
                }
                // Pattern list (2 columns x 5 rows per page)
                let lx0 = 208.0;
                let ly0 = 26.0;
                if !patterns.is_empty() {
                    ui.painter().text(base + Vec2::new(lx0, 8.0), Align2::LEFT_TOP, format!("BANNER PATTERNS ({})", patterns.len()), FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                }
                for (n, pat) in patterns.iter().enumerate().skip(page * per_page).take(per_page) {
                    let cell = n - page * per_page;
                    let col = cell % 2;
                    let row = cell / 2;
                    let rect = Rect::from_min_size(base + Vec2::new(lx0 + col as f32 * 150.0, ly0 + row as f32 * 28.0), Vec2::new(144.0, 24.0));
                    let is_sel = n as i32 == selected;
                    if styled_button(ui, rect, &pretty_id(pat), is_sel, can_pick) {
                        buttons.push(n as i32);
                    }
                }
                if pages > 1 {
                    let bx = base + Vec2::new(lx0, ly0 + 5.0 * 28.0 + 2.0);
                    if ui.put(Rect::from_min_size(bx, Vec2::new(84.0, 24.0)), egui::Button::new("<- Prev")).clicked() {
                        page_delta = -1;
                    }
                    ui.painter().text(bx + Vec2::new(96.0, 5.0), Align2::LEFT_TOP, format!("{}/{}", page + 1, pages), FontId::new(11.0, egui::FontFamily::Proportional), COL_DIM);
                    if ui.put(Rect::from_min_size(bx + Vec2::new(138.0, 0.0), Vec2::new(84.0, 24.0)), egui::Button::new("Next ->")).clicked() {
                        page_delta = 1;
                    }
                }
                let gx = (w - (9.0 * SLOT_STEP - 4.0)) * 0.5;
                label_at(ui, base + Vec2::new(gx, 214.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 228.0, 4, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    if page_delta != 0 {
        scratch.loom_page = ((page as i32) + page_delta).clamp(0, pages as i32 - 1) as usize;
    }
    state.container_scratch = scratch;
    for b in buttons {
        game.click_button(b);
    }
    finish_slots(ctx, state, game, &mut clicks, &hovered, 4, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Merchant (villager trading)
// ---------------------------------------------------------------------------

const VILLAGER_LEVEL_NAMES: [&str; 5] = ["Novice", "Apprentice", "Journeyman", "Expert", "Master"];
const VILLAGER_LEVEL_XP: [i32; 5] = [0, 10, 70, 150, 250];

fn merchant(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut scratch = std::mem::take(&mut state.container_scratch);
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut trades: Vec<i32> = Vec::new();
    let mut close = false;
    let w = 560.0;
    let h = 462.0;
    let title = title_or(&game.inventory.title, "Villager").to_string();
    let merchant = game.inventory.merchant.clone().unwrap_or_default();
    let offers: Vec<TradeOffer> = merchant.offers.clone();
    let per_page = 7usize;
    let pages = offers.len().div_ceil(per_page).max(1);
    if scratch.merchant_page >= pages {
        scratch.merchant_page = pages - 1;
    }
    if let Some(sel) = scratch.merchant_selected {
        if sel >= offers.len() {
            scratch.merchant_selected = None;
        }
    }
    let page = scratch.merchant_page;
    let selected = scratch.merchant_selected;
    egui::Area::new(egui::Id::new("merchant_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                // Offers list
                ui.painter().text(base + Vec2::new(12.0, 16.0), Align2::LEFT_TOP, format!("TRADES ({})", offers.len()), FontId::new(10.0, egui::FontFamily::Proportional), COL_DIM);
                if offers.is_empty() {
                    ui.painter().text(base + Vec2::new(12.0, 44.0), Align2::LEFT_TOP, "Waiting for trades...", FontId::new(12.0, egui::FontFamily::Proportional), COL_MUTED);
                }
                for (row, offer_idx) in (page * per_page..offers.len().min((page + 1) * per_page)).enumerate() {
                    let offer = &offers[offer_idx];
                    let rect = Rect::from_min_size(base + Vec2::new(12.0, 30.0 + row as f32 * 32.0), Vec2::new(268.0, 30.0));
                    let resp = ui.interact(rect, ui.id().with(("trade_row", offer_idx)), Sense::click());
                    let is_sel = selected == Some(offer_idx);
                    let sold_out = offer.sold_out();
                    let fill = if is_sel {
                        Color32::from_rgb(58, 44, 34)
                    } else if resp.hovered() {
                        Color32::from_rgb(40, 44, 56)
                    } else {
                        Color32::from_rgb(21, 24, 32)
                    };
                    ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
                    ui.painter().rect_stroke(rect, CornerRadius::same(7), Stroke::new(if is_sel { 1.6 } else { 1.0 }, if is_sel { COL_ORANGE } else if resp.hovered() { COL_ORANGE } else { COL_BORDER }), StrokeKind::Inside);
                    let cy = rect.center().y;
                    // first cost
                    let first_count = offer.adjusted_first();
                    mini_icon(ui, ctx, state, game, Pos2::new(rect.left() + 18.0, cy), offer.first.item_id, 22.0);
                    count_text(ui, Pos2::new(rect.left() + 37.0, cy + 11.0), first_count.max(1) + if first_count > 1 { 0 } else { 0 });
                    let mut x = rect.left() + 42.0;
                    if first_count <= 1 {
                        // count_text only draws >1; draw explicit "1" dimly for clarity? vanilla omits 1.
                    }
                    if let Some(second) = &offer.second {
                        x += 2.0;
                        ui.painter().text(Pos2::new(x, cy), Align2::LEFT_CENTER, "+", FontId::new(12.0, egui::FontFamily::Proportional), COL_MUTED);
                        x += 12.0;
                        let sc = offer.adjusted_second().unwrap_or(second.count);
                        mini_icon(ui, ctx, state, game, Pos2::new(x + 10.0, cy), second.item_id, 22.0);
                        if sc > 1 {
                            count_text(ui, Pos2::new(x + 29.0, cy + 11.0), sc);
                        }
                        x += 26.0;
                    }
                    ui.painter().text(Pos2::new(rect.left() + 142.0, cy), Align2::CENTER_CENTER, "->", FontId::new(13.0, egui::FontFamily::Proportional), COL_DIM);
                    if let Some(it) = offer.result.item {
                        mini_icon(ui, ctx, state, game, Pos2::new(rect.left() + 164.0, cy), it.item_id, 22.0);
                        count_text(ui, Pos2::new(rect.left() + 184.0, cy + 11.0), it.count);
                    }
                    if sold_out {
                        ui.painter().rect_filled(rect, CornerRadius::same(7), Color32::from_rgba_unmultiplied(8, 10, 14, 130));
                        ui.painter().text(Pos2::new(rect.right() - 8.0, cy), Align2::RIGHT_CENTER, "OUT OF STOCK", FontId::new(9.5, egui::FontFamily::Proportional), COL_DANGER);
                    } else {
                        ui.painter().text(
                            Pos2::new(rect.right() - 8.0, cy),
                            Align2::RIGHT_CENTER,
                            format!("{}/{}", offer.uses, offer.max_uses),
                            FontId::new(9.5, egui::FontFamily::Monospace),
                            COL_DIM,
                        );
                    }
                    if resp.clicked() {
                        trades.push(offer_idx as i32);
                    }
                    if let Some(it) = offer.result.item {
                        let name = game.assets.item_display_name(&game.registry, game.registry.item_name(it.item_id));
                        resp.on_hover_text(if sold_out { format!("{name}\n(out of stock)") } else { name });
                    }
                }
                if pages > 1 {
                    let by = 30.0 + 7.0 * 32.0 + 2.0;
                    if ui.put(Rect::from_min_size(base + Vec2::new(12.0, by), Vec2::new(84.0, 24.0)), egui::Button::new("<- Prev")).clicked() && page > 0 {
                        scratch.merchant_page -= 1;
                    }
                    ui.painter().text(base + Vec2::new(102.0, by + 5.0), Align2::LEFT_TOP, format!("{} / {}", page + 1, pages), FontId::new(11.0, egui::FontFamily::Proportional), COL_DIM);
                    if ui.put(Rect::from_min_size(base + Vec2::new(150.0, by), Vec2::new(84.0, 24.0)), egui::Button::new("Next ->")).clicked() && page + 1 < pages {
                        scratch.merchant_page += 1;
                    }
                }
                // Trade inputs / result on the right
                label_at(ui, base + Vec2::new(310.0, 16.0), "YOUR OFFER", COL_DIM);
                cslot(ui, ctx, state, game, base, 308.0, 34.0, 0, &mut clicks, &mut hovered);
                cslot(ui, ctx, state, game, base, 354.0, 34.0, 1, &mut clicks, &mut hovered);
                paint_arrow_progress(ui, base + Vec2::new(402.0, 55.0), 34.0, 1.0, COL_DIM);
                cslot(ui, ctx, state, game, base, 444.0, 34.0, 2, &mut clicks, &mut hovered);
                let level = merchant.level_progress.clamp(0, 5);
                let level_name = if level >= 1 { VILLAGER_LEVEL_NAMES[(level - 1) as usize] } else { "?" };
                let heading = if level >= 1 && merchant.leveled {
                    format!("{} Villager - Level {}", level_name, level)
                } else {
                    "Villager".to_string()
                };
                ui.painter().text(base + Vec2::new(308.0, 92.0), Align2::LEFT_TOP, heading, FontId::new(13.0, egui::FontFamily::Proportional), COL_TEXT);
                let bar = Rect::from_min_size(base + Vec2::new(308.0, 114.0), Vec2::new(186.0, 8.0));
                let frac = if (1..5).contains(&level) {
                    let lo = VILLAGER_LEVEL_XP[(level - 1) as usize];
                    let hi = VILLAGER_LEVEL_XP[level as usize];
                    ((merchant.experience - lo) as f32 / (hi - lo).max(1) as f32).clamp(0.0, 1.0)
                } else if level >= 5 {
                    1.0
                } else {
                    0.0
                };
                paint_bar(ui, bar, frac, COL_LIME);
                ui.painter().text(base + Vec2::new(308.0, 126.0), Align2::LEFT_TOP, format!("{} XP", merchant.experience), FontId::new(10.5, egui::FontFamily::Proportional), COL_DIM);
                ui.painter().text(
                    base + Vec2::new(308.0, 148.0),
                    Align2::LEFT_TOP,
                    "Pick a trade on the left, put the\nrequested items into the slots,\nthen take the result to trade.",
                    FontId::new(10.5, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 256.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 270.0, 3, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    state.container_scratch = scratch;
    if let Some(idx) = trades.last() {
        state.container_scratch.merchant_selected = Some(*idx as usize);
        game.send_select_trade(*idx);
    }
    // Vanilla predicts a successful trade locally: taking the result bumps the offer's uses
    // and the merchant's XP (the server does not resend offers after every trade).
    let taking_result = clicks.iter().any(|&(slot, button, mode)| slot == 2 && button == 0 && mode == 0);
    if taking_result && game.inventory.carried.is_empty() {
        let has_result = game.inventory.slots.get(2).map(|s| !s.is_empty()).unwrap_or(false);
        if has_result {
            if let Some(sel) = state.container_scratch.merchant_selected {
                if let Some(m) = game.inventory.merchant.as_mut() {
                    if let Some(offer) = m.offers.get_mut(sel) {
                        if offer.uses < offer.max_uses {
                            offer.uses += 1;
                            m.experience += offer.merchant_xp;
                        }
                    }
                }
            }
        }
    }
    finish_slots(ctx, state, game, &mut clicks, &hovered, 3, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Beacon
// ---------------------------------------------------------------------------

const BEACON_EFFECTS: [(&str, i32, u8); 6] = [
    ("Speed", 1, 1),
    ("Haste", 3, 1),
    ("Resistance", 11, 2),
    ("Jump Boost", 8, 2),
    ("Strength", 5, 3),
    ("Regeneration", 10, 4),
];

fn beacon(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut scratch = std::mem::take(&mut state.container_scratch);
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let mut apply: Option<(Option<i32>, Option<i32>)> = None;
    let w = 470.0;
    let level = game.inventory.prop(0).clamp(0, 4) as i32;
    if !scratch.beacon_init {
        scratch.beacon_init = true;
        let p = game.inventory.prop(1) as i32;
        let s = game.inventory.prop(2) as i32;
        scratch.beacon_primary = if p > 0 && level > 0 { Some(p) } else { None };
        scratch.beacon_secondary = if s > 0 && level >= 4 { Some(s) } else { None };
    }
    if level <= 0 {
        scratch.beacon_primary = None;
        scratch.beacon_secondary = None;
    }
    let rows = level.min(3) as usize;
    let prim_y = 118.0f32;
    let sec_label_y = prim_y + rows as f32 * 30.0 + 2.0;
    let dyn_y = if level >= 4 { sec_label_y + 46.0 } else { prim_y + rows as f32 * 30.0 + 4.0 };
    let player_y = dyn_y + 46.0;
    let h = player_y + 188.0 + 6.0;
    let title = title_or(&game.inventory.title, "Beacon").to_string();
    let has_payment = game.inventory.slots.first().map(|s| !s.is_empty()).unwrap_or(false);
    let done_enabled = has_payment && scratch.beacon_primary.is_some() && level > 0;
    let primary_now = scratch.beacon_primary;
    let secondary_now = scratch.beacon_secondary;
    let primary_name = primary_now
        .and_then(|id| BEACON_EFFECTS.iter().find(|(_, eid, _)| *eid == id).map(|(n, _, _)| *n))
        .unwrap_or("");
    egui::Area::new(egui::Id::new("beacon_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(24.0, 26.0), "PAYMENT", COL_DIM);
                cslot(ui, ctx, state, game, base, 24.0, 42.0, 0, &mut clicks, &mut hovered);
                ui.painter().text(
                    base + Vec2::new(80.0, 42.0),
                    Align2::LEFT_TOP,
                    format!("Beacon Level {level}"),
                    FontId::new(13.0, egui::FontFamily::Proportional),
                    if level > 0 { COL_TEXT } else { COL_DANGER },
                );
                let note = if level <= 0 {
                    "No pyramid found: build the beacon on 1-4 layers of\niron, gold, diamond, emerald or netherite blocks."
                } else if !has_payment {
                    "Insert an iron ingot, gold ingot, emerald, diamond or nether star."
                } else {
                    "Pick a primary power, then press Done to consume the payment."
                };
                ui.painter().text(base + Vec2::new(80.0, 58.0), Align2::LEFT_TOP, note, FontId::new(10.5, egui::FontFamily::Proportional), if level > 0 && has_payment { COL_DIM } else { COL_AMBER });
                if level > 0 {
                    label_at(ui, base + Vec2::new(24.0, prim_y - 16.0), "PRIMARY POWER", COL_DIM);
                    let avail: Vec<(&str, i32)> = BEACON_EFFECTS.iter().filter(|(_, _, tier)| (*tier as i32) <= level).map(|(n, id, _)| (*n, *id)).collect();
                    for (i, (name, id)) in avail.iter().enumerate() {
                        let col = i % 2;
                        let row = i / 2;
                        let rect = Rect::from_min_size(base + Vec2::new(24.0 + col as f32 * 152.0, prim_y + row as f32 * 30.0), Vec2::new(144.0, 26.0));
                        let sel = primary_now == Some(*id);
                        if styled_button(ui, rect, name, sel, true) {
                            scratch.beacon_primary = Some(*id);
                            if scratch.beacon_secondary.is_some() {
                                scratch.beacon_secondary = Some(*id);
                            }
                        }
                    }
                    if level >= 4 {
                        label_at(ui, base + Vec2::new(24.0, sec_label_y), "SECONDARY POWER (LEVEL II)", COL_DIM);
                        let rect = Rect::from_min_size(base + Vec2::new(24.0, sec_label_y + 16.0), Vec2::new(144.0, 26.0));
                        let label = if primary_now.is_some() { format!("{primary_name} II") } else { "Choose primary first".to_string() };
                        let active = secondary_now.is_some() && secondary_now == primary_now;
                        if styled_button(ui, rect, &label, active, primary_now.is_some()) {
                            scratch.beacon_secondary = if active { None } else { primary_now };
                        }
                    }
                    let by = dyn_y;
                    if styled_button(ui, Rect::from_min_size(base + Vec2::new(24.0, by), Vec2::new(110.0, 30.0)), "Reset", false, true) {
                        scratch.beacon_primary = None;
                        scratch.beacon_secondary = None;
                    }
                    if styled_button(ui, Rect::from_min_size(base + Vec2::new(144.0, by), Vec2::new(130.0, 30.0)), "Done", true, done_enabled) {
                        apply = Some((scratch.beacon_primary, scratch.beacon_secondary.filter(|_| level >= 4)));
                    }
                }
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, player_y - 16.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, player_y, 1, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    state.container_scratch = scratch;
    finish_slots(ctx, state, game, &mut clicks, &hovered, 1, &[]);
    if let Some((p, s)) = apply {
        // UI effect ids use the beacon property numbering (raw id + 1, 0 = none); the
        // set_beacon packet carries raw status-effect registry ids.
        game.send_set_beacon(p.map(|v| v - 1), s.map(|v| v - 1));
        close_player_inventory_ui(state, game);
    } else if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Lectern (book reading)
// ---------------------------------------------------------------------------

fn lectern(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut scratch = std::mem::take(&mut state.container_scratch);
    let mut nav: i32 = 0;
    let mut done = false;
    let mut take_book = false;
    let book = match game.inventory.slots.first().and_then(|s| s.book()) {
        Some(crate::mc::slot::BookContent::Written(b)) => Some(b.clone()),
        _ => None,
    };
    let pages: Vec<String> = match &book {
        Some(b) if !b.pages.is_empty() => b.pages.clone(),
        _ => vec![String::new()],
    };
    let server_page = game.inventory.prop(0);
    if !scratch.lectern_init || scratch.lectern_last_prop != server_page {
        scratch.lectern_init = true;
        scratch.lectern_last_prop = server_page;
        scratch.lectern_page = (server_page.max(0) as usize).min(pages.len().saturating_sub(1));
    }
    if scratch.lectern_page >= pages.len() {
        scratch.lectern_page = pages.len().saturating_sub(1);
    }
    let title = book.as_ref().map(|b| b.title.clone()).unwrap_or_default();
    let page = scratch.lectern_page;
    let screen = ctx.content_rect();
    let bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new("lectern_dim")));
    bg.rect_filled(screen, CornerRadius::ZERO, Color32::from_rgba_unmultiplied(4, 6, 10, 150));
    egui::Area::new(egui::Id::new("lectern_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_width(474.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if title.is_empty() { "LECTERN".to_string() } else { title.clone() })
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
                if let Some(b) = &book {
                    if !b.author.is_empty() {
                        ui.label(RichText::new(format!("by {}", b.author)).size(11.5).color(COL_DIM));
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
                            ui.add(egui::Label::new(RichText::new(pages.get(page).map(|s| s.as_str()).unwrap_or("")).size(15.0).color(COL_TEXT).monospace()).wrap());
                        });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(page > 0, egui::Button::new("<- Prev")).clicked() {
                            nav = -1;
                        }
                        ui.label(RichText::new(format!("Page {} / {}", page + 1, pages.len())).size(12.0).color(COL_MUTED));
                        if ui.add_enabled(page + 1 < pages.len(), egui::Button::new("Next ->")).clicked() {
                            nav = 1;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Take Book").clicked() {
                                take_book = true;
                            }
                        });
                    });
                } else {
                    ui.label(RichText::new("The lectern is empty.").size(14.0).color(COL_MUTED));
                    ui.add_space(8.0);
                }
            });
        });
    if nav != 0 {
        if nav < 0 && scratch.lectern_page > 0 {
            scratch.lectern_page -= 1;
            game.click_button(1);
        } else if nav > 0 && scratch.lectern_page + 1 < pages.len() {
            scratch.lectern_page += 1;
            game.click_button(2);
        }
    }
    if take_book {
        game.click_button(3);
        state.container_scratch = scratch;
        close_player_inventory_ui(state, game);
        return;
    }
    state.container_scratch = scratch;
    if done {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Horse / mount inventory
// ---------------------------------------------------------------------------

fn horse(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let cols = game.inventory.horse_columns.clamp(0, 5) as usize;
    let w = 460.0;
    let player_y = if cols > 0 { 24.0 + 3.0 * SLOT_STEP + 14.0 } else { 150.0 };
    let h = player_y + 188.0 + 6.0;
    let title = title_or(&game.inventory.title, "Horse").to_string();
    let player_start = game.inventory.slots.len().saturating_sub(36);
    egui::Area::new(egui::Id::new("horse_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(24.0, 14.0), "SADDLE", COL_DIM);
                cslot(ui, ctx, state, game, base, 24.0, 28.0, 0, &mut clicks, &mut hovered);
                label_at(ui, base + Vec2::new(24.0, 78.0), "ARMOR", COL_DIM);
                cslot(ui, ctx, state, game, base, 24.0, 92.0, 1, &mut clicks, &mut hovered);
                if cols > 0 {
                    label_at(ui, base + Vec2::new(92.0, 8.0), "SADDLEBAGS", COL_DIM);
                    for row in 0..3usize {
                        for col in 0..cols {
                            cslot(ui, ctx, state, game, base, 92.0 + col as f32 * SLOT_STEP, 24.0 + row as f32 * SLOT_STEP, 2 + col + row * cols, &mut clicks, &mut hovered);
                        }
                    }
                } else {
                    ui.painter().text(
                        base + Vec2::new(92.0, 34.0),
                        Align2::LEFT_TOP,
                        "Saddle and armor slots are on the left.\nOnly horses, donkeys, mules and llamas\ncan carry saddlebags.",
                        FontId::new(11.0, egui::FontFamily::Proportional),
                        COL_DIM,
                    );
                }
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, player_y - 16.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, player_y, player_start, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, player_start, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Crafting table (server crafting window: full player screen layout)
// ---------------------------------------------------------------------------

fn crafting_table(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let w = 420.0;
    let h = 326.0;
    let title = title_or(&game.inventory.title, "Crafting").to_string();
    egui::Area::new(egui::Id::new("crafting_table_screen"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(w, h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                label_at(ui, base + Vec2::new(30.0, 14.0), "CRAFTING", COL_DIM);
                for row in 0..3usize {
                    for col in 0..3usize {
                        cslot(
                            ui,
                            ctx,
                            state,
                            game,
                            base,
                            30.0 + col as f32 * SLOT_STEP,
                            30.0 + row as f32 * SLOT_STEP,
                            1 + row * 3 + col,
                            &mut clicks,
                            &mut hovered,
                        );
                    }
                }
                let arrow_x = 30.0 + 3.0 * SLOT_STEP + 4.0;
                let mid_y = 30.0 + SLOT_STEP + SLOT_PX * 0.5;
                paint_arrow_progress(ui, base + Vec2::new(arrow_x, mid_y), 32.0, 1.0, COL_DIM);
                label_at(ui, base + Vec2::new(arrow_x + 44.0, 14.0), "RESULT", COL_DIM);
                cslot(ui, ctx, state, game, base, arrow_x + 46.0, mid_y - SLOT_PX * 0.5, 0, &mut clicks, &mut hovered);
                ui.painter().text(
                    base + Vec2::new(266.0, 36.0),
                    Align2::LEFT_TOP,
                    "Combine items in the 3x3 grid.\nThe crafted result\nappears on the right.",
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    COL_DIM,
                );
                let gx = grid_x_for(w);
                label_at(ui, base + Vec2::new(gx, 150.0), "INVENTORY", COL_DIM);
                draw_player_grid(ui, ctx, state, game, base, gx, 164.0, 10, &mut clicks, &mut hovered);
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
            });
        });
    finish_slots(ctx, state, game, &mut clicks, &hovered, 10, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
}

// ---------------------------------------------------------------------------
// Generic container (chests, hoppers, shulkers, barrels, ...) - moved original
// ---------------------------------------------------------------------------

fn generic(ctx: &egui::Context, state: &mut UiState, game: &mut Game) {
    let screen = ctx.content_rect();
    let slots_len = game.inventory.slots.len();
    let container_count = slots_len.saturating_sub(36);
    let cols = if container_count == 0 {
        9
    } else if container_count <= 9 {
        container_count
    } else {
        9
    };
    let rows = if container_count == 0 { 0 } else { (container_count + cols - 1) / cols };
    let grid_w = 9.0 * SLOT_STEP - 4.0;
    let content_w = 430.0f32;
    let top_h = if container_count == 0 { 54.0 } else { 20.0 + rows as f32 * SLOT_STEP + 14.0 };
    let content_h = top_h + 18.0 + 3.0 * SLOT_STEP + 8.0 + SLOT_STEP + 6.0;
    let mut clicks: Vec<(i16, i8, i32)> = Vec::new();
    let mut hovered: Option<(usize, Pos2)> = None;
    let mut close = false;
    let mut drop_stack = false;
    let title = if game.inventory.title.is_empty() { "Container".to_string() } else { game.inventory.title.clone() };
    egui::Area::new(egui::Id::new("container_inv"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            panel_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
                let base = ui.cursor().min;
                ui.allocate_rect(Rect::from_min_size(base, Vec2::new(content_w, content_h)), Sense::hover());
                ui.painter().text(base + Vec2::new(0.0, -2.0), Align2::LEFT_TOP, title.to_uppercase(), FontId::new(15.0, egui::FontFamily::Proportional), COL_ORANGE);
                let close_rect = Rect::from_min_size(base + Vec2::new(content_w - 84.0, -4.0), Vec2::new(84.0, 24.0));
                let close_resp = ui.interact(close_rect, ui.id().with("cont_close"), Sense::click());
                close_chip(ui, close_rect, &close_resp);
                if close_resp.clicked() {
                    close = true;
                }
                if container_count == 0 {
                    ui.painter().text(base + Vec2::new(content_w * 0.5, 40.0), Align2::CENTER_CENTER, "Waiting for container contents...", FontId::new(13.0, egui::FontFamily::Proportional), COL_MUTED);
                } else {
                    let grid_x = (content_w - cols as f32 * SLOT_STEP + 4.0) * 0.5;
                    for i in 0..container_count {
                        let r = i / cols;
                        let c = i % cols;
                        cslot(ui, ctx, state, game, base, grid_x + c as f32 * SLOT_STEP, 22.0 + r as f32 * SLOT_STEP, i, &mut clicks, &mut hovered);
                    }
                }
                let grid_x = (content_w - grid_w) * 0.5;
                let main_y = top_h + 18.0;
                label_at(ui, base + Vec2::new(grid_x, main_y - 15.0), "INVENTORY", COL_DIM);
                if slots_len >= 36 {
                    draw_player_grid(ui, ctx, state, game, base, grid_x, main_y, slots_len - 36, &mut clicks, &mut hovered);
                }
                draw_tooltip_and_carried(ui, ctx, state, game, &hovered);
                if !game.inventory.carried.is_empty() {
                    let drop_rect = Rect::from_min_size(base + Vec2::new(content_w - 76.0, content_h - 28.0), Vec2::new(76.0, 24.0));
                    let dr = ui.interact(drop_rect, ui.id().with("cont_drop"), Sense::click());
                    ui.painter().rect_filled(drop_rect, CornerRadius::same(6), if dr.hovered() { COL_ORANGE } else { COL_PANEL_2 });
                    ui.painter().text(drop_rect.center(), Align2::CENTER_CENTER, "Drop stack", FontId::new(12.0, egui::FontFamily::Proportional), if dr.hovered() { COL_BG } else { COL_TEXT });
                    if dr.clicked() {
                        drop_stack = true;
                    }
                }
            });
        });
    if drop_stack {
        clicks.push((-999, 1, 0));
    }
    let player_start = slots_len.saturating_sub(36);
    finish_slots(ctx, state, game, &mut clicks, &hovered, player_start, &[]);
    if close {
        close_player_inventory_ui(state, game);
    }
    let _ = screen;
}
