#![allow(dead_code)]
mod app;
mod audio;
mod game;
mod hybrid;
mod keys;
mod launcher;
mod local;
mod math;
mod mc;
mod nbt;
mod perf;
mod recipes;
mod render;
mod simd;
mod ui;
mod update;
mod world;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Reads `RUSTCRAFT_<name>`, falling back to the legacy `FERRITE_<name>` environment variable.
pub fn env_var(name: &str) -> Option<String> {
    std::env::var(format!("RUSTCRAFT_{name}"))
        .ok()
        .or_else(|| std::env::var(format!("FERRITE_{name}")).ok())
}

fn find_client_jar(explicit: Option<&str>, data_dir: Option<&std::path::Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Some(p) = env_var("MC_JAR") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    // Jar downloaded by the built-in launcher/setup screen (cached in the data directory).
    if let Some(dd) = data_dir {
        candidates.push(launcher::client_jar_path(dd));
    }
    candidates.push(PathBuf::from("assets/minecraft-client.jar"));
    // also relative to the executable's folder (for dist packaging)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets/minecraft-client.jar"));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("assets/minecraft-client.jar"));
            }
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        candidates.push(PathBuf::from(&home).join(".gradle/caches/fabric-loom/1.21.1/minecraft-client.jar"));
        candidates.push(PathBuf::from(&home).join(".gradle/caches/fabric-loom/assets/minecraft-1.21.1-client.jar"));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        candidates.push(PathBuf::from(&appdata).join(".minecraft/versions/1.21.1/1.21.1.jar"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn print_help() {
    println!(
        "RustCraft - a native Rust client for Minecraft: Java Edition 1.21.1\n\n\
USAGE:\n  rustcraft [OPTIONS]\n\n\
OPTIONS:\n  --client-jar <PATH>     Path to a vanilla 1.21.1 client jar (assets are read from it)\n  --data-dir <PATH>       Where settings and servers.json are stored\n  --username <NAME>       Offline-mode username (default: RustCraft)\n  --connect <HOST:PORT>   Join a server immediately after startup\n  --world <NAME>          Open (or create) a singleplayer world and play it\n  --width <PX> --height <PX>  Initial window size (default 1280x800)\n  --debug                 Open with the detailed F3 optimizer overlay\n  --perf                  Open the Performance tab once in-game\n  --quit-after <SECONDS>  Exit automatically (useful for smoke tests)\n  --ping <HOST:PORT>      Print a server-list ping and exit\n  --probe <HOST:PORT>     Log in, dump packet statistics for 6s, and exit\n  --probe-game <HOST:PORT> Run the full client logic for 9s without a window\n  --assets-test           Verify the client jar / texture atlas / model baker\n  --download-assets       Download the official Minecraft 1.21.1 client jar from Mojang and exit\n  --check-update          Check GitHub for a newer RustCraft release and exit\n  --no-update             Skip the automatic update check for this launch\n  --update-feed <URL>     Override the release feed URL (testing)\n  -h, --help              Show this help\n\n\
ONLINE-MODE SERVERS:\n  Set RUSTCRAFT_ACCESS_TOKEN and RUSTCRAFT_UUID (32 hex chars, no dashes) in the environment.\n\n\
VANILLA ASSETS:\n  RustCraft reads textures, models, language files and HUD sprites from the official\n  Minecraft 1.21.1 client jar. If no jar is installed, the built-in setup screen offers to\n  download it from Mojang automatically. --download-assets fetches it without opening the\n  app, and --client-jar <PATH> uses an existing jar."
    );
}

struct Cli {
    jar: Option<String>,
    data_dir: Option<String>,
    username: Option<String>,
    connect: Option<String>,
    world: Option<String>,
    width: u32,
    height: u32,
    debug: bool,
    perf: bool,
    no_update: bool,
    quit_after: Option<f32>,
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args: Vec<String> = std::env::args().collect();
    let mut cli = Cli {
        jar: None,
        data_dir: None,
        username: None,
        connect: None,
        world: None,
        width: 1280,
        height: 800,
        debug: false,
        perf: false,
        no_update: false,
        quit_after: None,
    };
    let mut check_update = false;
    let mut assets_test_flag = false;
    let mut download_assets = false;
    let mut i = 1;
    // Early non-GUI helpers first
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_help();
                return;
            }
            "--client-jar" => {
                cli.jar = args.get(i + 1).cloned();
                i += 2;
            }
            "--data-dir" => {
                cli.data_dir = args.get(i + 1).cloned();
                i += 2;
            }
            "--username" => {
                cli.username = args.get(i + 1).cloned();
                i += 2;
            }
            "--connect" => {
                cli.connect = args.get(i + 1).cloned();
                i += 2;
            }
            "--world" => {
                cli.world = Some(args.get(i + 1).cloned().unwrap_or_else(|| "New World".into()));
                i += 2;
            }
            "--width" => {
                cli.width = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(1280);
                i += 2;
            }
            "--height" => {
                cli.height = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(800);
                i += 2;
            }
            "--debug" => {
                cli.debug = true;
                i += 1;
            }
            "--perf" => {
                cli.perf = true;
                i += 1;
            }
            "--quit-after" => {
                cli.quit_after = args.get(i + 1).and_then(|s| s.parse().ok());
                i += 2;
            }
            "--no-update" => {
                cli.no_update = true;
                i += 1;
            }
            "--check-update" => {
                check_update = true;
                i += 1;
            }
            "--update-feed" => {
                if let Some(u) = args.get(i + 1) {
                    std::env::set_var("RUSTCRAFT_UPDATE_FEED", u);
                }
                i += 2;
            }
            "--ping" => {
                let addr = args.get(i + 1).cloned().unwrap_or_else(|| "127.0.0.1:25565".into());
                match mc::status::ping_server(&addr) {
                    Ok(st) => println!("{st:?}"),
                    Err(e) => eprintln!("ping failed: {e:#}"),
                }
                return;
            }
            "--probe" => {
                probe_net(&args, i);
                return;
            }
            "--probe-game" => {
                probe_game(&args, i, cli.jar.as_deref());
                return;
            }
            "--assets-test" => {
                assets_test_flag = true;
                i += 1;
            }
            "--download-assets" => {
                download_assets = true;
                i += 1;
            }
            other => {
                eprintln!("unknown argument: {other} (try --help)");
                return;
            }
        }
    }

    let data_dir = cli.data_dir.clone().map(PathBuf::from).unwrap_or_else(ui::data_dir);
    if check_update {
        std::process::exit(update::cli_check());
    }
    if download_assets {
        std::process::exit(launcher::cli_download(&data_dir));
    }
    if assets_test_flag {
        std::process::exit(assets_test(cli.jar.as_deref(), &data_dir));
    }
    let registry = match world::registry::Registry::load() {
        Ok(r) => Arc::new(r),
        Err(e) => {
            eprintln!("failed to load embedded 1.21.1 registry: {e:#}");
            return;
        }
    };
    // Locate an installed 1.21.1 client jar. When none is found (or it cannot be read), start
    // the GUI in setup/launcher mode so the user can download the official jar from Mojang.
    let mut setup_error: Option<String> = None;
    let assets: Option<Arc<world::assets::Assets>> = match find_client_jar(cli.jar.as_deref(), Some(&data_dir)) {
        Some(jar) => {
            eprintln!("Loading vanilla 1.21.1 assets from {}", jar.display());
            match world::assets::Assets::load(&jar, &registry) {
                Ok(a) => Some(Arc::new(a)),
                Err(e) => {
                    let msg = format!("Could not read vanilla assets from {}: {e:#}", jar.display());
                    eprintln!("{msg}");
                    setup_error = Some(msg);
                    None
                }
            }
        }
        None => {
            eprintln!("Minecraft 1.21.1 client jar not found - opening the built-in setup screen to download it from Mojang.");
            None
        }
    };
    let mut settings = ui::load_settings(&data_dir).unwrap_or_default();
    if let Some(u) = cli.username.clone().or_else(|| env_var("USERNAME")) {
        let clean = crate::perf::sanitize_username(&u);
        if !clean.is_empty() {
            settings.username = clean;
        }
    }
    let opts = app::AppOptions {
        width: cli.width,
        height: cli.height,
        autoconnect: cli.connect.clone(),
        world: cli.world.clone(),
        start_debug: cli.debug,
        open_perf: cli.perf,
        no_update_check: cli.no_update,
        quit_after: cli.quit_after,
        setup_error,
    };
    let app = app::App::new(registry, assets, settings, data_dir, opts);
    app::run(app);
}

