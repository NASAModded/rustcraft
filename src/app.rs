//! Window + event loop + egui/wgpu integration for RustCraft.

use crate::game::{Game, InputState, SessionState};
use crate::perf::{Settings};
use crate::render::renderer::install_scene_renderer;
use crate::render::RenderBridge;
use crate::ui::{self, Screen, UiState};
use crate::world::assets::Assets;
use crate::world::registry::Registry;
use egui::ViewportId;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

pub struct AppOptions {
    pub width: u32,
    pub height: u32,
    pub autoconnect: Option<String>,
    pub world: Option<String>,
    pub start_debug: bool,
    pub open_perf: bool,
    pub no_update_check: bool,
    pub quit_after: Option<f32>,
    /// Error shown on the setup/launcher screen when a local client jar exists but could not be read.
    pub setup_error: Option<String>,
}

pub struct App {
    registry: Arc<Registry>,
    /// `None` until the vanilla 1.21.1 client jar has been downloaded (or loaded).
    assets: Option<Arc<Assets>>,
    settings: Settings,
    data_dir: PathBuf,
    bridge: Arc<Mutex<RenderBridge>>,
    game: Option<Game>,
    egui_ctx: egui::Context,
    painter: Option<egui_wgpu::winit::Painter>,
    egui_state: Option<egui_winit::State>,
    ui: Option<UiState>,
    /// Persistent launcher state (first-run setup, startup screen and in-app launcher page).
    launcher: crate::launcher::LauncherState,
    /// True while the full-window launcher is shown in front of the game.
    launcher_open: bool,
    window: Option<Arc<Window>>,
    last_frame: Instant,
    start_time: Instant,
    opts: AppOptions,
    frame_count: u64,
    last_fps_print: Instant,
    vsync_applied: Option<bool>,
    was_dead: bool,
    mods: ModifiersState,
    ctrl_held: bool,
}

impl App {
    pub fn new(registry: Arc<Registry>, assets: Option<Arc<Assets>>, settings: Settings, data_dir: PathBuf, opts: AppOptions) -> Self {
        let egui_ctx = egui::Context::default();
        ui::apply_style(&egui_ctx);
        let bridge = Arc::new(Mutex::new(RenderBridge::default()));
        // Audio is started once the scene is activated (activate_assets builds the live Game),
        // not here: this early instance is replaced before the first frame.
        let game = assets.as_ref().map(|a| Game::new(registry.clone(), a.clone(), settings.clone(), bridge.clone()));
        let launcher = crate::launcher::LauncherState::new(&data_dir, opts.setup_error.clone());
        let launcher_open = assets.is_none();
        Self {
            registry,
            assets,
            settings,
            data_dir,
            bridge,
            game,
            egui_ctx,
            painter: None,
            egui_state: None,
            ui: None,
            launcher,
            launcher_open,
            window: None,
            last_frame: Instant::now(),
            start_time: Instant::now(),
            opts,
            frame_count: 0,
            last_fps_print: Instant::now(),
            vsync_applied: None,
            was_dead: false,
            mods: ModifiersState::empty(),
            ctrl_held: false,
        }
    }

