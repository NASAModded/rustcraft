//! Real Minecraft Java 1.21.1 network connection: login, encryption, compression,
//! configuration state, and the play-state reader/writer pipeline.

use crate::mc::crypto::{minecraft_server_hash, mojang_join, offline_uuid, random_bytes, Cfb8};
use crate::mc::ids::*;
use crate::mc::proto::{read_varint_from_slice, unpack_block_pos, uuid_from_str, Reader, Writer};
use crate::nbt::{component_text, parse_network_nbt, skip_network_nbt};
use anyhow::{anyhow, bail, Context, Result};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ConnectOptions {
    pub address: String,
    pub username: String,
    pub access_token: Option<String>,
    pub uuid: Option<String>,
    pub view_distance: u8,
    pub brand: String,
}

#[derive(Debug, Clone, Default)]
pub struct DimType {
    pub min_y: i32,
    pub height: i32,
}

#[derive(Debug, Clone)]
pub struct JoinInfo {
    pub entity_id: i32,
    pub hardcore: bool,
    pub worlds: Vec<String>,
    pub max_players: i32,
    pub view_distance: i32,
    pub simulation_distance: i32,
    pub reduced_debug: bool,
    pub dimension_type_id: i32,
    pub dimension_name: String,
    pub hashed_seed: i64,
    pub game_mode: u8,
    pub prev_game_mode: i8,
    pub is_debug: bool,
    pub is_flat: bool,
    pub portal_cooldown: i32,
    pub enforces_secure_chat: bool,
    pub min_y: i32,
    pub height: i32,
    pub uuid: u128,
    pub username: String,
    /// Sound-event registry names indexed by network id (for `sound_effect` packets).
    pub sound_events: Vec<String>,
    /// Resource packs pushed during configuration: (download URL, SHA-1 hash).
    pub resource_packs: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub enum NetEvent {
    Progress(String),
    Joined(Box<JoinInfo>),
    PlayPacket { id: i32, data: Vec<u8> },
    Disconnected(String),
}

#[derive(Debug, Clone)]
pub enum NetCommand {
    Packet { id: i32, payload: Vec<u8> },
    Close,
}

pub fn anon_nbt_text(data: &[u8]) -> String {
    let mut r = Reader::new(data);
    match parse_network_nbt(&mut r) {
        Ok(n) => component_text(&n),
        Err(_) => String::from_utf8_lossy(data).into_owned(),
    }
}

fn json_component_text(json: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(v) => flatten_json_component(&v),
        Err(_) => json.to_string(),
    }
}

fn flatten_json_component(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => crate::mc::status::strip_legacy_codes(s),
        serde_json::Value::Array(a) => a.iter().map(flatten_json_component).collect::<Vec<_>>().join(""),
        serde_json::Value::Object(m) => {
            let mut out = String::new();
            if let Some(t) = m.get("text").and_then(|x| x.as_str()) {
                out.push_str(&crate::mc::status::strip_legacy_codes(t));
            } else if let Some(t) = m.get("translate").and_then(|x| x.as_str()) {
                out.push_str(t);
            }
            if let Some(extra) = m.get("extra").and_then(|x| x.as_array()) {
                for e in extra {
                    out.push_str(&flatten_json_component(e));
                }
            }
            out
        }
        _ => String::new(),
    }
}

struct Conn {
    stream: TcpStream,
    enc_in: Option<Cfb8>,
    enc_out: Option<Cfb8>,
    threshold: i32,
}

impl Conn {
    fn read_varint_raw(&mut self) -> Result<i32> {
        let mut val: u32 = 0;
        for i in 0..5 {
            let mut b = [0u8; 1];
            self.stream.read_exact(&mut b).context("connection closed")?;
            if let Some(c) = self.enc_in.as_mut() {
                c.decrypt(&mut b);
            }
            val |= ((b[0] & 0x7f) as u32) << (7 * i);
            if b[0] & 0x80 == 0 {
                return Ok(val as i32);
            }
        }
        bail!("varint too long")
    }