fn probe_net(args: &[String], i: usize) {
    let address = args.get(i + 1).cloned().unwrap_or_else(|| "127.0.0.1:25565".into());
    let username = args.get(i + 2).cloned().or_else(|| env_var("USERNAME")).unwrap_or_else(|| "RustCraft".into());
    let handle = mc::client::spawn_connect(mc::client::ConnectOptions {
        address: address.clone(),
        username,
        access_token: env_var("ACCESS_TOKEN"),
        uuid: env_var("UUID"),
        view_distance: 6,
        brand: "RustCraft".into(),
    });
    let mut counts: BTreeMap<i32, usize> = BTreeMap::new();
    let start = std::time::Instant::now();
    loop {
        if start.elapsed().as_secs() >= 6 {
            break;
        }
        match handle.evt_rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(mc::client::NetEvent::Progress(p)) => println!("[progress] {p}"),
            Ok(mc::client::NetEvent::Joined(j)) => println!("[joined] {} {} game_mode={} view={} y={} h={}", j.username, j.dimension_name, j.game_mode, j.view_distance, j.min_y, j.height),
            Ok(mc::client::NetEvent::PlayPacket { id, .. }) => {
                *counts.entry(id).or_default() += 1;
            }
            Ok(mc::client::NetEvent::Disconnected(r)) => {
                println!("[disconnected] {r}");
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    for (id, n) in counts {
        println!("  {id:#04x}: {n}");
    }
    let _ = handle.cmd_tx.send(mc::client::NetCommand::Close);
}

fn probe_game(args: &[String], i: usize, explicit_jar: Option<&str>) {
    let address = args.get(i + 1).cloned().unwrap_or_else(|| "127.0.0.1:25565".into());
    let username = args.get(i + 2).cloned().or_else(|| env_var("USERNAME")).unwrap_or_else(|| "RustCraft".into());
    let reg = Arc::new(world::registry::Registry::load().expect("registry"));
    let jar = match find_client_jar(explicit_jar, None) {
        Some(p) => p,
        None => {
            eprintln!("client jar not found (run --download-assets or pass --client-jar <path>)");
            return;
        }
    };
    let assets = Arc::new(world::assets::Assets::load(&jar, &reg).expect("assets"));
    let bridge = Arc::new(std::sync::Mutex::new(render::RenderBridge::default()));
    let mut settings = perf::Settings::default();
    settings.username = username;
    settings.base_render_distance = 6;
    let mut game = game::Game::new(reg, assets, settings, bridge);
    game.connect(&address);
    let start = Instant::now();
    let mut last_print = Instant::now();
    while start.elapsed().as_secs_f32() < 10.0 {
        game.update(0.05, false);
        std::thread::sleep(std::time::Duration::from_millis(20));
        if last_print.elapsed().as_secs_f32() > 2.0 {
            last_print = Instant::now();
            let state = match &game.state {
                game::SessionState::Connecting { progress, .. } => format!("connecting: {progress}"),
                game::SessionState::InGame => "in-game".into(),
                game::SessionState::Disconnected => format!("disconnected ({:?}/{:?})", game.last_error, game.disconnected_reason),
            };
            println!(
                "[{:.1}s] {} | recv={} stored={} gpu={} ready={} dropped={} player={:?} spawned={} target={:?} fps_hint={:.0}",
                start.elapsed().as_secs_f32(),
                state,
                game.chunks_received,
                game.chunks.len(),
                game.gpu_versions.len(),
                game.ready_uploads.len(),
                game.chunks_received.saturating_sub(game.chunks.len()),
                game.player.pos.to_array(),
                game.player.spawned,
                game.target.map(|t| (t.x, t.y, t.z, t.face)),
                game.perf.fps,
            );
            for c in game.chat.iter().rev().take(2).rev() {
                if !c.text.starts_with("Connected to") {
                    println!("    chat: {}", c.text);
                }
            }
        }
    }
    println!("hotbar: {:?}", game.hotbar.iter().map(|h| h.as_ref().map(|i| i.item.clone())).collect::<Vec<_>>());
    println!("outline: {:?}", game.target_outline().is_some());
    println!("remote players: {}", game.remote_players.len());
    game.disconnect_silent();
}

fn assets_test(explicit_jar: Option<&str>, data_dir: &std::path::Path) -> i32 {
    let reg = match world::registry::Registry::load() {
        Ok(r) => Arc::new(r),
        Err(e) => {
            eprintln!("registry: {e:#}");
            return 1;
        }
    };
    let jar = match find_client_jar(explicit_jar, Some(data_dir)) {
        Some(p) => p,
        None => {
            eprintln!("client jar not found (run --download-assets or pass --client-jar <path>)");
            return 1;
        }
    };
    let t = std::time::Instant::now();
    let assets = match world::assets::Assets::load(&jar, &reg) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("assets: {e:#}");
            return 1;
        }
    };
    println!("assets loaded in {:?}: {} texture tiles, {} blockstates, {} models, {}", t.elapsed(), assets.layer_paths.len(), assets.blockstates.len(), assets.models.len(), jar.display());
    for test in ["grass_block", "stone", "oak_log", "oak_stairs", "oak_leaves", "glass", "poppy", "torch", "water", "oak_fence", "red_bed", "chest", "sandstone", "bricks"] {
        for s in 0..reg.max_state_id() {
            if reg.state_name(s) == test {
                let m = assets.state_model(s, &reg);
                println!("{test} state {s}: {} quads opaque={} full={} water={} cross={} emissive={}", m.quads.len(), m.is_opaque, m.is_full_cube, m.is_water, m.is_cross, m.emissive);
                break;
            }
        }
    }
    0
}

use std::time::Instant;
