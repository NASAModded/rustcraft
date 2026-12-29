//! Server list ping (status) implementation and MOTD text flattening.

use crate::mc::proto::{read_varint_from_slice, write_varint, Reader, Writer, PROTOCOL_VERSION};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct ServerStatus {
    pub version_name: String,
    pub protocol: i32,
    pub players_online: i32,
    pub players_max: i32,
    pub description: String,
    pub latency_ms: u32,
    pub favicon: Option<String>,
    pub enforces_secure_chat: bool,
}

pub fn parse_address(input: &str, default_port: u16) -> Result<(String, u16)> {
    let s = input.trim();
    if s.is_empty() {
        bail!("empty server address");
    }
    if let Some(rest) = s.strip_prefix('[') {
        // [ipv6]:port
        if let Some((host, tail)) = rest.split_once(']') {
            let port = match tail.strip_prefix(':') {
                Some(p) => p.parse::<u16>().context("invalid port")?,
                None => default_port,
            };
            return Ok((host.to_string(), port));
        }
    }
    if s.matches(':').count() == 1 {
        let (h, p) = s.rsplit_once(':').unwrap();
        if let Ok(port) = p.parse::<u16>() {
            return Ok((h.to_string(), port));
        }
    }
    Ok((s.to_string(), default_port))
}

fn read_varint_stream(s: &mut TcpStream) -> Result<i32> {
    let mut val: u32 = 0;
    for i in 0..5 {
        let mut b = [0u8; 1];
        s.read_exact(&mut b)?;
        val |= ((b[0] & 0x7f) as u32) << (7 * i);
        if b[0] & 0x80 == 0 {
            return Ok(val as i32);
        }
    }
    bail!("varint too long")
}

fn write_packet(s: &mut TcpStream, id: i32, payload: &[u8]) -> Result<()> {
    let mut body = Vec::new();
    write_varint(&mut body, id);
    body.extend_from_slice(payload);
    let mut frame = Vec::new();
    write_varint(&mut frame, body.len() as i32);
    frame.extend_from_slice(&body);
    s.write_all(&frame)?;
    Ok(())
}

fn read_packet(s: &mut TcpStream) -> Result<Vec<u8>> {
    let len = read_varint_stream(s)?;
    if len <= 0 || len > 2_097_152 {
        bail!("invalid status packet length {len}");
    }
    let mut body = vec![0u8; len as usize];
    s.read_exact(&mut body)?;
    Ok(body)
}

pub fn ping_server(address: &str) -> Result<ServerStatus> {
    ping_server_timeout(address, Duration::from_secs(4))
}

pub fn ping_server_timeout(address: &str, timeout: Duration) -> Result<ServerStatus> {
    let (host, port) = parse_address(address, 25565)?;
    let sock = format!("{host}:{port}")
        .to_socket_addrs()
        .with_context(|| format!("could not resolve {host}"))?
        .next()
        .ok_or_else(|| anyhow!("no address for {host}"))?;
    let mut s = TcpStream::connect_timeout(&sock, timeout)
        .with_context(|| format!("could not connect to {host}:{port}"))?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.set_nodelay(true)?;

    let mut hs = Writer::new();
    hs.varint(PROTOCOL_VERSION)
        .string(&host)
        .u16(port)
        .varint(1);
    write_packet(&mut s, 0x00, &hs.into_inner())?;
    write_packet(&mut s, 0x00, &[])?;

    let start = Instant::now();
    let response = read_packet(&mut s)?;
    let mut r = Reader::new(&response);
    let id = r.varint()?;
    if id != 0x00 {
        bail!("unexpected status packet id {id:#x}");
    }
    let json = r.string()?;
    let v: Value = serde_json::from_str(&json).context("invalid status JSON")?;

    let mut st = ServerStatus {
        version_name: v
            .pointer("/version/name")
            .and_then(|x| x.as_str())
            .unwrap_or("?")
            .to_string(),
        protocol: v
            .pointer("/version/protocol")
            .and_then(|x| x.as_i64())
            .unwrap_or(0) as i32,
        players_online: v
            .pointer("/players/online")
            .and_then(|x| x.as_i64())
            .unwrap_or(0) as i32,
        players_max: v
            .pointer("/players/max")
            .and_then(|x| x.as_i64())
            .unwrap_or(0) as i32,
        description: v
            .get("description")
            .map(flatten_motd)
            .unwrap_or_default(),
        latency_ms: 0,
        favicon: v.get("favicon").and_then(|x| x.as_str()).map(str::to_string),
        enforces_secure_chat: v
            .get("enforcesSecureChat")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
    };

    // ping/pong for latency
    let mut payload = Vec::new();
    payload.extend_from_slice(&(start.elapsed().as_millis() as i64).to_be_bytes());
    write_packet(&mut s, 0x01, &payload)?;
    let pong = read_packet(&mut s)?;
    let _ = pong;
    st.latency_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
    Ok(st)
}

fn flatten_motd(v: &Value) -> String {
    match v {
        Value::String(s) => {
            // description may itself contain legacy formatting codes
            strip_legacy_codes(s)
        }
        Value::Array(items) => items.iter().map(flatten_motd).collect::<Vec<_>>().join(""),
        Value::Object(map) => {
            let mut out = String::new();
            if let Some(t) = map.get("text").and_then(|x| x.as_str()) {
                out.push_str(&strip_legacy_codes(t));
            }
            if let Some(extra) = map.get("extra").and_then(|x| x.as_array()) {
                for e in extra {
                    out.push_str(&flatten_motd(e));
                }
            }
            out
        }
        _ => String::new(),
    }
}

pub fn strip_legacy_codes(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{00a7}' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Strip Minecraft formatting codes from text (\u{00a7}x).
pub fn strip_formatting(s: &str) -> String {
    strip_legacy_codes(s)
}

#[allow(dead_code)]
fn _unused(_: &[u8]) -> Option<(i32, usize)> {
    read_varint_from_slice(&[])
}