    fn read_packet(&mut self) -> Result<Vec<u8>> {
        let len = self.read_varint_raw()?;
        if len < 0 || len > 8 * 1024 * 1024 {
            bail!("invalid packet length {len}");
        }
        let len = len as usize;
        let mut payload = vec![0u8; len];
        self.stream.read_exact(&mut payload).context("connection closed")?;
        if let Some(c) = self.enc_in.as_mut() {
            c.decrypt(&mut payload);
        }
        if self.threshold >= 0 {
            if payload.is_empty() {
                bail!("empty compressed frame");
            }
            let (data_len, n) = read_varint_from_slice(&payload).ok_or_else(|| anyhow!("bad data length"))?;
            if data_len == 0 {
                Ok(payload[n..].to_vec())
            } else {
                if data_len < 0 || data_len > 8 * 1024 * 1024 {
                    bail!("invalid uncompressed length {data_len}");
                }
                let mut out = Vec::with_capacity(data_len as usize);
                ZlibDecoder::new(&payload[n..])
                    .read_to_end(&mut out)
                    .context("zlib decompress failed")?;
                Ok(out)
            }
        } else {
            Ok(payload)
        }
    }

    fn write_packet(&mut self, id: i32, data: &[u8]) -> Result<()> {
        let mut body = Writer::with_id(id);
        body.bytes(data);
        let body = body.into_inner();
        let mut frame = Vec::with_capacity(body.len() + 16);
        if self.threshold >= 0 {
            if body.len() >= self.threshold as usize {
                let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&body)?;
                let comp = enc.finish()?;
                let mut payload = Writer::new();
                payload.varint(body.len() as i32);
                payload.bytes(&comp);
                let payload = payload.into_inner();
                crate::mc::proto::write_varint(&mut frame, payload.len() as i32);
                frame.extend_from_slice(&payload);
            } else {
                let mut payload = Writer::new();
                payload.varint(0);
                payload.bytes(&body);
                let payload = payload.into_inner();
                crate::mc::proto::write_varint(&mut frame, payload.len() as i32);
                frame.extend_from_slice(&payload);
            }
        } else {
            crate::mc::proto::write_varint(&mut frame, body.len() as i32);
            frame.extend_from_slice(&body);
        }
        if let Some(c) = self.enc_out.as_mut() {
            c.encrypt(&mut frame);
        }
        self.stream.write_all(&frame).context("write failed")?;
        Ok(())
    }
}

struct PlayReader {
    stream: TcpStream,
    enc_in: Option<Cfb8>,
    threshold: i32,
}

impl PlayReader {
    fn read_varint_raw(&mut self) -> Result<i32> {
        let mut val: u32 = 0;
        for i in 0..5 {
            let mut b = [0u8; 1];
            self.stream.read_exact(&mut b).context("connection closed")?;
            if let Some(c) = self.enc_in.as_mut() {
                c.decrypt(&mut b);
            }
            val |= ((b[0] & 0x7f) as u32) << (7 * i);
            if b[0] & 0x80 == 0 {
                return Ok(val as i32);
            }
        }
        bail!("varint too long")
    }
    fn read_packet(&mut self) -> Result<Vec<u8>> {
        let len = self.read_varint_raw()?;
        if len < 0 || len > 8 * 1024 * 1024 {
            bail!("invalid packet length {len}");
        }
        let mut payload = vec![0u8; len as usize];
        self.stream.read_exact(&mut payload).context("connection closed")?;
        if let Some(c) = self.enc_in.as_mut() {
            c.decrypt(&mut payload);
        }
        if self.threshold >= 0 {
            let (data_len, n) = read_varint_from_slice(&payload).ok_or_else(|| anyhow!("bad data length"))?;
            if data_len == 0 {
                Ok(payload[n..].to_vec())
            } else {
                let mut out = Vec::with_capacity(data_len.max(0) as usize);
                ZlibDecoder::new(&payload[n..]).read_to_end(&mut out)?;
                Ok(out)
            }
        } else {
            Ok(payload)
        }
    }
}