    fn init_runtime(&mut self, window: Arc<Window>) {
        let ctx = self.egui_ctx.clone();
        let config = egui_wgpu::WgpuConfiguration::default();
        let options = egui_wgpu::RendererOptions {
            msaa_samples: 1,
            depth_stencil_format: None,
            dithering: true,
            predictable_texture_filtering: false,
        };
        let mut painter = pollster::block_on(egui_wgpu::winit::Painter::new(ctx.clone(), config, false, options));
        if let Err(e) = pollster::block_on(painter.set_window(ViewportId::ROOT, Some(window.clone()))) {
            eprintln!("Failed to initialise wgpu surface: {e}");
            std::process::exit(1);
        }
        let Some(rs) = painter.render_state() else {
            eprintln!("wgpu render state unavailable");
            std::process::exit(1);
        };
        let egui_state = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            None,
            Some(4096),
        );
        self.painter = Some(painter);
        self.egui_state = Some(egui_state);
        self.window = Some(window);
        self.last_frame = Instant::now();
        self.start_time = Instant::now();
        if let Some(assets) = self.assets.clone() {
            self.activate_assets(assets, &rs);
        } else {
            log::info!("no Minecraft 1.21.1 client jar loaded yet - showing the built-in setup screen");
        }
        self.egui_ctx.request_repaint();
    }

    /// Called once the vanilla assets are available (at startup or after the launcher download):
    /// assembles the scene renderer, the game session and the menu UI.
    fn activate_assets(&mut self, assets: Arc<Assets>, rs: &egui_wgpu::RenderState) {
        install_scene_renderer(rs, &assets);
        let mut game = Game::new(self.registry.clone(), assets.clone(), self.settings.clone(), self.bridge.clone());
        game.enable_audio(&self.data_dir);
        let auto_update = game.settings.auto_update;
        let integrated = matches!(rs.adapter.get_info().device_type, wgpu::DeviceType::IntegratedGpu);
        let mut ui_state = UiState::new(&self.egui_ctx, &assets, &self.data_dir);
        ui_state.integrated_gpu = integrated;
        if auto_update && !self.opts.no_update_check {
            ui_state.updater.check_async();
        }
        if let Some(acc) = ui_state.account.clone() {
            game.set_account(Some(acc.clone()));
            game.settings.username = acc.name;
        }
        let info = rs.adapter.get_info();
        ui_state.gpu_name = format!("{} - {:?}", info.name, info.backend);
        log::info!("GPU: {} ({:?})", info.name, info.backend);
        if let Some(addr) = self.opts.autoconnect.clone() {
            ui_state.autotest_join = Some(addr);
        }
        if self.opts.start_debug {
            ui_state.show_debug = true;
        }
        self.assets = Some(assets);
        self.game = Some(game);
        self.ui = Some(ui_state);
        // The launcher is the permanent home screen on normal launches. CLI joins/world loads
        // and "Install & Launch" skip it and go straight into the game.
        let launch_after_install = self.launcher.launch_on_done;
        self.launcher.launch_on_done = false;
        self.launcher.open();
        self.launcher_open = !launch_after_install && self.opts.autoconnect.is_none() && self.opts.world.is_none();
        if let Some(w) = &self.window {
            w.set_title("RustCraft - Minecraft 1.21.1 Client");
        }
        self.last_frame = Instant::now();
        // Initial ping sweep once UI is alive.
        if let Some(ui) = self.ui.as_mut() {
            ui.refresh_pings();
        }
        // --world <NAME>: open or create a singleplayer world and play it immediately.
        if let Some(name) = self.opts.world.clone() {
            let existing = crate::local::list_worlds(&self.data_dir)
                .into_iter()
                .find(|w| w.name.eq_ignore_ascii_case(&name));
            let entry = existing.or_else(|| crate::local::create_world(&self.data_dir, &name, "", "survival").ok());
            let view_distance = self.game.as_ref().map(|g| g.settings.base_render_distance).unwrap_or(10);
            if let (Some(entry), Some(ui_state)) = (entry, self.ui.as_mut()) {
                ui::launch_local_world(ui_state, &self.data_dir, entry, view_distance);
            }
        }
    }

    /// Loads the freshly downloaded/installed vanilla assets and enters the normal menu.
    fn finish_setup(&mut self, jar: PathBuf) {
        let Some(rs) = self.painter.as_ref().and_then(|p| p.render_state()) else {
            self.launcher.error = Some("The graphics surface is unavailable. Please restart RustCraft.".into());
            return;
        };
        match Assets::load(&jar, &self.registry) {
            Ok(a) => {
                log::info!("loaded vanilla 1.21.1 assets from {}", jar.display());
                self.activate_assets(Arc::new(a), &rs);
                self.egui_ctx.request_repaint();
            }
            Err(e) => {
                let msg = format!("Downloaded the client jar but could not load the vanilla assets: {e:#}");
                log::error!("{msg}");
                self.launcher.error = Some(msg);
                self.launcher.phase = crate::launcher::LauncherPhase::Idle;
            }
        }
    }

    /// Handles the launcher's primary "Launch" action: enter the already-loaded game, load an
    /// installed client jar, or start installing 1.21.1 first and launch automatically when done.
    fn launcher_launch(&mut self) {
        if self.game.is_some() && self.assets.is_some() {
            self.launcher.launch_on_done = false;
            self.launcher_open = false;
            if let Some(ui) = self.ui.as_mut() {
                ui.worlds = crate::local::list_worlds(&self.data_dir);
                ui.delete_confirm = None;
            }
            self.launcher.refresh_worlds();
            self.egui_ctx.request_repaint();
            return;
        }
        if self.launcher.client_installed() {
            self.launcher.launch_on_done = true;
            let jar = self.launcher.jar_path();
            self.finish_setup(jar);
        } else {
            self.launcher.launch_on_done = true;
            self.launcher.start_job(crate::launcher::LauncherJobKind::Install);
        }
    }

    fn apply_launcher_action(&mut self, action: crate::launcher::LauncherAction, event_loop: &ActiveEventLoop) {
        use crate::launcher::LauncherAction;
        match action {
            LauncherAction::None => {}
            LauncherAction::Install { reinstall } => {
                self.launcher.launch_on_done = false;
                self.launcher.start_job(if reinstall {
                    crate::launcher::LauncherJobKind::Reinstall
                } else {
                    crate::launcher::LauncherJobKind::Install
                });
            }
            LauncherAction::Launch => self.launcher_launch(),
            LauncherAction::DeleteWorld(w) => {
                self.launcher.delete_world(&w);
                if let Some(ui) = self.ui.as_mut() {
                    ui.worlds = crate::local::list_worlds(&self.data_dir);
                    ui.delete_confirm = None;
                }
            }
            LauncherAction::PlayWorld(w) => {
                self.launcher_open = false;
                let view_distance = self.game.as_ref().map(|g| g.settings.base_render_distance).unwrap_or(10);
                if let Some(ui) = self.ui.as_mut() {
                    ui.worlds = crate::local::list_worlds(&self.data_dir);
                    ui::launch_local_world(ui, &self.data_dir, w, view_distance);
                }
            }
            LauncherAction::Quit => {
                event_loop.exit();
            }
        }
    }

    /// Redraw path used while the first-run setup/launcher screen is shown (no assets loaded yet).
    fn handle_setup_redraw(&mut self, event_loop: &ActiveEventLoop) {
        self.last_frame = Instant::now();
        self.frame_count += 1;
        self.launcher.poll();
        if let Some(jar) = self.launcher.take_pending_jar() {
            self.finish_setup(jar);
        }
        let (Some(window), Some(painter), Some(egui_state)) =
            (self.window.clone(), self.painter.as_mut(), self.egui_state.as_mut())
        else {
            return;
        };
        let raw_input = egui_state.take_egui_input(&window);
        let mut action = crate::launcher::LauncherAction::None;
        let launcher = &mut self.launcher;
        let full_output = self.egui_ctx.run_pass(raw_input, |ctx| {
            action = crate::launcher::draw_launcher(ctx, launcher, false);
        });
        egui_state.handle_platform_output(&window, full_output.platform_output);
        let ppp = full_output.pixels_per_point;
        let clipped = self.egui_ctx.tessellate(full_output.shapes, ppp);
        let mut textures_delta = full_output.textures_delta;
        let clear = [0.035, 0.043, 0.062, 1.0];
        painter.paint_and_update_textures(
            ViewportId::ROOT,
            ppp,
            clear,
            &clipped,
            &mut textures_delta,
            Vec::new(),
            &window,
        );
        if let Some(limit) = self.opts.quit_after {
            if self.start_time.elapsed().as_secs_f32() >= limit {
                event_loop.exit();
                return;
            }
        }
        self.apply_launcher_action(action, event_loop);
        self.egui_ctx.request_repaint();
    }

    fn handle_redraw(&mut self, event_loop: &ActiveEventLoop) {
        if self.game.is_none() {
            self.handle_setup_redraw(event_loop);
            return;
        }
        // Launcher background jobs (install / reinstall) keep running while the game is loaded.
        self.launcher.poll();
        if let Some(jar) = self.launcher.take_pending_jar() {
            log::info!("launcher: Minecraft 1.21.1 files ready at {}", jar.display());
        }
        if self.ui.as_ref().map(|u| u.open_launcher_request).unwrap_or(false) {
            if let Some(u) = self.ui.as_mut() {
                u.open_launcher_request = false;
            }
            self.launcher.open();
            self.launcher_open = true;
        }
        let (Some(window), Some(painter), Some(egui_state), Some(ui), Some(game), Some(assets)) = (
            self.window.clone(),
            self.painter.as_mut(),
            self.egui_state.as_mut(),
            self.ui.as_mut(),
            self.game.as_mut(),
            self.assets.clone(),
        )
        else {
            return;
        };
        let now = Instant::now();
        let raw_dt = (now - self.last_frame).as_secs_f32();
        let dt = raw_dt.clamp(0.0001, 0.25);
        self.last_frame = now;
        self.frame_count += 1;
        if self.last_fps_print.elapsed().as_secs_f32() > 5.0 && raw_dt > 0.0 {
            // log only at debug level to keep the console quiet
            log::debug!("frame {:.2} ms ({:.0} fps)", raw_dt * 1000.0, 1.0 / raw_dt.max(0.0001));
            self.last_fps_print = now;
        }

        // deferred CLI join request
        if let Some(addr) = ui.autotest_join.take() {
            ui.error_banner = None;
            ui.last_disconnect = None;
            ui.screen = Screen::Connecting;
            ui.connecting_started = Some(Instant::now());
            ui.connecting_address = addr.clone();
            game.connect(&addr);
        }
        if self.opts.open_perf && game.is_in_game() && ui.screen == Screen::InGame && !ui.pause_open {
            ui.pause_open = true;
            ui.wants_pointer_lock = Some(false);
            ui.options_tab = ui::OptionsTab::Performance;
        }

        // Make sure aspect and offscreen target sizes follow the real window size.
        let size = window.inner_size();
        if size.width > 0 && size.height > 0 {
            if let Ok(mut b) = self.bridge.lock() {
                b.screen_dimensions = [size.width as f32, size.height as f32];
            }
        }

        // --- perf tracking & optimizer ---
        let overlays_block = ui.pause_open || ui.chat_open || ui.inventory_open || game.inventory.server_opened || ui.overlay_active() || !ui.pointer_locked || !window.has_focus();
        let paused = !game.is_in_game() || overlays_block;
        let perf_dt_ms = raw_dt * 1000.0;
        if game.is_in_game() && self.frame_count > 3 {
            let changed = game.perf.on_frame(perf_dt_ms, &mut game.settings, paused);
            if changed {
                log::info!("optimizer: scale {:.2}, effective RD {}", game.perf.render_scale, game.perf.effective_render_distance);
            }
        }

        // VSync changes
        let want_vsync = game.settings.vsync;
        if self.vsync_applied != Some(want_vsync) {
            painter.set_surface_config(egui_wgpu::SurfaceConfig {
                present_mode: if want_vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync },
                desired_maximum_frame_latency: Some(1),
            });
            self.vsync_applied = Some(want_vsync);
        }

        // Game simulation/network update happens before UI so HUD data is current.
        game.update(dt, false);
        // Death frees the cursor for the death screen; respawning re-captures it.
        if game.is_in_game() && game.dead != self.was_dead {
            self.was_dead = game.dead;
            if game.dead {
                ui.wants_pointer_lock = Some(false);
            } else if ui.screen == Screen::InGame && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened {
                ui.wants_pointer_lock = Some(true);
            }
        } else if !game.is_in_game() {
            self.was_dead = false;
        }
        // Keep HUD item icons warm for hotbar entries.
        ui.ensure_all_hotbar_icons(&self.egui_ctx, &assets, &self.registry, game);

        // --- egui frame ---
        let raw_input = egui_state.take_egui_input(&window);
        let data_dir = self.data_dir.clone();
        let bridge = self.bridge.clone();
        // The permanent launcher replaces the normal UI while it is open.
        let mut launcher_action = crate::launcher::LauncherAction::None;
        let launcher_open = self.launcher_open;
        let launcher = &mut self.launcher;
        let full_output = self.egui_ctx.run_pass(raw_input, |ctx| {
            if launcher_open {
                launcher_action = crate::launcher::draw_launcher(ctx, launcher, true);
            } else {
                ui::draw(ctx, ui, game, &bridge, &data_dir);
            }
        });
        // Vanilla-style UI click for menu / overlay interactions (never while the pointer is
        // captured for gameplay or when clicking merely to re-capture it).
        let overlays_open = ui.pause_open || ui.chat_open || ui.inventory_open || game.inventory.server_opened || game.dead;
        let primary_click = self.egui_ctx.input(|i| i.pointer.primary_clicked());
        if primary_click && (ui.screen != Screen::InGame || (!ui.pointer_locked && overlays_open)) {
            game.play_ui_click();
        }
        egui_state.handle_platform_output(&window, full_output.platform_output);

        let ppp = full_output.pixels_per_point;
        if log::log_enabled!(log::Level::Info) && self.frame_count <= 200 && self.frame_count % 40 == 0 {
            let fb = self.bridge.lock().unwrap().feedback.clone();
            log::info!("frame {}: raw shapes={} screen={:?} ppp={} target={}x{} visible_chunks={} triangles={} ui_screen={:?} session={:?}", self.frame_count, full_output.shapes.len(), self.egui_ctx.content_rect(), ppp, fb.target_w, fb.target_h, fb.visible_chunks, fb.triangles, ui.screen, game.state);
        }
        let clipped = self.egui_ctx.tessellate(full_output.shapes, ppp);
        let mut textures_delta = full_output.textures_delta;
        let clear = [0.016, 0.022, 0.035, 1.0];

        // Apply pointer request produced by UI this frame (e.g. Enter World / Pause).
        apply_pointer_request(&window, ui, game);
        if ui.pointer_locked {
            let _ = window.set_cursor_visible(false);
        }

        painter.paint_and_update_textures(
            ViewportId::ROOT,
            ppp,
            clear,
            &clipped,
            &mut textures_delta,
            Vec::new(),
            &window,
        );
        if ui.pointer_locked {
            let _ = window.set_cursor_visible(false);
        }

        // Auto-update: the installer has been launched. Save state, stop the local vanilla
        // server and exit so setup can replace the executable and restart the new version.
        if ui.update_exit_requested() {
            ui::save_servers(&data_dir, &ui.servers);
            ui::save_settings(&data_dir, &game.settings);
            ui.local_server = None;
            game.disconnect_to_menu();
            event_loop.exit();
            return;
        }

        // Quit-after for automated smoke tests.
        if let Some(limit) = self.opts.quit_after {
            if self.start_time.elapsed().as_secs_f32() >= limit {
                event_loop.exit();
                return;
            }
        }
        // FPS cap
        if game.settings.max_fps > 0 && !game.settings.vsync {
            let target = 1.0 / game.settings.max_fps as f32;
            let elapsed = self.last_frame.elapsed().as_secs_f32();
            if elapsed < target {
                std::thread::sleep(std::time::Duration::from_secs_f32(target - elapsed));
            }
        }
        if self.launcher_open || self.launcher.is_busy() {
            self.egui_ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        self.apply_launcher_action(launcher_action, event_loop);
    }

    fn handle_keyboard(&mut self, code: KeyCode, state: ElementState, repeat: bool) {
        if self.launcher_open {
            return;
        }
        if matches!(code, KeyCode::ControlLeft | KeyCode::ControlRight) {
            self.ctrl_held = state == ElementState::Pressed;
        }
        let ctrl_down = self.mods.control_key() || self.ctrl_held;
        let Some(ui) = self.ui.as_mut() else { return };
        let Some(game) = self.game.as_mut() else { return };
        let pressed = state == ElementState::Pressed;
        let in_game = game.is_in_game() && ui.screen == Screen::InGame;

        // Key-binding capture (Settings -> Controls): the next key press becomes the binding.
        if pressed && !repeat {
            if let Some(action_id) = ui.binding_capture.clone() {
                if code == KeyCode::Escape {
                    ui.binding_capture = None;
                } else if let Some(name) = crate::keys::key_name(code) {
                    game.settings.keybindings.rebind(&action_id, &name);
                    ui.binding_capture = None;
                    crate::ui::save_settings(&self.data_dir, &game.settings);
                }
                return;
            }
        }
        let kb = game.settings.keybindings.clone();

        // Sign editor / book overlays own the keyboard while open (text goes to egui).
        if pressed && ui.overlay_active() {
            if !repeat && code == KeyCode::Escape {
                if ui.sign_edit.is_some() {
                    ui.close_sign_edit(game, true);
                } else if ui.book_edit.is_some() {
                    ui.close_book_edit(game, false);
                } else {
                    ui.close_book_view();
                }
            }
            return;
        }

        // Escape is fixed: close overlays / open the pause & settings screen.
        if pressed && !repeat && code == KeyCode::Escape {
            if ui.chat_open {
                ui.chat_open = false;
                ui.chat_input.clear();
                ui.wants_pointer_lock = Some(true);
            } else if ui.inventory_open || game.inventory.server_opened {
                ui.inventory_open = false;
                if game.inventory.server_opened || game.inventory.window_id != 0 {
                    game.close_inventory_screen();
                }
                ui.wants_pointer_lock = Some(true);
            } else if ui.pause_open {
                ui.pause_open = false;
                ui.wants_pointer_lock = Some(true);
            } else if in_game && ui.pointer_locked {
                ui.pause_open = true;
                ui.wants_pointer_lock = Some(false);
            } else if ui.screen == Screen::Connecting {
                game.disconnect_to_menu();
                ui.screen = Screen::Menu;
                ui.connecting_started = None;
            } else if ui.last_disconnect.is_some() {
                ui.last_disconnect = None;
            }
            return;
        }
        if pressed && !repeat && kb.matches(&kb.debug, code) {
            ui.show_debug = !ui.show_debug;
            return;
        }
        if pressed && !repeat && kb.matches(&kb.inventory, code) && (ui.inventory_open || game.inventory.server_opened) {
            ui.inventory_open = false;
            if game.inventory.server_opened || game.inventory.window_id != 0 {
                game.close_inventory_screen();
            }
            ui.wants_pointer_lock = Some(true);
            return;
        }
        if pressed && !repeat && kb.matches(&kb.help, code) {
            ui.show_help = !ui.show_help;
            return;
        }
        if !in_game {
            return;
        }
        // Tab list (works while cursor locked)
        if kb.matches(&kb.player_list, code) && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened {
            ui.show_tab = pressed;
            return;
        }
        {
            let active = ui.pointer_locked && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened && !game.dead;
            let inp = &mut game.input;
            if kb.matches(&kb.forward, code) {
                inp.forward = pressed && active;
            }
            if kb.matches(&kb.back, code) {
                inp.back = pressed && active;
            }
            if kb.matches(&kb.left, code) {
                inp.left = pressed && active;
            }
            if kb.matches(&kb.right, code) {
                inp.right = pressed && active;
            }
            if kb.matches(&kb.jump, code) {
                inp.jump = pressed && active;
            }
            if kb.matches(&kb.sneak, code) {
                inp.sneak = pressed && active;
            }
            if kb.matches(&kb.sprint, code) {
                inp.sprint = pressed && active;
            }
            if kb.matches(&kb.jump, code) && pressed && !repeat && active {
                game.on_key_space();
            }
        }
        if !pressed || repeat || !ui.pointer_locked || ui.pause_open || ui.chat_open || ui.inventory_open || game.inventory.server_opened || game.dead {
            return;
        }
        if kb.matches(&kb.chat, code) {
            ui.chat_open = true;
            ui.chat_input.clear();
            ui.wants_pointer_lock = Some(false);
        } else if kb.matches(&kb.command, code) {
            ui.chat_open = true;
            ui.chat_input = "/".into();
            ui.wants_pointer_lock = Some(false);
        } else if kb.matches(&kb.inventory, code) {
            ui.inventory_open = true;
            ui.inv_search.clear();
            ui.wants_pointer_lock = Some(false);
        } else if kb.matches(&kb.swap_offhand, code) {
            game.swap_offhand();
        } else if kb.matches(&kb.drop, code) {
            game.drop_selected(ctrl_down);
        } else if kb.matches(&kb.camera, code) {
            game.cycle_camera();
        } else {
            for i in 0..9 {
                if kb.matches(kb.hotbar_slot(i), code) {
                    game.select_slot(i);
                    break;
                }
            }
        }
    }
}

