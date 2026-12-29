//! Network NBT (unnamed root) reader and Minecraft text-component rendering.

use crate::mc::proto::Reader;
use anyhow::{bail, Result};

#[derive(Debug, Clone)]
pub enum Nbt {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<Nbt>),
    Compound(Vec<(String, Nbt)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Nbt {
    pub fn get(&self, key: &str) -> Option<&Nbt> {
        match self {
            Nbt::Compound(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Nbt::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Nbt::Byte(v) => Some(*v as i64),
            Nbt::Short(v) => Some(*v as i64),
            Nbt::Int(v) => Some(*v as i64),
            Nbt::Long(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        self.as_i64().map(|v| v != 0)
    }
}

/// Parses an anonymous root NBT tag (as used on the network since 1.20.2).
pub fn parse_network_nbt(r: &mut Reader) -> Result<Nbt> {
    let tag = r.u8()?;
    if tag == 0 {
        return Ok(Nbt::Compound(Vec::new()));
    }
    parse_payload(r, tag, 0)
}

/// Skips an anonymous root NBT tag without allocating.
pub fn skip_network_nbt(r: &mut Reader) -> Result<()> {
    let tag = r.u8()?;
    if tag == 0 {
        return Ok(());
    }
    skip_payload(r, tag, 0)
}

fn parse_payload(r: &mut Reader, tag: u8, depth: usize) -> Result<Nbt> {
    if depth > 96 {
        bail!("NBT too deeply nested");
    }
    Ok(match tag {
        1 => Nbt::Byte(r.i8()?),
        2 => Nbt::Short(r.i16()?),
        3 => Nbt::Int(r.i32()?),
        4 => Nbt::Long(r.i64()?),
        5 => Nbt::Float(r.f32()?),
        6 => Nbt::Double(r.f64()?),
        7 => {
            let n = r.i32()?;
            if n < 0 || n > 64 * 1024 * 1024 {
                bail!("bad NBT byte array length {n}");
            }
            Nbt::ByteArray(r.bytes(n as usize)?.to_vec())
        }
        8 => {
            let n = r.u16()? as usize;
            let b = r.bytes(n)?;
            Nbt::String(String::from_utf8_lossy(b).into_owned())
        }
        9 => {
            let elem = r.u8()?;
            let n = r.i32()?;
            if n < 0 || n > 4_000_000 {
                bail!("bad NBT list length {n}");
            }
            let mut items = Vec::with_capacity(n.min(4096) as usize);
            if elem == 0 {
                items.resize(n as usize, Nbt::End);
            } else {
                for _ in 0..n {
                    items.push(parse_payload(r, elem, depth + 1)?);
                }
            }
            Nbt::List(items)
        }
        10 => {
            let mut items = Vec::new();
            loop {
                let t = r.u8()?;
                if t == 0 {
                    break;
                }
                let n = r.u16()? as usize;
                let name = String::from_utf8_lossy(r.bytes(n)?).into_owned();
                let val = parse_payload(r, t, depth + 1)?;
                items.push((name, val));
                if items.len() > 500_000 {
                    bail!("NBT compound too large");
                }
            }
            Nbt::Compound(items)
        }
        11 => {
            let n = r.i32()?;
            if n < 0 || n > 16_000_000 {
                bail!("bad NBT int array length {n}");
            }
            let mut v = Vec::with_capacity(n as usize);
            for _ in 0..n {
                v.push(r.i32()?);
            }
            Nbt::IntArray(v)
        }
        12 => {
            let n = r.i32()?;
            if n < 0 || n > 16_000_000 {
                bail!("bad NBT long array length {n}");
            }
            let mut v = Vec::with_capacity(n as usize);
            for _ in 0..n {
                v.push(r.i64()?);
            }
            Nbt::LongArray(v)
        }
        other => bail!("unknown NBT tag type {other}"),
    })
}

fn skip_payload(r: &mut Reader, tag: u8, depth: usize) -> Result<()> {
    if depth > 96 {
        bail!("NBT too deeply nested");
    }
    match tag {
        1 => {
            r.i8()?;
        }
        2 => {
            r.i16()?;
        }
        3 => {
            r.i32()?;
        }
        4 => {
            r.i64()?;
        }
        5 => {
            r.f32()?;
        }
        6 => {
            r.f64()?;
        }
        7 => {
            let n = r.i32()?;
            if n < 0 {
                bail!("bad NBT byte array length");
            }
            r.bytes(n as usize)?;
        }
        8 => {
            let n = r.u16()? as usize;
            r.bytes(n)?;
        }
        9 => {
            let elem = r.u8()?;
            let n = r.i32()?;
            if n < 0 {
                bail!("bad NBT list length");
            }
            for _ in 0..n {
                skip_payload(r, elem, depth + 1)?;
            }
        }
        10 => loop {
            let t = r.u8()?;
            if t == 0 {
                break;
            }
            let n = r.u16()? as usize;
            r.bytes(n)?;
            skip_payload(r, t, depth + 1)?;
        },
        11 => {
            let n = r.i32()?;
            if n < 0 {
                bail!("bad NBT int array length");
            }
            r.bytes(n as usize * 4)?;
        }
        12 => {
            let n = r.i32()?;
            if n < 0 {
                bail!("bad NBT long array length");
            }
            r.bytes(n as usize * 8)?;
        }
        other => bail!("unknown NBT tag type {other}"),
    }
    Ok(())
}

/// Extracts plain text from a Minecraft text component (NBT form).
pub fn component_text(nbt: &Nbt) -> String {
    let mut out = String::new();
    write_component(nbt, &mut out, 0);
    out
}

fn write_component(nbt: &Nbt, out: &mut String, depth: usize) {
    if depth > 24 {
        return;
    }
    match nbt {
        Nbt::String(s) => out.push_str(s),
        Nbt::List(items) => {
            for it in items {
                write_component(it, out, depth + 1);
            }
        }
        Nbt::Compound(_) => {
            if let Some(t) = nbt.get("text").and_then(|v| v.as_str()) {
                out.push_str(t);
            } else if let Some(t) = nbt.get("translate").and_then(|v| v.as_str()) {
                // Lightweight translation handling for common chat/system strings. Unknown keys fall
                // back to their arguments (or a humanised key) instead of raw translation tokens.
                let mut args: Vec<String> = Vec::new();
                if let Some(Nbt::List(items)) = nbt.get("with") {
                    for it in items {
                        let mut s = String::new();
                        write_component(it, &mut s, depth + 1);
                        args.push(s);
                    }
                } else if let Some(w) = nbt.get("with") {
                    let mut s = String::new();
                    write_component(w, &mut s, depth + 1);
                    args.push(s);
                }
                let get = |i: usize| args.get(i).cloned().unwrap_or_default();
                match t {
                    "chat.type.text" | "chat.type.text.narrate" => {
                        out.push('<');
                        out.push_str(&get(0));
                        out.push_str("> ");
                        out.push_str(&get(1));
                    }
                    "chat.type.admin" => {
                        out.push('[');
                        out.push_str(&get(0));
                        out.push_str(": ");
                        out.push_str(&get(1));
                        out.push(']');
                    }
                    "chat.type.emote" => {
                        out.push_str("* ");
                        out.push_str(&get(0));
                        out.push(' ');
                        out.push_str(&get(1));
                    }
                    "multiplayer.player.joined" => {
                        out.push_str(&get(0));
                        out.push_str(" joined the game");
                    }
                    "multiplayer.player.left" => {
                        out.push_str(&get(0));
                        out.push_str(" left the game");
                    }
                    "chat.square_brackets" => {
                        out.push('[');
                        out.push_str(&get(0));
                        out.push(']');
                    }
                    "commands.weather.set.clear" => out.push_str("Set the weather to clear"),
                    "commands.weather.set.rain" => out.push_str("Set the weather to rain"),
                    "commands.weather.set.thunder" => out.push_str("Set the weather to rain & thunder"),
                    "commands.time.set" => {
                        out.push_str("Set the time to ");
                        out.push_str(&get(0));
                    }
                    "commands.give.success.single" => {
                        out.push_str("Gave ");
                        out.push_str(&get(0));
                        out.push(' ');
                        out.push_str(&get(1));
                        out.push_str(" to ");
                        out.push_str(&get(2));
                    }
                    "commands.clear.success.single" => {
                        out.push_str("Removed ");
                        out.push_str(&get(0));
                        out.push_str(" item(s) from ");
                        out.push_str(&get(1));
                    }
                    "commands.tp.success.coordinates" => {
                        out.push_str("Teleported ");
                        out.push_str(&get(0));
                        out.push_str(" to ");
                        for (i, a) in args.iter().enumerate().skip(1) {
                            if i > 1 { out.push_str(", "); }
                            out.push_str(a);
                        }
                    }
                    _ => {
                        if !args.is_empty() {
                            // Join arguments on a single line for compact chat output.
                            for (i, a) in args.iter().enumerate() {
                                if i > 0 { out.push(' '); }
                                out.push_str(a);
                            }
                        } else {
                            let human = t.rsplit('.').next().unwrap_or(t).replace('_', " ");
                            out.push_str(&human);
                        }
                    }
                }
            } else if let Some(contents) = nbt.get("extra") {
                // fallthrough to extra
                let _ = contents;
            }
            if let Some(extra) = nbt.get("extra") {
                write_component(extra, out, depth + 1);
            }
        }
        _ => {}
    }
}