struct PlayWriter {
    stream: TcpStream,
    enc_out: Option<Cfb8>,
    threshold: i32,
}

impl PlayWriter {
    fn write_packet(&mut self, id: i32, data: &[u8]) -> Result<()> {
        let mut body = Writer::with_id(id);
        body.bytes(data);
        let body = body.into_inner();
        let mut frame = Vec::with_capacity(body.len() + 16);
        if self.threshold >= 0 {
            if body.len() >= self.threshold as usize {
                let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&body)?;
                let comp = enc.finish()?;
                let mut payload = Writer::new();
                payload.varint(body.len() as i32);
                payload.bytes(&comp);
                let payload = payload.into_inner();
                crate::mc::proto::write_varint(&mut frame, payload.len() as i32);
                frame.extend_from_slice(&payload);
            } else {
                let mut payload = Writer::new();
                payload.varint(0);
                payload.bytes(&body);
                let payload = payload.into_inner();
                crate::mc::proto::write_varint(&mut frame, payload.len() as i32);
                frame.extend_from_slice(&payload);
            }
        } else {
            crate::mc::proto::write_varint(&mut frame, body.len() as i32);
            frame.extend_from_slice(&body);
        }
        if let Some(c) = self.enc_out.as_mut() {
            c.encrypt(&mut frame);
        }
        self.stream.write_all(&frame)?;
        Ok(())
    }
}

pub struct NetHandle {
    pub cmd_tx: Sender<NetCommand>,
    pub evt_rx: Receiver<NetEvent>,
}

pub fn spawn_connect(opts: ConnectOptions) -> NetHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<NetCommand>();
    let (evt_tx, evt_rx) = mpsc::channel::<NetEvent>();
    let cmd_tx_reader = cmd_tx.clone();
    std::thread::Builder::new()
        .name("rustcraft-net".into())
        .spawn(move || {
            let evt_on_err = evt_tx.clone();
            if let Err(e) = run_connection(opts, cmd_rx, cmd_tx_reader, evt_tx) {
                let _ = evt_on_err.send(NetEvent::Disconnected(format!("{e:#}")));
            }
        })
        .expect("spawn net thread");
    NetHandle { cmd_tx, evt_rx }
}

fn pack_client_information(view_distance: u8) -> Vec<u8> {
    let mut w = Writer::new();
    w.string("en_us")
        .i8(view_distance.min(32) as i8)
        .varint(0) // chat visibility: full
        .bool(true) // chat colors
        .u8(0x7f) // skin parts
        .varint(1) // main hand: right
        .bool(false) // text filtering
        .bool(true); // allow server listings
    w.into_inner()
}

fn pack_brand(brand: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.string("minecraft:brand").string(brand);
    w.into_inner()
}

