//! Rebindable keyboard controls: binding data model, action list, key-name tables and lookups.
//!
//! Bindings are stored in `settings.json` as canonical winit `KeyCode` names (e.g. `"KeyW"`,
//! `"Space"`, `"ShiftLeft"`, `"Digit1"`, `"F5"`). Defaults match vanilla Minecraft 1.21.1.

use serde::{Deserialize, Serialize};
use winit::keyboard::KeyCode;

/// One rebindable action shown in Settings -> Controls.
#[derive(Debug, Clone, Copy)]
pub struct ActionSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub blurb: &'static str,
    /// `true` for the nine hotbar slot bindings (shown in their own column).
    pub hotbar: bool,
}

/// Every rebindable action, in display order.
pub const ACTIONS: &[ActionSpec] = &[
    ActionSpec { id: "forward", label: "Walk forward", blurb: "Move forward (double-tap to sprint)", hotbar: false },
    ActionSpec { id: "back", label: "Walk backward", blurb: "Move backward", hotbar: false },
    ActionSpec { id: "left", label: "Strafe left", blurb: "Move left", hotbar: false },
    ActionSpec { id: "right", label: "Strafe right", blurb: "Move right", hotbar: false },
    ActionSpec { id: "jump", label: "Jump / fly up", blurb: "Jump, swim up, fly up; double-tap toggles creative flight", hotbar: false },
    ActionSpec { id: "sneak", label: "Sneak / fly down", blurb: "Sneak, descend while flying (left/right modifiers both work)", hotbar: false },
    ActionSpec { id: "sprint", label: "Sprint", blurb: "Sprint while moving forward", hotbar: false },
    ActionSpec { id: "inventory", label: "Inventory", blurb: "Open or close your inventory / container", hotbar: false },
    ActionSpec { id: "chat", label: "Chat", blurb: "Open the chat input", hotbar: false },
    ActionSpec { id: "command", label: "Command", blurb: "Open chat with a leading slash", hotbar: false },
    ActionSpec { id: "swap_offhand", label: "Swap offhand", blurb: "Swap the held item with the offhand (also over inventory slots)", hotbar: false },
    ActionSpec { id: "drop", label: "Drop item", blurb: "Drop one item; hold Ctrl to drop the whole stack (also over inventory slots)", hotbar: false },
    ActionSpec { id: "player_list", label: "Player list", blurb: "Hold to show the player list", hotbar: false },
    ActionSpec { id: "camera", label: "Camera", blurb: "Cycle first-person / third-person camera", hotbar: false },
    ActionSpec { id: "debug", label: "Debug overlay", blurb: "Toggle the F3 optimizer / debug overlay", hotbar: false },
    ActionSpec { id: "help", label: "Key help", blurb: "Toggle the in-game key hints", hotbar: false },
    ActionSpec { id: "hotbar1", label: "Hotbar slot 1", blurb: "Select hotbar slot 1", hotbar: true },
    ActionSpec { id: "hotbar2", label: "Hotbar slot 2", blurb: "Select hotbar slot 2", hotbar: true },
    ActionSpec { id: "hotbar3", label: "Hotbar slot 3", blurb: "Select hotbar slot 3", hotbar: true },
    ActionSpec { id: "hotbar4", label: "Hotbar slot 4", blurb: "Select hotbar slot 4", hotbar: true },
    ActionSpec { id: "hotbar5", label: "Hotbar slot 5", blurb: "Select hotbar slot 5", hotbar: true },
    ActionSpec { id: "hotbar6", label: "Hotbar slot 6", blurb: "Select hotbar slot 6", hotbar: true },
    ActionSpec { id: "hotbar7", label: "Hotbar slot 7", blurb: "Select hotbar slot 7", hotbar: true },
    ActionSpec { id: "hotbar8", label: "Hotbar slot 8", blurb: "Select hotbar slot 8", hotbar: true },
    ActionSpec { id: "hotbar9", label: "Hotbar slot 9", blurb: "Select hotbar slot 9", hotbar: true },
];

