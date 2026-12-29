RustCraft - native Minecraft: Java Edition 1.21.1 client
=======================================================

Run RustCraft from the Start Menu (or RustCraft.exe) to open the permanent launcher screen.

Installing: run RustCraft-Setup-<version>.exe. It installs per-user into
%LOCALAPPDATA%\Programs\RustCraft (no admin prompt), adds Start Menu and optional desktop
shortcuts, and registers an uninstaller in Windows Settings > Apps. If Java 21 is not
installed, the installer also extracts a bundled Java 21 runtime into the install folder
(runtime\) for singleplayer. Settings, worlds and accounts live in
%APPDATA%\RustCraft\RustCraft\data and are kept across updates.

Auto-updates: RustCraft checks github.com/NASAModded/rustcraft Releases on startup and shows an
update banner on the main menu (Install now / What's new / Later); Esc > About has the full update
card, release notes and the startup-check switch. Installing an update downloads the setup exe,
runs it silently and restarts RustCraft. Use --no-update to skip the startup check,
--check-update to test for updates from a terminal, or --update-feed <url> for a custom feed.

Permanent launcher: Minecraft does NOT need to be installed. RustCraft reads textures, models,
language files and HUD sprites from the official Minecraft: Java Edition 1.21.1 client jar.
The launcher opens on every normal start and can be reopened with the "Launcher" button at the
top-right of the main menu. It has:
  - a version dropdown (currently only Minecraft 1.21.1, protocol 767),
  - a LAUNCH RUSTCRAFT button (or INSTALL 1.21.1 & LAUNCH when the client jar is missing): it
    fetches the official client jar (~26 MB) from Mojang, shows progress, verifies SHA-1 and
    caches it at %APPDATA%\RustCraft\RustCraft\data\assets\minecraft-client.jar,
  - an Install / Reinstall 1.21.1 button: reinstalling deletes the cached 1.21.1 client and
    singleplayer server jars and downloads fresh SHA-1-verified copies,
  - Java 21 status (bundled runtime, system Java, or not found),
  - your worlds list with Play and Delete (Confirm/Cancel).
No Mojang assets are bundled or redistributed. You can also fetch it without opening a window:
  RustCraft.exe --download-assets

Existing jars are detected automatically, in this order:
  1. --client-jar <path> argument
  2. RUSTCRAFT_MC_JAR environment variable (legacy FERRITE_MC_JAR also works)
  3. <data dir>\assets\minecraft-client.jar (the jar downloaded by the built-in setup)
  4. assets\minecraft-client.jar in the working directory
  5. assets\minecraft-client.jar next to RustCraft.exe (or one folder up)
  6. %USERPROFILE%\.gradle\caches\fabric-loom\1.21.1\minecraft-client.jar
  7. %APPDATA%\.minecraft\versions\1.21.1\1.21.1.jar

Examples:
  RustCraft.exe
  RustCraft.exe --download-assets
  RustCraft.exe --connect 127.0.0.1:25565 --username RustCraft
  RustCraft.exe --world "My World"
  RustCraft.exe --client-jar "C:\path\to\1.21.1.jar" --debug

Singleplayer: open the SINGLEPLAYER tab in the menu (or press Play on a world in the
launcher), create a world and press Create & Play (or --world <NAME>). Worlds are saved in the
data folder under saves\ and can be deleted from the launcher or the SINGLEPLAYER tab.
Singleplayer runs the official vanilla 1.21.1 server locally (downloaded once from Mojang,
~50 MB). Java 21 is used from the bundled runtime next to RustCraft.exe when installed by the
setup (only extracted if no Java 21 was present), then RUSTCRAFT_JAVA, data\runtime\java21,
Java on PATH and common install folders. Low-end machines (integrated GPU or <= 4 threads)
automatically use a lighter local-server profile (view distance <= 8, simulation distance 4)
and G1GC pause tuning so animals/mobs stay responsive.

Online-mode servers: click "Sign in with Microsoft" in the Play panel and enter the
one-time code at https://www.microsoft.com/link, or set RUSTCRAFT_ACCESS_TOKEN and
RUSTCRAFT_UUID before launching. Offline-mode / local servers need no credentials.
Sound effects, music discs and background music are real vanilla clips, downloaded on demand and
cached in the data folder (official asset CDN first, then verified community mirrors). Block
breaking, mining hits, footsteps, landing, attacks, hurt and UI clicks are all played locally in
addition to the server-sent sounds. Jukebox records play in-game, background music rotates by
dimension, and Graphics & HUD has separate Sound effects and Music & discs sliders.

Features: real 1.21.1 protocol, server light (sky + block), remote players with skins and
name tags, every mob type in 1.21.1 rendered with its EXACT vanilla model geometry and native
textures (humanoids, villagers & illagers with composited outfits, animals, pets, ocean life,
nether mobs, warden, wither, ender dragon, vehicles), vanilla renderer scales, metadata-driven
variants (cats, wolves, horses, parrots, rabbits, axolotls, frogs, pandas, tropical fish,
mooshrooms, foxes, shulkers, sheep wool colours, striders, pufferfish sizes, slime sizes),
vanilla AnimalModel baby transforms, imported vanilla keyframe animations (breeze, armadillo,
bat, camel, frog, sniffer, warden; entity animation state machines run at 20 Hz so mob-heavy
scenes stay cheap on low-end CPUs), the full ender-dragon segment-chain renderer with eye layer,
wither side-head tracking / spawn scale / armor swirl, iron-golem cracks & sway, ravager
attack/stun/roar, sheep grazing, snow-golem pumpkin head, horse eating/angry/tail + saddle
straps, panda thunderstorm sitting, axolotl swim/play-dead cycles, parrot jukebox PARTY dance,
salmon/tropical-fish/pufferfish renderer transforms, boat paddling, riding pose, armor-stand
hit shake, collars, saddles, horse/wolf armor, llama carpets, creeper swell & charged overlay,
panda/cat/allay/vex states, illager/skeleton/zombie/piglin arm poses, shulker wall mounting,
smooth sub-tick interpolation (camera, mobs, remote players, items) for frame-rate independent
motion, vanilla HeldItemRenderer first-person hand & held items (arm model, equip dip, swing,
view bobbing), sprinting (state machine, FOV boost, dust particles, server sync), offhand swap/use
and item dropping (Q / Ctrl+Q), client-side sky+block light engine for block edits (relight +
remesh on break/place), locally simulated dropped-item physics, continuous mining swing,
deep blue-green water with wave normals, Fresnel reflection and sun glitter, Minecraft-style
fast clouds (vanilla clouds.png 12x12x4-block cell grid with flat face shading, drift and
distance haze), optional Realistic Volumetric Clouds (off by default; 96^3 Perlin-Worley
noise ray-march with weather banks, three-probe multi-scattering sunlight, silver lining and
sunset glow; lazily built in parallel), optional Advanced Lighting (off by default; vanilla-
faithful light model: fixed face shading, sky/block light curves, neutral day, dim blue night,
warm torches; 2048^2 PCF sun shadow map that only removes a soft sun kicker, HDR sun/moon sky,
dusk horizon glow, subtle emissive bloom, shoulder tonemap without colour grading; plant and
flower sprites shade evenly and never self-shadow) in Graphics & HUD,
full armor-stand poses, vanilla armor layer
models with native armor textures, main- and off-hand items, hurt flash and death tilt,
minecarts, boats, falling blocks, TNT, dropped items and projectiles, particles, third-person
camera with your own armored body, first-person hand
with held blocks and item sprites, live server resource-pack download & application,
attacking/interacting with entities, survival inventory/crafting/chests, special container
UIs (3x3 crafting table, anvil rename/repair, enchanting table, brewing stand, furnace family,
grindstone, stonecutter, loom, cartography table, smithing table, crafter with slot toggles,
villager trading with auto-fill/XP/uses, beacon powers, lectern reading, horse/donkey
inventories), sign editing with in-world text rendering (standing, wall and hanging signs,
vanilla font, dye colours, glow ink), book reading/editing/signing with up to 100 pages,
boss bars, scoreboards, titles, Microsoft sign-in, sound effects, music and singleplayer worlds.

What's new in 0.7.0 (parity push):
- Per-state block collision shapes (slabs, stairs, fences, walls, fence gates, doors, trapdoors,
  panes, beds, chests, hoppers, cauldrons, snow layers, carpets and more), 0.6-block step-up,
  sneaking edge protection and cobweb slowdown.
- Client-side block placement prediction (ghost blocks revert if the server rejects them).
- Extruded 3D generated/handheld item models with enchantment glint sheen, dyed-leather tints and
  potion / tipped-arrow liquid colours (in first-person hands, dropped items and inventory icons).
- Block-entity visuals: coloured shulker boxes, beds, base-coloured banners with poles, mob heads
  and skeleton skulls, decorated pots and bell bodies (plus existing chests, lecterns and signs).
- Item frames (showing their held item) and entity-texture visuals for shulker bullets, llama
  spit, evoker fangs and fishing bobbers.
- Jukebox music discs, dimension-aware background music, Stop Sound packet handling and a
  Music & discs volume slider.
- Client resource packs: enable packs (folders or .zip) in Settings > Graphics & HUD > Resource
  Packs from <data dir>\resourcepacks; server packs layer on top. Packs can override models,
  textures, language and audio (sounds.json events and OGG files).
Still missing versus vanilla: paintings, display entities and map art, Mojang-signed chat for
strict online servers, elytra flight / vehicle steering, armor trim rendering, custom fonts /
shaders / GUI layouts inside resource packs, and other Minecraft versions (1.21.1 only).

Settings: click Settings (top-right of the main menu) or press Esc in-game. Tabs: Performance,
Graphics & HUD, Account (change your username - limited to 16 characters - and see Microsoft
account status), Controls (rebind keyboard controls) and About. Click a key button on the
Controls tab, then press the new key; if the key is already in use the two actions swap keys.
The HUD FPS pill reacts right away (last ~0.35 s window); the debug overlay also shows the
long-window average.

Controls (defaults; all keyboard actions are rebindable in Settings > Controls): WASD move,
Space jump (double-tap for creative flight), Shift sneak/descend, Ctrl or double-tap W sprint,
F swap main/offhand, Q / Ctrl+Q drop item / stack, F5 camera (first/third person), LMB attack /
break / pick up, RMB interact / place / use / split stacks, 1-9/wheel hotbar, E inventory /
crafting / containers (Shift-click quick-move, 1-9 swap, F offhand swap, Q drop), T or /
chat/command, Tab player list, F3 optimizer overlay, F1 key help, Esc pause/back (fixed).

Repository, releases and full documentation: https://github.com/NASAModded/rustcraft
(README.md is also included in the install folder or next to this file.)