fn run_connection(
    opts: ConnectOptions,
    cmd_rx: Receiver<NetCommand>,
    cmd_tx_for_reader: Sender<NetCommand>,
    evt_tx: Sender<NetEvent>,
) -> Result<()> {
    let progress = |s: &str| {
        let _ = evt_tx.send(NetEvent::Progress(s.to_string()));
    };
    let (host, port) = crate::mc::status::parse_address(&opts.address, 25565)?;
    progress("Resolving server address...");
    let sock_addr = format!("{host}:{port}")
        .to_socket_addrs()
        .with_context(|| format!("could not resolve {host}"))?
        .next()
        .ok_or_else(|| anyhow!("no address found for {host}"))?;
    progress(&format!("Connecting to {host}:{port}..."));
    let stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(10))
        .with_context(|| format!("could not connect to {host}:{port}"))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(25)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    let mut conn = Conn {
        stream,
        enc_in: None,
        enc_out: None,
        threshold: -1,
    };

    let username = opts.username.trim().to_string();
    if username.is_empty() || username.len() > 16 {
        bail!("username must be 1-16 characters");
    }
    let uuid = match opts.uuid.as_deref() {
        Some(s) if !s.is_empty() => uuid_from_str(s).with_context(|| "invalid account UUID")?,
        _ => offline_uuid(&username),
    };
    let token = opts
        .access_token
        .clone()
        .filter(|s| !s.trim().is_empty());

    // Handshake (next state = 2, login)
    let mut hs = Writer::new();
    hs.varint(crate::mc::proto::PROTOCOL_VERSION)
        .string(&host)
        .u16(port)
        .varint(2);
    conn.write_packet(0x00, &hs.into_inner())?;

    // Login start
    let mut ls = Writer::new();
    ls.string(&username).uuid(uuid);
    conn.write_packet(login_c2s::HELLO, &ls.into_inner())?;

    // Login state
    let mut profile_name = username.clone();
    let mut profile_uuid = uuid;
    let mut server_public_key: Option<Vec<u8>> = None;
    progress("Logging in...");
    loop {
        let pkt = conn.read_packet().context("login: connection closed")?;
        let mut r = Reader::new(&pkt);
        let id = r.varint()?;
        match id {
            login_s2c::DISCONNECT => {
                let reason = r.string().unwrap_or_default();
                bail!("Login rejected: {}", json_component_text(&reason));
            }
            login_s2c::HELLO => {
                let server_id = r.string()?;
                let public_key = r.byte_array()?;
                let nonce = r.byte_array()?;
                let needs_auth = r.bool()?;
                progress("Encrypting connection...");
                let secret_vec = random_bytes(16);
                let secret: [u8; 16] = secret_vec.clone().try_into().unwrap();
                if needs_auth {
                    let tok = token.clone().ok_or_else(|| {
                        anyhow!(
                            "This server is online-mode. Set RUSTCRAFT_ACCESS_TOKEN and RUSTCRAFT_UUID (or --access-token/--uuid) to join."
                        )
                    })?;
                    let hash = minecraft_server_hash(&server_id, &secret_vec, &public_key);
                    let profile = profile_uuid.to_be_bytes();
                    let hex = crate::mc::proto::read_uuid_string(profile_uuid).replace('-', "");
                    let _ = profile;
                    mojang_join(&tok, &hex, &hash).context("Mojang session authentication")?;
                    progress("Authenticated with Mojang session server.");
                }
                let enc_secret = crate::mc::crypto::rsa_encrypt_pkcs1(&public_key, &secret_vec)?;
                let enc_nonce = crate::mc::crypto::rsa_encrypt_pkcs1(&public_key, &nonce)?;
                let mut w = Writer::new();
                w.varint(enc_secret.len() as i32).bytes(&enc_secret);
                w.varint(enc_nonce.len() as i32).bytes(&enc_nonce);
                conn.write_packet(login_c2s::KEY, &w.into_inner())?;
                conn.enc_in = Some(Cfb8::new(&secret));
                conn.enc_out = Some(Cfb8::new(&secret));
                server_public_key = Some(public_key);
                let _ = server_public_key;
            }
            login_s2c::COMPRESSION => {
                conn.threshold = r.varint()?;
            }
            login_s2c::SUCCESS => {
                profile_uuid = r.uuid()?;
                profile_name = r.string()?;
                let _ = r.varint()?; // properties
                // login success in 1.21.1 has no trailing bool; remaining bytes are ignored.
                conn.write_packet(login_c2s::LOGIN_ACKNOWLEDGED, &[])?;
                break;
            }
            login_s2c::CUSTOM_QUERY => {
                let msg_id = r.varint()?;
                let _channel = r.string()?;
                let mut w = Writer::new();
                w.varint(msg_id).bool(false);
                conn.write_packet(login_c2s::CUSTOM_QUERY_ANSWER, &w.into_inner())?;
            }
            login_s2c::COOKIE_REQUEST => {
                let key = r.string().unwrap_or_default();
                let mut w = Writer::new();
                w.string(&key).bool(false);
                conn.write_packet(login_c2s::COOKIE_RESPONSE, &w.into_inner())?;
            }
            other => bail!("unexpected login packet {other:#x}"),
        }
    }

    // Configuration state
    progress("Negotiating configuration...");
    conn.write_packet(config_c2s::CLIENT_INFORMATION, &pack_client_information(opts.view_distance))?;
    conn.write_packet(config_c2s::CUSTOM_PAYLOAD, &pack_brand(&opts.brand))?;
    let mut dim_types: Vec<DimType> = Vec::new();
    let mut sound_events: Vec<(i32, String)> = Vec::new();
    let mut config_packs: Vec<(String, String)> = Vec::new();
    loop {
        let pkt = conn.read_packet().context("configuration: connection closed")?;
        let mut r = Reader::new(&pkt);
        let id = r.varint()?;
        match id {
            config_s2c::COOKIE_REQUEST => {
                let key = r.string().unwrap_or_default();
                let mut w = Writer::new();
                w.string(&key).bool(false);
                conn.write_packet(config_c2s::COOKIE_RESPONSE, &w.into_inner())?;
            }
            config_s2c::CUSTOM_PAYLOAD => {
                // server brand etc.
            }
            config_s2c::DISCONNECT => {
                let nbt = parse_network_nbt(&mut r).ok();
                let reason = nbt.map(|n| component_text(&n)).unwrap_or_else(|| "disconnected during configuration".into());
                bail!("Disconnected during configuration: {reason}");
            }
            config_s2c::FINISH_CONFIGURATION => {
                conn.write_packet(config_c2s::FINISH_CONFIGURATION, &[])?;
                break;
            }
            config_s2c::KEEP_ALIVE => {
                let v = r.i64()?;
                let mut w = Writer::new();
                w.i64(v);
                conn.write_packet(config_c2s::KEEP_ALIVE, &w.into_inner())?;
            }
            config_s2c::PING => {
                let v = r.i32()?;
                let mut w = Writer::new();
                w.i32(v);
                conn.write_packet(config_c2s::PONG, &w.into_inner())?;
            }
            config_s2c::REGISTRY_DATA => {
                let registry = r.string()?;
                let count = r.varint()?;
                let want = registry == "minecraft:dimension_type" || registry == "dimension_type";
                let want_sounds = registry == "minecraft:sound_event" || registry == "sound_event";
                log::debug!("registry data: {registry} ({count} entries)");
                for entry_id in 0..count {
                    let key = r.string()?;
                    let has = r.bool()?;
                    if !has {
                        if want_sounds {
                            sound_events.push((entry_id, key));
                        }
                        continue;
                    }
                    if want {
                        let nbt = parse_network_nbt(&mut r)?;
                        let min_y = nbt.get("min_y").and_then(|v| v.as_i64()).unwrap_or(-64) as i32;
                        let height = nbt.get("height").and_then(|v| v.as_i64()).unwrap_or(384) as i32;
                        dim_types.push(DimType { min_y, height });
                    } else {
                        skip_network_nbt(&mut r)?;
                        if want_sounds {
                            sound_events.push((entry_id, key));
                        }
                    }
                }
                if want && dim_types.is_empty() {
                    // no entries with data; keep fallback
                }
            }
            config_s2c::RESOURCE_PACK_PUSH => {
                let uuid = r.uuid()?;
                let url = r.string()?;
                let hash = r.string()?;
                let _required = r.bool().unwrap_or(false);
                if r.bool().unwrap_or(false) {
                    let _ = skip_network_nbt(&mut r);
                }
                // Remember the pack so it can be downloaded and layered over the assets once the
                // join completes; acknowledge now so the server proceeds with configuration.
                config_packs.push((url, hash));
                for result in [3i32, 0i32] {
                    let mut w = Writer::new();
                    w.uuid(uuid).varint(result);
                    conn.write_packet(config_c2s::RESOURCE_PACK, &w.into_inner())?;
                }
            }
            config_s2c::RESOURCE_PACK_POP => {
                config_packs.clear();
            }
            config_s2c::SELECT_KNOWN_PACKS => {
                // Reply with no known packs so the server sends full registry data.
                let mut w = Writer::new();
                w.varint(0);
                conn.write_packet(config_c2s::SELECT_KNOWN_PACKS, &w.into_inner())?;
            }
            config_s2c::UPDATE_ENABLED_FEATURES
            | config_s2c::UPDATE_TAGS
            | config_s2c::RESET_CHAT
            | config_s2c::STORE_COOKIE
            | config_s2c::TRANSFER
            | config_s2c::CUSTOM_REPORT_DETAILS
            | config_s2c::SERVER_LINKS => {}
            other => {
                log::debug!("unhandled configuration packet {other:#x}");
            }
        }
    }

    // Play login
    progress("Joining world...");
    conn.stream.set_read_timeout(Some(Duration::from_secs(25)))?;
    let mut join_info: Option<JoinInfo> = None;
    while join_info.is_none() {
        let pkt = conn.read_packet().context("play login: connection closed")?;
        let mut r = Reader::new(&pkt);
        let id = r.varint()?;
        match id {
            play_s2c::LOGIN => {
                let entity_id = r.i32()?;
                let hardcore = r.bool()?;
                let n_worlds = r.varint()?;
                let mut worlds = Vec::with_capacity(n_worlds as usize);
                for _ in 0..n_worlds {
                    worlds.push(r.string()?);
                }
                let max_players = r.varint()?;
                let view_distance = r.varint()?;
                let simulation_distance = r.varint()?;
                let reduced_debug = r.bool()?;
                let _show_death_screen = r.bool()?;
                let _limited_crafting = r.bool()?;
                let dimension_type_id = r.varint()?;
                let dimension_name = r.string()?;
                let hashed_seed = r.i64()?;
                let game_mode = r.u8()?;
                let prev_game_mode = r.i8()?;
                let is_debug = r.bool()?;
                let is_flat = r.bool()?;
                if r.bool()? {
                    let _death_dim = r.string()?;
                    let _death_pos = r.i64()?;
                }
                let portal_cooldown = r.varint()?;
                let enforces_secure_chat = r.bool()?;
                let dim = dim_types.get(dimension_type_id as usize).cloned().unwrap_or(DimType {
                    min_y: -64,
                    height: 384,
                });
                join_info = Some(JoinInfo {
                    entity_id,
                    hardcore,
                    worlds,
                    max_players,
                    view_distance,
                    simulation_distance,
                    reduced_debug,
                    dimension_type_id,
                    dimension_name,
                    hashed_seed,
                    game_mode,
                    prev_game_mode,
                    is_debug,
                    is_flat,
                    portal_cooldown,
                    enforces_secure_chat,
                    min_y: dim.min_y,
                    height: dim.height,
                    uuid: profile_uuid,
                    username: profile_name.clone(),
                    sound_events: {
                        let max_id = sound_events.iter().map(|(i, _)| *i).max().unwrap_or(-1);
                        let mut table = vec![String::new(); (max_id + 1).max(0) as usize];
                        for (id, name) in &sound_events {
                            if *id >= 0 {
                                table[*id as usize] = name.clone();
                            }
                        }
                        table
                    },
                    resource_packs: std::mem::take(&mut config_packs),
                });
            }
            play_s2c::DISCONNECT => {
                let nbt = parse_network_nbt(&mut r).ok();
                let reason = nbt.map(|n| component_text(&n)).unwrap_or_else(|| "disconnected".into());
                bail!("Disconnected: {reason}");
            }
            play_s2c::KEEP_ALIVE => {
                let v = r.i64()?;
                let mut w = Writer::new();
                w.i64(v);
                conn.write_packet(play_c2s::KEEP_ALIVE, &w.into_inner())?;
            }
            play_s2c::START_CONFIGURATION => {
                // Re-enter configuration is not supported yet.
                bail!("server requested reconfiguration, which RustCraft does not support yet");
            }
            other => {
                log::debug!("packet {other:#x} arrived before login packet");
            }
        }
    }
    let join = join_info.unwrap();
    let _ = evt_tx.send(NetEvent::Joined(Box::new(join)));

    // Split into play reader + play writer.
    conn.stream.set_read_timeout(None)?;
    let read_stream = conn.stream.try_clone()?;
    let shutdown_stream = conn.stream.try_clone()?;
    let reader = PlayReader {
        stream: read_stream,
        enc_in: conn.enc_in.take(),
        threshold: conn.threshold,
    };
    let threshold = conn.threshold;
    let reader_cmd_tx = cmd_tx_for_reader;
    let reader_evt_tx = evt_tx.clone();
    let _ = std::thread::Builder::new()
        .name("rustcraft-play-reader".into())
        .spawn(move || play_reader_loop(reader, reader_cmd_tx, reader_evt_tx, shutdown_stream));

    let mut writer = PlayWriter {
        stream: conn.stream,
        enc_out: conn.enc_out.take(),
        threshold,
    };
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            NetCommand::Packet { id, payload } => {
                if let Err(e) = writer.write_packet(id, &payload) {
                    log::debug!("play write failed: {e:#}");
                    break;
                }
            }
            NetCommand::Close => break,
        }
    }
    let _ = writer.stream.shutdown(Shutdown::Both);
    Ok(())
}