/// Keyboard bindings for every action in [`ACTIONS`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KeyBindings {
    pub forward: String,
    pub back: String,
    pub left: String,
    pub right: String,
    pub jump: String,
    pub sneak: String,
    pub sprint: String,
    pub inventory: String,
    pub chat: String,
    pub command: String,
    pub swap_offhand: String,
    pub drop: String,
    pub player_list: String,
    pub camera: String,
    pub debug: String,
    pub help: String,
    pub hotbar: [String; 9],
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            forward: "KeyW".into(),
            back: "KeyS".into(),
            left: "KeyA".into(),
            right: "KeyD".into(),
            jump: "Space".into(),
            sneak: "ShiftLeft".into(),
            sprint: "ControlLeft".into(),
            inventory: "KeyE".into(),
            chat: "KeyT".into(),
            command: "Slash".into(),
            swap_offhand: "KeyF".into(),
            drop: "KeyQ".into(),
            player_list: "Tab".into(),
            camera: "F5".into(),
            debug: "F3".into(),
            help: "F1".into(),
            hotbar: std::array::from_fn(|i| format!("Digit{}", i + 1)),
        }
    }
}

impl KeyBindings {
    pub fn get(&self, id: &str) -> &str {
        match id {
            "forward" => &self.forward,
            "back" => &self.back,
            "left" => &self.left,
            "right" => &self.right,
            "jump" => &self.jump,
            "sneak" => &self.sneak,
            "sprint" => &self.sprint,
            "inventory" => &self.inventory,
            "chat" => &self.chat,
            "command" => &self.command,
            "swap_offhand" => &self.swap_offhand,
            "drop" => &self.drop,
            "player_list" => &self.player_list,
            "camera" => &self.camera,
            "debug" => &self.debug,
            "help" => &self.help,
            "hotbar1" => &self.hotbar[0],
            "hotbar2" => &self.hotbar[1],
            "hotbar3" => &self.hotbar[2],
            "hotbar4" => &self.hotbar[3],
            "hotbar5" => &self.hotbar[4],
            "hotbar6" => &self.hotbar[5],
            "hotbar7" => &self.hotbar[6],
            "hotbar8" => &self.hotbar[7],
            "hotbar9" => &self.hotbar[8],
            _ => "",
        }
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut String> {
        match id {
            "forward" => Some(&mut self.forward),
            "back" => Some(&mut self.back),
            "left" => Some(&mut self.left),
            "right" => Some(&mut self.right),
            "jump" => Some(&mut self.jump),
            "sneak" => Some(&mut self.sneak),
            "sprint" => Some(&mut self.sprint),
            "inventory" => Some(&mut self.inventory),
            "chat" => Some(&mut self.chat),
            "command" => Some(&mut self.command),
            "swap_offhand" => Some(&mut self.swap_offhand),
            "drop" => Some(&mut self.drop),
            "player_list" => Some(&mut self.player_list),
            "camera" => Some(&mut self.camera),
            "debug" => Some(&mut self.debug),
            "help" => Some(&mut self.help),
            "hotbar1" => Some(&mut self.hotbar[0]),
            "hotbar2" => Some(&mut self.hotbar[1]),
            "hotbar3" => Some(&mut self.hotbar[2]),
            "hotbar4" => Some(&mut self.hotbar[3]),
            "hotbar5" => Some(&mut self.hotbar[4]),
            "hotbar6" => Some(&mut self.hotbar[5]),
            "hotbar7" => Some(&mut self.hotbar[6]),
            "hotbar8" => Some(&mut self.hotbar[7]),
            "hotbar9" => Some(&mut self.hotbar[8]),
            _ => None,
        }
    }

    /// Replaces unknown/corrupt key names (e.g. from a hand-edited settings file) with defaults.
    pub fn sanitize(&mut self) {
        let defaults = Self::default();
        for spec in ACTIONS {
            if key_from_name(self.get(spec.id)).is_none() {
                let fallback = defaults.get(spec.id).to_string();
                if let Some(v) = self.get_mut(spec.id) {
                    *v = fallback;
                }
            }
        }
    }

    /// Binds `key` to action `id`. If another action already uses `key`, the two actions swap
    /// keys so no two actions share a binding.
    pub fn rebind(&mut self, id: &str, key: &str) {
        if key_from_name(key).is_none() || self.get(id).is_empty() {
            return;
        }
        let old = self.get(id).to_string();
        let conflict = ACTIONS.iter().find(|s| s.id != id && self.get(s.id) == key).map(|s| s.id);
        if let Some(other) = conflict {
            if let Some(v) = self.get_mut(other) {
                *v = old;
            }
        }
        if let Some(v) = self.get_mut(id) {
            *v = key.to_string();
        }
    }

    pub fn reset_defaults(&mut self) {
        *self = Self::default();
    }

    pub fn hotbar_slot(&self, index: usize) -> &str {
        &self.hotbar[index.min(8)]
    }

    /// True if pressing `code` should trigger the action bound to `binding`.
    pub fn matches(&self, binding: &str, code: KeyCode) -> bool {
        binding_matches(binding, code)
    }
}

/// Resolves a binding name (winit `KeyCode` debug name) to its `KeyCode`.
pub fn key_from_name(name: &str) -> Option<KeyCode> {
    use KeyCode::*;
    Some(match name {
        "KeyA" => KeyA,
        "KeyB" => KeyB,
        "KeyC" => KeyC,
        "KeyD" => KeyD,
        "KeyE" => KeyE,
        "KeyF" => KeyF,
        "KeyG" => KeyG,
        "KeyH" => KeyH,
        "KeyI" => KeyI,
        "KeyJ" => KeyJ,
        "KeyK" => KeyK,
        "KeyL" => KeyL,
        "KeyM" => KeyM,
        "KeyN" => KeyN,
        "KeyO" => KeyO,
        "KeyP" => KeyP,
        "KeyQ" => KeyQ,
        "KeyR" => KeyR,
        "KeyS" => KeyS,
        "KeyT" => KeyT,
        "KeyU" => KeyU,
        "KeyV" => KeyV,
        "KeyW" => KeyW,
        "KeyX" => KeyX,
        "KeyY" => KeyY,
        "KeyZ" => KeyZ,
        "Digit0" => Digit0,
        "Digit1" => Digit1,
        "Digit2" => Digit2,
        "Digit3" => Digit3,
        "Digit4" => Digit4,
        "Digit5" => Digit5,
        "Digit6" => Digit6,
        "Digit7" => Digit7,
        "Digit8" => Digit8,
        "Digit9" => Digit9,
        "Numpad0" => Numpad0,
        "Numpad1" => Numpad1,
        "Numpad2" => Numpad2,
        "Numpad3" => Numpad3,
        "Numpad4" => Numpad4,
        "Numpad5" => Numpad5,
        "Numpad6" => Numpad6,
        "Numpad7" => Numpad7,
        "Numpad8" => Numpad8,
        "Numpad9" => Numpad9,
        "NumpadAdd" => NumpadAdd,
        "NumpadSubtract" => NumpadSubtract,
        "NumpadMultiply" => NumpadMultiply,
        "NumpadDivide" => NumpadDivide,
        "NumpadDecimal" => NumpadDecimal,
        "NumpadEnter" => NumpadEnter,
        "F1" => F1,
        "F2" => F2,
        "F3" => F3,
        "F4" => F4,
        "F5" => F5,
        "F6" => F6,
        "F7" => F7,
        "F8" => F8,
        "F9" => F9,
        "F10" => F10,
        "F11" => F11,
        "F12" => F12,
        "Backquote" => Backquote,
        "Minus" => Minus,
        "Equal" => Equal,
        "BracketLeft" => BracketLeft,
        "BracketRight" => BracketRight,
        "Backslash" => Backslash,
        "Semicolon" => Semicolon,
        "Quote" => Quote,
        "Comma" => Comma,
        "Period" => Period,
        "Slash" => Slash,
        "Space" => Space,
        "Tab" => Tab,
        "Enter" => Enter,
        "Backspace" => Backspace,
        "Delete" => Delete,
        "Insert" => Insert,
        "Home" => Home,
        "End" => End,
        "PageUp" => PageUp,
        "PageDown" => PageDown,
        "ArrowUp" => ArrowUp,
        "ArrowDown" => ArrowDown,
        "ArrowLeft" => ArrowLeft,
        "ArrowRight" => ArrowRight,
        "ShiftLeft" => ShiftLeft,
        "ShiftRight" => ShiftRight,
        "ControlLeft" => ControlLeft,
        "ControlRight" => ControlRight,
        "AltLeft" => AltLeft,
        "AltRight" => AltRight,
        _ => return None,
    })
}

/// Canonical binding name for a winit key code, if the key can be bound.
pub fn key_name(code: KeyCode) -> Option<String> {
    let name = format!("{code:?}");
    key_from_name(&name).map(|_| name)
}

/// True when `code` triggers `binding`. Left/right modifier pairs are treated as aliases:
/// binding "Left Shift" also accepts Right Shift and vice versa (same for Ctrl and Alt).
pub fn binding_matches(binding: &str, code: KeyCode) -> bool {
    let Some(bound) = key_from_name(binding) else { return false };
    if bound == code {
        return true;
    }
    matches!(
        (bound, code),
        (KeyCode::ShiftLeft, KeyCode::ShiftRight)
            | (KeyCode::ShiftRight, KeyCode::ShiftLeft)
            | (KeyCode::ControlLeft, KeyCode::ControlRight)
            | (KeyCode::ControlRight, KeyCode::ControlLeft)
            | (KeyCode::AltLeft, KeyCode::AltRight)
            | (KeyCode::AltRight, KeyCode::AltLeft)
    )
}

/// Human-readable label for a binding name, e.g. "KeyW" -> "W", "ShiftLeft" -> "Left Shift".
pub fn display_key(name: &str) -> String {
    match name {
        "ShiftLeft" => "Left Shift".into(),
        "ShiftRight" => "Right Shift".into(),
        "ControlLeft" => "Left Ctrl".into(),
        "ControlRight" => "Right Ctrl".into(),
        "AltLeft" => "Left Alt".into(),
        "AltRight" => "Right Alt".into(),
        "Backquote" => "`".into(),
        "Minus" => "-".into(),
        "Equal" => "=".into(),
        "BracketLeft" => "[".into(),
        "BracketRight" => "]".into(),
        "Backslash" => "\\".into(),
        "Semicolon" => ";".into(),
        "Quote" => "'".into(),
        "Comma" => ",".into(),
        "Period" => ".".into(),
        "Slash" => "/".into(),
        "ArrowUp" => "Up Arrow".into(),
        "ArrowDown" => "Down Arrow".into(),
        "ArrowLeft" => "Left Arrow".into(),
        "ArrowRight" => "Right Arrow".into(),
        "PageUp" => "Page Up".into(),
        "PageDown" => "Page Down".into(),
        "CapsLock" => "Caps Lock".into(),
        other => {
            if let Some(c) = other.strip_prefix("Key") {
                c.to_string()
            } else if let Some(c) = other.strip_prefix("Digit") {
                c.to_string()
            } else if let Some(c) = other.strip_prefix("Numpad") {
                format!("Num {c}")
            } else if other.is_empty() {
                "Unbound".into()
            } else {
                other.to_string()
            }
        }
    }
}

/// Maps a binding to the egui key used by inventory/container screens (may be `None` for keys
/// egui doesn't expose).
pub fn egui_key(binding: &str) -> Option<egui::Key> {
    egui::Key::from_name(binding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_resolve_to_key_codes() {
        let kb = KeyBindings::default();
        for spec in ACTIONS {
            assert!(key_from_name(kb.get(spec.id)).is_some(), "default for {} invalid", spec.id);
        }
        assert!(kb.matches(&kb.forward, KeyCode::KeyW));
        assert!(kb.matches(&kb.sneak, KeyCode::ShiftLeft));
        assert!(kb.matches(&kb.sneak, KeyCode::ShiftRight));
        assert!(kb.matches(&kb.sprint, KeyCode::ControlRight));
        assert!(!kb.matches(&kb.forward, KeyCode::KeyS));
    }

    #[test]
    fn rebind_swaps_conflicting_actions() {
        let mut kb = KeyBindings::default();
        kb.rebind("jump", "KeyW");
        assert_eq!(kb.jump, "KeyW");
        assert_eq!(kb.forward, "Space");
        assert_eq!(kb.get("jump"), "KeyW");
        // Rebinding to an unused key leaves the others alone.
        kb.rebind("drop", "KeyG");
        assert_eq!(kb.drop, "KeyG");
        assert_eq!(kb.forward, "Space");
        // Invalid key names are ignored.
        kb.rebind("drop", "NotAKey");
        assert_eq!(kb.drop, "KeyG");
    }

    #[test]
    fn sanitize_repairs_bad_bindings_and_handles_json() {
        let mut kb = KeyBindings::default();
        kb.forward = "Bogus".into();
        kb.hotbar[2] = "".into();
        kb.sanitize();
        assert_eq!(kb.forward, "KeyW");
        assert_eq!(kb.hotbar[2], "Digit3");
        // Partial/old settings JSON without keybindings deserialises to defaults.
        let s: KeyBindings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, KeyBindings::default());
        let round = serde_json::to_string(&s).unwrap();
        let back: KeyBindings = serde_json::from_str(&round).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn display_names_are_readable() {
        assert_eq!(display_key("KeyW"), "W");
        assert_eq!(display_key("Digit1"), "1");
        assert_eq!(display_key("ShiftLeft"), "Left Shift");
        assert_eq!(display_key("Slash"), "/");
        assert_eq!(display_key("F5"), "F5");
        assert_eq!(display_key("Numpad4"), "Num 4");
    }
}
