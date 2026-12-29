//! Sign block-entity data (`front_text` / `back_text` NBT in 1.21.1) and parsing helpers.

use crate::mc::status::strip_formatting;
use crate::nbt::{component_text, flatten_json_text, Nbt};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SignText {
    pub messages: [String; 4],
    /// Text colour as the dye sign colour in sRGB bytes (vanilla `DyeColor.getSignColor()`).
    pub color: [u8; 3],
    pub glowing: bool,
}

impl SignText {
    pub fn is_blank(&self) -> bool {
        self.messages.iter().all(|m| m.is_empty())
    }
    pub fn with_messages(messages: [String; 4]) -> Self {
        Self { messages, color: [0, 0, 0], glowing: false }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SignEntity {
    pub front: SignText,
    pub back: SignText,
    pub waxed: bool,
    pub hanging: bool,
}

/// Vanilla `DyeColor.getSignColor()` table indexed by dye name.
pub fn dye_sign_color(name: &str) -> [u8; 3] {
    match name {
        "white" => [255, 255, 255],
        "orange" => [255, 104, 31],
        "magenta" => [255, 0, 255],
        "light_blue" => [154, 192, 205],
        "yellow" => [255, 255, 0],
        "lime" => [191, 255, 0],
        "pink" => [255, 105, 180],
        "gray" => [128, 128, 128],
        "light_gray" => [211, 211, 211],
        "cyan" => [0, 255, 255],
        "purple" => [160, 32, 240],
        "blue" => [0, 0, 255],
        "brown" => [139, 69, 19],
        "green" => [0, 255, 0],
        "red" => [255, 0, 0],
        _ => [0, 0, 0],
    }
}

fn parse_text(v: Option<&Nbt>) -> SignText {
    let mut out = SignText::default();
    let Some(t) = v else { return out };
    if let Some(Nbt::List(items)) = t.get("messages") {
        for (i, it) in items.iter().take(4).enumerate() {
            let raw = match it {
                Nbt::String(s) => flatten_json_text(s),
                other => component_text(other),
            };
            // Sign lines are single-line plain text on screen.
            out.messages[i] = strip_formatting(&raw).replace('\n', " ");
        }
    }
    if let Some(c) = t.get("color").and_then(|x| x.as_str()) {
        out.color = dye_sign_color(c);
    }
    out.glowing = t.get("has_glowing_text").and_then(|x| x.as_bool()).unwrap_or(false);
    out
}

/// Parses sign block-entity NBT (`front_text`/`back_text` compounds, 1.21.1 layout).
pub fn parse_sign_nbt(nbt: &Nbt, hanging: bool) -> SignEntity {
    SignEntity {
        front: parse_text(nbt.get("front_text")),
        back: parse_text(nbt.get("back_text")),
        waxed: nbt.get("is_waxed").and_then(|v| v.as_bool()).unwrap_or(false),
        hanging,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nbt::parse_network_nbt;
    use crate::mc::proto::Reader;

    #[test]
    fn parses_sign_component_text() {
        assert_eq!(flatten_json_text(r#"{"text":"Hello "}"#), "Hello ");
        assert_eq!(flatten_json_text(r#"[{"text":"A","color":"red"},{"text":"B"}]"#), "AB");
        assert_eq!(flatten_json_text(r#"{"text":"Big","bold":true,"extra":[{"text":"!"}]}"#), "Big!");
        assert_eq!(dye_sign_color("red"), [255, 0, 0]);
        assert_eq!(dye_sign_color("unknown"), [0, 0, 0]);
    }

    #[test]
    fn parses_sign_nbt() {
        // Hand-encode a root compound with front_text/back_text via a tiny NBT writer.
        fn s(out: &mut Vec<u8>, v: &str) {
            out.extend_from_slice(&(v.len() as u16).to_be_bytes());
            out.extend_from_slice(v.as_bytes());
        }
        let mut b: Vec<u8> = vec![10]; // root compound
        // front_text compound
        b.push(10); s(&mut b, "front_text");
        b.push(9); s(&mut b, "messages"); b.push(8); b.extend_from_slice(&4i32.to_be_bytes());
        for line in ["{\"text\":\"Line 1\"}", "{\"text\":\"Line 2\"}", "{\"text\":\"\"}", "{\"text\":\"\"}"] { s(&mut b, line); }
        b.push(8); s(&mut b, "color"); s(&mut b, "blue");
        b.push(1); s(&mut b, "has_glowing_text"); b.push(1);
        b.push(0);
        // back_text compound (empty messages)
        b.push(10); s(&mut b, "back_text");
        b.push(9); s(&mut b, "messages"); b.push(8); b.extend_from_slice(&4i32.to_be_bytes());
        for _ in 0..4 { s(&mut b, "{\"text\":\"\"}"); }
        b.push(8); s(&mut b, "color"); s(&mut b, "red");
        b.push(1); s(&mut b, "has_glowing_text"); b.push(0);
        b.push(0);
        b.push(1); s(&mut b, "is_waxed"); b.push(1);
        b.push(0); // end root

        let mut r = Reader::new(&b);
        let nbt = parse_network_nbt(&mut r).unwrap();
        let sign = parse_sign_nbt(&nbt, false);
        assert_eq!(sign.front.messages[0], "Line 1");
        assert_eq!(sign.front.messages[1], "Line 2");
        assert_eq!(sign.front.messages[2], "");
        assert_eq!(sign.front.color, [0, 0, 255]);
        assert!(sign.front.glowing);
        assert_eq!(sign.back.color, [255, 0, 0]);
        assert!(!sign.back.glowing);
        assert!(sign.waxed);
        assert!(!sign.hanging);
    }
}