fn play_reader_loop(
    mut reader: PlayReader,
    cmd_tx: Sender<NetCommand>,
    evt_tx: Sender<NetEvent>,
    shutdown_stream: TcpStream,
) {
    let mut secure_chat_packets = 0usize;
    loop {
        let pkt = match reader.read_packet() {
            Ok(p) => p,
            Err(e) => {
                let _ = evt_tx.send(NetEvent::Disconnected(format!("Connection closed: {e:#}")));
                break;
            }
        };
        let mut r = Reader::new(&pkt);
        let id = match r.varint() {
            Ok(id) => id,
            Err(e) => {
                let _ = evt_tx.send(NetEvent::Disconnected(format!("Malformed packet: {e:#}")));
                break;
            }
        };
        match id {
            play_s2c::KEEP_ALIVE => {
                if let Ok(v) = r.i64() {
                    let mut w = Writer::new();
                    w.i64(v);
                    let _ = cmd_tx.send(NetCommand::Packet {
                        id: play_c2s::KEEP_ALIVE,
                        payload: w.into_inner(),
                    });
                }
            }
            play_s2c::PING => {
                if let Ok(v) = r.i32() {
                    let mut w = Writer::new();
                    w.i32(v);
                    let _ = cmd_tx.send(NetCommand::Packet {
                        id: play_c2s::PONG,
                        payload: w.into_inner(),
                    });
                }
            }
            play_s2c::CHUNK_BATCH_START => {
                // Tell the server how many chunks per tick we can absorb.
                let mut w = Writer::new();
                w.f32(12.0);
                let _ = cmd_tx.send(NetCommand::Packet {
                    id: play_c2s::CHUNK_BATCH_RECEIVED,
                    payload: w.into_inner(),
                });
            }
            play_s2c::COOKIE_REQUEST => {
                if let Ok(key) = r.string() {
                    let mut w = Writer::new();
                    w.string(&key).bool(false);
                    let _ = cmd_tx.send(NetCommand::Packet {
                        id: play_c2s::COOKIE_RESPONSE,
                        payload: w.into_inner(),
                    });
                }
            }
            play_s2c::START_CONFIGURATION => {
                log::warn!("server sent 0x75 (start_configuration?); bytes={:02x?}", &pkt[..pkt.len().min(32)]);
                let _ = evt_tx.send(NetEvent::PlayPacket {
                    id,
                    data: r.rest().to_vec(),
                });
            }
            play_s2c::PLAYER_CHAT => {
                secure_chat_packets += 1;
                let _ = secure_chat_packets;
                let _ = evt_tx.send(NetEvent::PlayPacket {
                    id,
                    data: r.rest().to_vec(),
                });
            }
            _ => {
                let _ = evt_tx.send(NetEvent::PlayPacket {
                    id,
                    data: r.rest().to_vec(),
                });
            }
        }
    }
    let _ = shutdown_stream.shutdown(Shutdown::Both);
}

/// Helper for raw block position extraction from payload.
pub fn decode_block_pos(v: i64) -> (i32, i32, i32) {
    unpack_block_pos(v)
}