fn apply_pointer_request(window: &Arc<Window>, ui: &mut UiState, game: &mut Game) {
    // While dead the cursor must stay free so the death screen buttons are clickable.
    if game.is_in_game() && game.dead {
        if ui.pointer_locked {
            release_pointer(window, ui, game);
        }
        ui.wants_pointer_lock = None;
        return;
    }
    let Some(want) = ui.wants_pointer_lock.take() else { return };
    if want && game.is_in_game() && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened && !game.dead {
        let locked = window.set_cursor_grab(CursorGrabMode::Locked).is_ok()
            || window.set_cursor_grab(CursorGrabMode::Confined).is_ok();
        if locked {
            let _ = window.set_cursor_visible(false);
            ui.pointer_locked = true;
            game.input.pointer_active = true;
        } else {
            ui.pointer_locked = false;
            game.input.pointer_active = false;
            ui.pause_open = true;
        }
    } else if !want {
        release_pointer(window, ui, game);
    }
}

fn release_pointer(window: &Window, ui: &mut UiState, game: &mut Game) {
    let _ = window.set_cursor_grab(CursorGrabMode::None);
    let _ = window.set_cursor_visible(true);
    ui.pointer_locked = false;
    game.input.pointer_active = false;
    game.input.forward = false;
    game.input.back = false;
    game.input.left = false;
    game.input.right = false;
    game.input.jump = false;
    game.input.sneak = false;
    game.input.sprint = false;
    game.input.primary_down = false;
    game.input.secondary_down = false;
    game.input.primary_pressed = false;
    game.input.secondary_pressed = false;
    game.input.primary_released = false;
    game.input.secondary_released = false;
    ui.show_tab = false;
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let title = if self.assets.is_some() {
            "RustCraft - Minecraft 1.21.1 Client"
        } else {
            "RustCraft Setup - Minecraft 1.21.1"
        };
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(self.opts.width as f64, self.opts.height as f64))
            .with_min_inner_size(LogicalSize::new(960.0, 600.0));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        self.init_runtime(window);
        event_loop.set_control_flow(ControlFlow::Poll);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else { return };
        if window_id != window.id() {
            return;
        }
        // Let egui see the event first so text fields / buttons work.
        let response = if let Some(state) = self.egui_state.as_mut() {
            state.on_window_event(&window, &event)
        } else {
            egui_winit::EventResponse { consumed: false, repaint: false }
        };
        // Handle our raw input before/after; gameplay keys are only active when pointer is locked.
        match &event {
            WindowEvent::RedrawRequested => {
                self.handle_redraw(event_loop);
            }
            WindowEvent::CloseRequested => {
                if let Some(ui) = self.ui.as_mut() {
                    ui::save_servers(&self.data_dir, &ui.servers);
                }
                if let Some(game) = self.game.as_ref() {
                    ui::save_settings(&self.data_dir, &game.settings);
                }
                event_loop.exit();
            }
            WindowEvent::Resized(sz) => {
                if let (Some(painter), Some(w), Some(h)) = (self.painter.as_mut(), NonZeroU32::new(sz.width), NonZeroU32::new(sz.height)) {
                    painter.on_window_resized(ViewportId::ROOT, w, h);
                }
            }
            WindowEvent::Focused(focused) => {
                if !*focused {
                    if let (Some(window), Some(ui), Some(game)) = (self.window.as_ref(), self.ui.as_mut(), self.game.as_mut()) {
                        if ui.pointer_locked {
                            release_pointer(window, ui, game);
                            if game.is_in_game() {
                                ui.pause_open = true;
                            }
                        }
                        game.input.reset();
                    }
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.mods = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let locked_modes = self.ui.as_ref().map(|u| u.pointer_locked || u.pause_open || u.chat_open || u.inventory_open || u.overlay_active() || u.screen == Screen::Connecting).unwrap_or(false)
                    || self.game.as_ref().map(|g| g.inventory.server_opened).unwrap_or(false);
                let is_escape = event.physical_key == PhysicalKey::Code(KeyCode::Escape);
                let typing = self.egui_ctx.egui_wants_keyboard_input();
                if is_escape || (!typing && (!response.consumed || locked_modes)) {
                    if let PhysicalKey::Code(code) = event.physical_key {
                        self.handle_keyboard(code, event.state, event.repeat);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (Some(ui), Some(game)) = (self.ui.as_mut(), self.game.as_mut()) else { return };
                if !game.is_in_game() || ui.screen != Screen::InGame {
                    // click on "Click to play" when paused overlays are closed
                    return;
                }
                if ui.pointer_locked && ui.screen == Screen::InGame {
                    let pressed = *state == ElementState::Pressed;
                    match button {
                        MouseButton::Left => {
                            game.input.primary_down = pressed;
                            if pressed {
                                game.input.primary_pressed = true;
                            } else {
                                game.input.primary_released = true;
                            }
                        }
                        MouseButton::Right => {
                            game.input.secondary_down = pressed;
                            if pressed {
                                game.input.secondary_pressed = true;
                            } else {
                                game.input.secondary_released = true;
                            }
                        }
                        _ => {}
                    }
                } else if *state == ElementState::Pressed && *button == MouseButton::Left && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened && !game.dead && !response.consumed {
                    ui.wants_pointer_lock = Some(true);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (Some(ui), Some(game)) = (self.ui.as_mut(), self.game.as_mut()) else { return };
                if game.is_in_game() && ui.pointer_locked && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened {
                    let scroll = match delta {
                        MouseScrollDelta::LineDelta(_, y) => *y,
                        MouseScrollDelta::PixelDelta(p) => (p.y / 48.0) as f32,
                    };
                    if scroll.abs() > 0.01 {
                        let dir = if scroll > 0.0 { -1 } else { 1 };
                        let next = (game.selected_slot as i32 + dir).rem_euclid(9) as usize;
                        game.select_slot(next);
                    }
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _event_loop: &ActiveEventLoop, _device_id: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event {
            if let (Some(ui), Some(game)) = (self.ui.as_ref(), self.game.as_mut()) {
                if ui.pointer_locked && game.is_in_game() && !ui.pause_open && !ui.chat_open && !ui.inventory_open && !game.inventory.server_opened {
                    game.add_look(delta.0 as f32, delta.1 as f32);
                }
            }
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

impl InputState {
    pub fn reset(&mut self) {
        self.forward = false;
        self.back = false;
        self.left = false;
        self.right = false;
        self.jump = false;
        self.sneak = false;
        self.sprint = false;
        self.primary_down = false;
        self.secondary_down = false;
        self.primary_pressed = false;
        self.secondary_pressed = false;
    }
}

pub fn run(app: App) {
    let event_loop = EventLoop::new().expect("event loop");
    let mut app = app;
    let _ = event_loop.run_app(&mut app);
}

pub fn _unused(_: &SessionState) {}
