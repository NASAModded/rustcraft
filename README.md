# RustCraft

**A native Rust client for Minecraft: Java Edition 1.21.1 (protocol 767) — a real client with the performance optimizer built into the engine.**

RustCraft is a real Minecraft client, not a lookalike voxel game. It speaks the Minecraft Java Edition
protocol, logs into real servers (offline-mode and online-mode), decodes their chunk and light packets,
and renders the world with the official vanilla block models, textures, HUD sprites, sounds and item icons
from the official Minecraft: Java Edition 1.21.1 client jar. No Minecraft installation is required: RustCraft
opens a **permanent launcher** (also available any time from the **Launcher** button in the main menu) with a
version dropdown, a one-click **Install / Reinstall Minecraft 1.21.1** downloader that fetches the official client
jar straight from Mojang (progress + SHA-1 verification) and caches it in its data folder, world management
(play / delete) and Java 21 status. The Windows installer bundles a Java 21 runtime that it extracts only when no
Java 21 is installed, so singleplayer works out of the box. The rendering, networking, world storage,
physics, audio and mesh pipeline are all native Rust (`wgpu` + `winit` + `cpal`), so the optimizations live
inside the client rather than being bolted on after the fact.

**Download:** grab the latest `RustCraft-Setup-<version>.exe` from [GitHub Releases](https://github.com/NASAModded/rustcraft/releases) and run it - per-user install, Start Menu and optional desktop shortcuts, an uninstaller, and built-in automatic updates. Source, releases and issue tracking live at [github.com/NASAModded/rustcraft](https://github.com/NASAModded/rustcraft).

| Permanent launcher (files, Java runtime, worlds) | Installing 1.21.1 (SHA-1 verified) |
| --- | --- |
| ![Launcher](docs/setup.png) | ![Installing](docs/setup-download.png) |

| Settings: Account, username (16-character limit) | Settings: rebindable controls |
| --- | --- |
| ![Account settings](docs/settings-account.png) | ![Controls settings](docs/settings-controls.png) |

| Fast clouds: vanilla 12×12-block cell layout | Realistic volumetric clouds |
| --- | --- |
| ![Fast clouds](docs/clouds-fast.png) | ![Volumetric clouds](docs/clouds-hd.png) |

![HUD: boss bar, title, scoreboard, remote player and vanilla lighting](docs/hud.png)

| Singleplayer world (vanilla worldgen, hand + held block) | First-person hand |
| --- | --- |
| ![Singleplayer world](docs/hand-block.png) | ![First-person hand](docs/hand.png) |

| Singleplayer worlds menu | Microsoft sign-in (device code) |
| --- | --- |
| ![Singleplayer](docs/singleplayer.png) | ![Microsoft sign-in](docs/auth.png) |

| Remote players (vanilla skins + name tags) | Advanced Lighting at night (glowstone, torches, vanilla lightmap) |
| --- | --- |
| ![Remote player](docs/players.png) | ![Lighting](docs/lighting.png) |

| Mobs, equipment & held items (iron-armored zombie with sword, skeleton archer, creeper, pig, cow, sheep, chicken) | Dropped items (block cubes + item sprites) |
| --- | --- |
| ![Mobs](docs/entities.png) | ![Dropped items](docs/items.png) |

| Server resource pack applied live (test pack: red grass, blue dirt) | Particles (flames, smoke, hearts) from `level_particles` |
| --- | --- |
| ![Resource pack](docs/resource-pack.png) | ![Particles](docs/particles.png) |

| Third-person camera (F5) with your armour and held item |
| --- |
| ![Third person](docs/third-person.png) |

| Villagers, wandering trader, zombie villager, witch, illagers (composited outfits) | Horses (coat + markings), skeleton/zombie horses, donkey, mule, llamas |
| --- | --- |
| ![Villagers](docs/mobs-villagers.png) | ![Horses](docs/mobs-horses.png) |

| Animals: sniffer, camel, polar bear, panda, armadillo, frog, goat, rabbit, parrot | Nether & deep dark: warden, ravager, hoglin, zoglin, strider, blaze, ghast |
| --- | --- |
| ![Animals](docs/mobs-animals.png) | ![Nether mobs](docs/mobs-nether.png) |

| Metadata-driven variants: red/blue/sheared sheep, brown mooshroom, baby cow, sitting chestnut wolf, ashen/black wolves, sitting calico & black cats | Variants & poses: posed armor stand with arms, brown panda, small/large tropical fish, blue axolotl, warm/cold frogs, gold & killer rabbits, blue/grey parrots, sleeping fox |
| --- | --- |
| ![Mob variants](docs/mobs-variants.png) | ![Mob variants 2](docs/mobs-variants-2.png) |

| Survival inventory & 2x2 crafting | Chest container |
| --- | --- |
| ![Survival inventory](docs/survival-inventory.png) | ![Chest](docs/chest.png) |

| Villager trading (offers, auto-fill, XP) | Beacon powers & payment |
| --- | --- |
| ![Merchant](docs/merchant.png) | ![Beacon](docs/beacon.png) |

| Sign editor | Written book reader |
| --- | --- |
| ![Sign editor](docs/sign-editor.png) | ![Book reader](docs/book-reader.png) |

---

## What works

### Real Minecraft networking
- Server list ping (MOTD, player counts, latency, version, favicon) with background pings and a saved server list.
- Login state: handshake, login start, optional AES-128/CFB8 encryption (RSA PKCS#1 v1.5 key exchange), zlib compression.
- Configuration state: client information, brand payload, known-packs negotiation, registry data (world height /
  min Y), keep-alive/ping, resource-pack push/pop collection, finish configuration.
- Play state: keep-alive and ping answered automatically, chunk batch acknowledgements, position sync and teleport
  confirmations, time, health/food/XP, abilities, game mode changes, respawn, disconnect reasons.
- **Online-mode servers:** sign in with a Microsoft account from the main menu. RustCraft runs the standard OAuth 2.0
  device-code flow (browser code -> Microsoft token -> Xbox Live -> XSTS -> Minecraft services -> profile), stores
  the session in `account.json` under the data directory and uses it for `session/minecraft/join`. `RUSTCRAFT_ACCESS_TOKEN`
  + `RUSTCRAFT_UUID` still work as an override. The device-code prompt and UI were verified live; completing the last
  token exchange needs a Microsoft account that owns Minecraft: Java Edition.
- **HUD data:** boss bars (`boss_event`, all actions, colours, notched overlays), scoreboard objectives and sidebar
  (`scoreboard_objective` / `scoreboard_score` / `reset_score` / `display_objective`, with team prefixes/suffixes),
  titles and subtitles with fade-in/stay/fade-out timing, action bar, tab-list header/footer, chat and system messages,
  player list updates (name, latency, game mode, skin property), respawn and the death screen.
- **World packets:** `level_chunk_with_light` paletted containers + sky/block light nibble arrays, `update_light`,
  `block_update`, `section_blocks_update` (1.21.1 section packing), chunk unloads, chunk cache radius/center.
- **Sound packets & effects:** `sound` and `sound_entity` (holder-encoded sound events with positional attenuation), plus
  client-side vanilla events: block break (`level_event` 2001), mining hit thumps, footsteps and landing sounds,
  attack swings, player hurt/death and UI button clicks, all fed to the audio engine.
- **Entity packets:** `add_entity` (including spawn data for falling blocks, boats, ...), `add_experience_orb`,
  `remove_entities`, `teleport_entity`, relative move/rotate packets, `entity_head_rotation`, `set_entity_motion`,
  `set_entity_data` (flags, item stacks, villager data, variant registries, poses, slime sizes, sheep wool, shulker
  peek/colour, armor-stand rotations, health, ...), `set_equipment` (all six slots), `entity_animation`, `entity_event`
  (1.21.1 layout: int entity id + event byte — hurt/death plus every status event queued for the animation state
  machines), `set_passengers` (vehicle/passenger lists for riding poses, saddle straps and camel reins),
  `hurt_animation`, `take_item_entity`, `level_particles`, `level_event` (block-break particles, jukebox play/stop
  for the parrot PARTY dance), game events (rain/thunder gradient), player info/skins.
- **Server resource packs (configuration and play state):** packs are downloaded in the background, SHA-1 verified,
  cached under `<data dir>/resourcepacks/<sha1>.zip`, and layered over the client jar (later packs win): blockstates,
  block models, textures (re-stitched into the atlas and hot-swapped on the GPU), language strings, item icons and
  entity textures are rebuilt while chunks are re-meshed; `resource_pack_pop` removes the newest pack and restores the
  remaining ones. The protocol status replies are sent at the right times (accepted, then loaded / failed).
- Serverbound play: movement (position / rotation / both, with the vanilla south-zero yaw convention), keep-alive, signed-less
  chat and slash commands, arm swing, block breaking (start / abort / stop with sequences), block interaction
  (`use_item_on` for placing and for opening chests/doors/buttons), entity interaction (`interact`: attack and
  right-click), held-slot changes, creative-slot updates, container clicks and closes, respawn (`client_command`),
  item use (`use_item` for books/food/etc.) and the screen packets `container_button_click`,
  `container_slot_state_changed`, `rename_item`, `select_trade`, `set_beacon`, `edit_book` and `sign_update`.

### Vanilla-faithful rendering
- `wgpu` renderer running inside an egui paint callback: sky, terrain, cutout, player and water passes render to an
  offscreen target at the selected dynamic resolution, then blit and sharpen into the swapchain under a
  native-resolution HUD. The default target is 8-bit sRGB (`Rgba8UnormSrgb`, half the colour bandwidth of HDR);
  enabling **Advanced Lighting** switches the target to linear HDR (`Rgba16Float`), composites bloom in the blit and
  applies tonemapping, and a sun shadow map (2048², or 1024² on integrated GPUs) is rendered before the scene. With
  Advanced Lighting off the blit is a straight sharpen/pass-through, the optional bloom and shadow passes are never
  encoded and the shadow texture stays unused.
- **Water:** the water surface is no longer mostly see-through: a deep blue-green body tint with high baseline
  opacity (82% default, 87% with Advanced Lighting) and a stronger Fresnel sky reflection, layered scrolling wave
  normals (four analytic swells for richer ripples), sun glitter highlights and the vanilla `water_still` texture on
  the surface. `Animated water surfacing` in Graphics & HUD toggles the wave motion.
- **Clouds:** fast clouds are Minecraft-style cell clouds, on by default (`Clouds` hides them): the cloud layer uses the
  real `textures/environment/clouds.png` 256×256 cell grid (each texel is one 12×12-block cloud cell, 4 blocks thick
  between Y 192 and 196) and walks it with a 2D DDA in the sky pass, so clouds are crisp voxel slabs in the vanilla
  shape. Faces use vanilla's flat shading (top 1.0, X sides 0.9, Z sides 0.8, bottom 0.7, alpha 0.8), the layer drifts
  west at 0.6 blocks/s, and colours follow the time of day with warm dawn/dusk faces and distance haze into the sky.
  **Realistic volumetric clouds** is an optional toggle, **off by default**: it ray-marches an 80-block cumulus deck
  (Y 192–272) in 64 steps (36 on integrated GPUs) against a tileable 96³ Perlin-Worley 3D noise volume that is
  generated in parallel the first time it is enabled (~150 ms, lazily). Large-scale weather noise groups clouds into
  banks with clear sky between them; a 2.5D height field gives flat bases and rising towers with cauliflower edge
  erosion from a second, higher-frequency lookup; each march step takes three density probes toward the sun (local
  puffs, medium, large-scale body shadow) into a Beer-Lambert + multi-scattering model with bright sunlit tops, cool
  shaded bases, forward-scattering silver lining, warm dawn/dusk glow, distance aerial perspective and early ray
  termination. Fixed mid-step sampling keeps the result free of per-pixel ray-jitter grain. When the toggle is off the
  shader takes the fast path and the 3D volume is never generated.
- **Advanced lighting (optional, off by default):** a separate HDR path selected in Graphics & HUD that keeps
  Minecraft's own lighting palette and layers depth and sun shadows on top:
  **2048² `Depth32Float` sun shadow map** rendered each frame from the sun's point of view in a depth-only pass
  (alpha-tested cutout foliage casts shadows; only chunks near the view position are drawn; disabled at night), sampled
  with 3×3 percentage-closer filtering in the block, cutout, water, player and entity shaders with a soft border fade.
  - *Vanilla-faithful base light:* fixed per-face brightness (top 1.0, north/south 0.8, west/east 0.6, bottom 0.5),
    the vanilla sky-light / block-light curves and a celestial light colour calibrated so a fully sky-lit surface renders
    at ~1.0 (its vanilla texture colour): neutral daylight, dim blue night, warm golden-hour tint. Block light is warm
    and additive but fades out where sky light is already at full daylight, matching how vanilla torches barely change
    sunlit blocks while lighting up caves and night.
  - *Soft sun shadows:* a modest sunlight kicker brightens sky-exposed surfaces facing the sun and disappears inside
    cast shadows, so shaded areas keep their vanilla brightness instead of going black. Cross-quad plants (grass,
    flowers, saplings, crops) are unshaded like vanilla's `shade: false`, sample the shadow map slightly above the
    sprite (no striped self-shadowing) and still cast shadows onto the ground.
  - *Sky, emissives and post:* sunrise/sunset is a warm horizon band toward the sun's azimuth with a deep blue/violet
    upper sky; the HDR sun disc/halo and moon/starfield can bloom; emissive blocks are pushed slightly above 1.0 for a
    faint bloom glow; bloom is a quarter-resolution bright-pass + separable Gaussian (one blur iteration on integrated
    GPUs); the blit applies exposure and a luminance-preserving shoulder tonemap only (no saturation, contrast or
    vignette grade), so below the shoulder knee the output is the raw scene colour like the default path.
- **Real server lighting:** sky-light and block-light nibble arrays from chunk and light-update packets are decoded for
  every section, sampled per vertex with smooth lighting + ambient occlusion, and shaded with a sky curve plus warm
  block light (torches, lanterns, glowstone, lava) in the fragment shader. Dark caves and moonlit nights fall out of
  the same data; live light updates re-mesh the affected chunk and its neighbours.
- **Remote players:** vanilla 64x64 skin layout (wide and slim arms, legacy 64x32 padded, HD skins resampled), head
  and body rotation, limb swing driven by movement, sneaking lean, overlay layers, per-entity light, frustum and
  distance culling, and floating name tags. Skins come from the `textures` profile property on servers that send one
  (fetched asynchronously and cached by the renderer); otherwise the vanilla Steve/Alex defaults from the client jar are used.
- Reads the official 1.21.1 client jar directly at runtime:
  - blockstate JSON (`variants` + `multipart` with property conditions),
  - block model JSON with parent inheritance, texture variables, elements, face UVs/rotations, element rotations,
  - 1015 block/entity textures stitched into a 2048x2048 mipmapped atlas (32x32 tiles with padding; first frame of
    animated textures), biome-style tinting for grass/foliage/water,
  - vanilla HUD sprites (hotbar, selection frame, crosshair, hearts, food, XP bar, hotbar offhand) and isometric cube icons,
  - **chest rendering:** single, trapped and ender chests are built from the vanilla block-entity chest texture
    (body, lid, latch) and oriented from the block state's `facing` property instead of falling back to a missing texture.
- **Entities (exact vanilla 1.21.1 models):** every living mob type in the 1.21.1 registry (plus armour stands
  and the zombie giant) is rendered with the **actual vanilla model geometry**: the full `EntityModels` part trees
  (named parts, pivots, rest rotations, every cuboid, per-face UVs, overlay layers) were extracted from the 1.21.1
  client model definitions and are replayed through a `ModelPart`-compatible transform hierarchy
  (`render/vmodel.rs`), with vanilla renderer scales (cat 0.8, husk 1.0625, polar bear 1.2, wither 2.0, giant 6.0,
  elder guardian 2.35, ...) and textures uploaded at their native resolutions. The same scenes were compared
  side-by-side against the vanilla 1.21.1 client to confirm the geometry matches 1:1.
  - **Coverage:** humanoids, villagers & illagers (composited biome-type clothing + profession outfits from villager
    data), farm animals & pets, horses/donkeys/mules/llamas/camels, birds, arthropods, slimes, guardians, shulkers,
    ocean life, nether mobs, ravager, warden, wither, ender dragon, and vehicles (all 7 minecart types, 9 boats and 9
    chest boats with per-wood textures resolved from entity metadata).
  - **Keyframe animations imported from Minecraft 1.21.1:** the vanilla `*.Animations` definitions (37 animations,
    2013 keyframes) are packed into `vanilla_anims.bin` and evaluated by a generic `AnimationHelper` implementation
    (`render/vanim.rs`): linear and Catmull-Rom cubic keyframe interpolation, looping, hold-last-frame, additive on
    top of the reset rest pose, driven by per-entity `AnimationState` timers that mirror the vanilla triggers
    (tracked pose/state metadata, `entity_event` attack/sonic-boom/ear-twitch/peek statuses, movement-driven
    `animateMovement` blending). Covered mobs: **breeze** (shooting, inhaling, sliding + recover, with the
    procedural wind/head/rod motion), **armadillo** (rolling, scared + peeking, unrolling, rolled-up cube
    visibility, movement-blended idle), **bat** (roosting / flying), **camel** (walk, sit/stand transitions,
    sitting, dashing, idle), **frog** (croaking, tongue, long jump, walking/swimming, idling in water),
    **sniffer** (scenting, sniffing, searching, digging, rising, feeling happy, baby growth) and **warden**
    (emerging, digging, roaring, sniffing, attacking, charging sonic boom, ear-twitch tendrils).
  - **Other animation & pose work (ported from the vanilla `setAngles` / `animateModel` code):** biped arm/leg swing,
    hand-swing, head look and held-item arm poses (zombie melee, skeleton bow-and-arrow, illager melee / spellcasting
    / bow / crossbow hold & charge / celebrating, piglin crossbow charge, left-handed support), quadruped gait,
    wolf tail pitch / begging / sitting, fox/cat/ocelot poses with cat sleep, tail-curl and head-down blends, rabbit
    ears, chicken wing flaps, allay dancing, spinning and item raising, vex charging, spider/cave-spider leg cycles,
    curving silverfish & endermite segments, orbiting blaze rods, swaying ghast tentacles, guardian tail/spikes,
    shulker peek and wall/ceiling mounting, hoglin/zoglin ears & gait, strider bristles, warden limb sway & tendrils,
    squid tilt/roll/tentacle thrust cycle, creeper fuse swell, full armour-stand poses (including the hit shake), and
    the vanilla `AnimalModel` **baby transform** (head and body groups scaled and offset per model exactly as in
    1.21.1, including camel 0.45/29.35 and armadillo 0.6/16.02).
  - **Remaining special renderers & poses (all ported from the 1.21.1 sources):**
    - **Ender Dragon:** the vanilla `EnderDragonRenderer` + `DragonEntityModel` — root transform driven by the
      circular 64-tick segment history, 5-segment neck and 12-segment tail chains re-emitted per segment, head/jaw,
      body roll + wing-beat bob, flapping wings and legs, plus the separate eye-texture layer.
    - **Wither:** spawn-invulnerability scale and flickering `wither_invulnerable` texture, left/right side heads
      that track their server-assigned targets with vanilla yaw/pitch smoothing, ribcage/tail idle sway, and the
      scrolling energy-swirl armour overlay below half health.
    - **Iron golem:** attack / look-at-villager arm animations, walk sway (`setupTransforms`), and the
      low/medium/high crackiness overlays chosen from the synced health.
    - **Ravager:** attack lunge/jaw, stun wobble and roar jaw animations from entity events.
    - **Horse family:** grazing, angry, eating-mouth and tail-wag animation progress, baby leg variants, saddle
      straps shown only with a rider, and chests on donkeys/mules/llamas; camel reins with passengers and the dash
      head-pitch.
    - **Sheep** grazing neck/head cycle, **snow golem** pumpkin head (a 0.625-scaled carved-pumpkin block with a
      composited carved/side/top texture attached to the head, removed by shearing), **panda** worried-gene sitting
      + thunderstorm sky-gazing (with the product-gene coat selection), **axolotl** playing-dead and water/land/air
      swim and walk cycles with gill/tail motion, **parrot** jukebox PARTY dance (driven by jukebox play/stop level
      events), **salmon/tropical fish/pufferfish** renderer transforms, the **breeze** eye layer, **boat/chest-boat**
      paddling, and the **riding pose** (player legs/arms) with passenger flags.
  - **Feature layers & states:** tinted cat/wolf collars (dye colour from metadata), charged-creeper energy-swirl
    overlay, wither armour overlay (scrolling energy swirl), iron-golem crackiness, snow-golem pumpkin head, horse
    armor & saddles, pig/strider saddles, wolf armor, llama/trader-llama carpets, sitting/sleeping animals, resting
    bats, panda genes, shulker peek, and equipment/pose metadata on all humanoids.
  - **Metadata-driven variants:** cats (11 coats), wolves (9 variants + tame/angry textures), horses (6 coats x 4
    markings composited), parrots (5), rabbits (8 incl. killer rabbit), axolotls (5), frogs (3), pandas (7 genes),
    tropical fish (small/large bodies, base/pattern dyes and indexed pattern overlay composited), mooshroom
    (red/brown), fox (red/snow + sleeping texture), shulker (16 colours + peek), sheep (16 dyed wool colours on the
    `sheep#fur` layer + sheared state), strider (cold variant), pufferfish (3 puff models), slime/magma-cube size,
    goat horn flags, baby scaling, and the breeze's split base body + wind-shell overlay.
  - **Equipment:** the real vanilla armour layer models (`<mob>#outer_armor` / `#inner_armor`) render per equipped
    slot with the native `models/armor/*_layer_1/2.png` textures on every humanoid mob that supports armour (zombies,
    skeletons, piglins, zombie villagers, armour stands, ...); remote players and your own third-person body use the
    same armor textures. Main-hand **and off-hand** items (swords, bows, shields, blocks, ...) are drawn at the
    entity's hands.
  - **Other entities:** falling blocks and primed TNT render as textured block cubes from the block atlas; dropped
    items, projectiles and experience orbs are billboards/spinning items. Dropped item entities run the vanilla
    client-side `ItemEntity` simulation (0.04/tick gravity, water/lava buoyancy, AABB collision against blocks,
    ground friction/slipperiness, 0.98 drag) and snap to the server's occasional position/velocity syncs (item
    entities are only tracked every 20 ticks), so tossing items arcs and settles smoothly instead of jumping.
- **Frame-rate independent motion (smoothness):** simulation runs on a 20 Hz tick accumulator while rendering
  interpolates between ticks, so motion stays smooth at any frame rate (60 / 144 / uncapped):
  - the local player's camera position, eye, third-person body and obstruction raycast interpolate between the
    previous and current tick using the tick fraction (`tick_alpha`), so walking, jumping and flying no longer step
    at 20 Hz;
  - tracked entities and remote players use vanilla-style tracking interpolation (`bodyTrackingIncrements` /
    `headTrackingIncrements`): server move/rotate/head packets update targets, each tick advances 1/3 of the
    remaining distance/yaw/pitch toward them (1 step for other non-living entities like arrows/projectiles), and
    rendering lerps previous → current tick for position, yaw, pitch and head yaw; dropped items are simulated
    locally each tick instead (see Other entities above);
  - item/projectile/orb/falling-block/TNT positions, held-item hand anchors, entity name tags, crosshair entity
    rays and block-target rays all use the same interpolated transforms, and `PlayerPositionLook`-style correction
    packets shift or snap the interpolation start exactly like vanilla.
- **Combat feedback:** hurt flash (red tint), death tilt, swing animation, per-entity light, culling, and a
    crosshair entity raycast that sends attack / interact packets.
- **Particles:** `level_particles` (flame, smoke, hearts, crits, dust with colours, block texture fragments, ...) and
    block-break events spawn a client-side particle system rendered into the same world-item batch.
- **First-person hand & camera (vanilla `HeldItemRenderer`):** the empty main hand renders the Steve right arm
  + sleeve from the vanilla `PlayerEntityModel` pivot/cuboid/UV layout through the exact
  `renderArmHoldingItem` chain (arm-origin rotations, swing and equip offsets). Held block items are drawn as the
  block model cube with the `block/block.json` first-person display transform; other items are drawn as the
  `item/generated` / `item/handheld` / `item/handheld_rod` model quad with the exact vanilla first-person display
  transforms (translation ×1/16, rotationXYZ, scale, −0.5 centring), including the mirrored offhand transforms.
  Both hands use the vanilla equip dip (0.4/tick, displayed stack switches below 0.1) on slot changes and offhand
  swaps, the `applySwingOffset` swing animation on attack/use/drop, the vanilla fixed 70° hand projection (compensated
  when the world FOV / sprint FOV boost differs), and view-space coordinates lit by the light at the player's eye.
  Walk bobbing uses the vanilla `bobView` formula (`horizontalSpeed` / `strideDistance` accumulators applied to
  both the world camera and the hand). **`F5` cycles the camera**: first person → third person behind (with
  obstruction pull-in) → third person in front; in third person your own body, armour, main-hand and offhand items
  are rendered with the same system as remote players.
- Baked ambient occlusion, hidden-face culling, translucent water with wave normals, Fresnel reflection and sun
  glitter, underwater flag, procedural sky with HDR sun/moon, stars, drifting fast or optional Perlin-Worley
  volumetric clouds, sun-tinted fog, emissive blocks, foliage lighting and the optional HDR/shadow-map/bloom/tonemap
  post-processing path (Graphics & HUD → Advanced Lighting).

### Singleplayer worlds
- The permanent **Launcher** and the main menu's **SINGLEPLAYER** tab both list your worlds: create one (name, optional
  seed, Survival or Creative), play it, or **delete** it (with an inline Confirm/Cancel step). Worlds are stored under
  `<data dir>/saves/<slug>/` with `world.json` metadata next to the vanilla world folder; deleting removes the whole
  folder (read-only leftovers are cleared and the delete is refused for invalid folder names).
- Playing a world starts the official vanilla 1.21.1 server jar locally on `127.0.0.1` on a free port with that world
  folder and joins it through the normal protocol — the same idea as the vanilla client's integrated server, without
  bundling any Mojang code. The server jar (~50 MB) is downloaded once from Mojang's public version manifest and cached
  in `<data dir>/versions/1.21.1/server.jar`.
- **Java 21:** RustCraft looks for a bundled runtime next to `RustCraft.exe` (`runtime\bin\java.exe`, installed by
  RustCraft-Setup when no Java 21 was found at install time), then `RUSTCRAFT_JAVA`, a runtime under
  `<data dir>\runtime\java21`, `java` on `PATH` and common JDK/JRE install folders; the launcher shows which one is in
  use. The server runs with G1GC pause tuning and the launcher picks a lighter local-server profile on low-end
  machines (integrated GPU or ≤ 4 logical cores: view distance capped at 8, simulation distance 4) so animals and mobs
  keep ticking smoothly.
- The game shows live launch progress (checking Java, downloading, starting the server, loading the world) and connects
  automatically when the server answers. Leaving the world (Disconnect, closing the window) saves and stops the local
  server cleanly; if RustCraft was killed, the next launch reaps the stale server process from `server.pid`.
- Because the world runs on the real vanilla server you get vanilla world generation, mobs, block updates, redstone,
  loot, weather, the Nether and the End. `--world <NAME>` opens or creates a world directly from the command line.

### Gameplay
- First-person movement with collision, sneaking, swimming, jumping, **ladder/vine climbing** and creative
  flight (double-tap Space when the server allows it).
- **Sprinting** follows the vanilla `ClientPlayerEntity` state machine: start by holding Left Ctrl while moving
  forward or by double-tapping `W` within 7 ticks; stop on releasing forward, sneaking, flying, entering water,
  hitting a wall or low hunger. Sprinting uses the 1.3× ground speed and sprint-jump boost, widens the FOV to 1.15×
  (smoothed, 0.5/tick like `GameRenderer.updateFovMultiplier`), spawns block-dust sprint particles at the feet and
  syncs `START_SPRINTING` / `STOP_SPRINTING` (and sneak press/release) via `player_command` packets.
- **Offhand & dropping items:** `F` swaps the selected hotbar item with the offhand (`player_action`
  `SWAP_ITEM_WITH_OFFHAND`); the offhand item renders in the first-person left hand and in third person, and an
  empty main hand uses the offhand for block placement / entity interaction (`use_item_on`/`interact`/`swing` hand
  id 1). `Q` drops one item and `Ctrl+Q` the whole stack from the selected slot (`player_action`
  `DROP_ITEM`/`DROP_ALL_ITEMS`) with the vanilla hand swing; the hotbar updates optimistically in survival, while
  creative drops restore the creative slot so stacks are not consumed. In the inventory/container screens `Q` /
  `Ctrl+Q` drop from the hovered slot and `F` swaps it with the offhand (`click_slot` THROW / SWAP 40).
- Voxel DDA raycasting with block outline and target tooltip; hold-to-break with per-block hardness timing;
  right-click placement (with player-overlap and replacement checks) and interaction with block entities. While a
  block is being broken the hand keeps swinging in the vanilla 6-tick mining loop (`swingHand` restarts at the
  half-way point until the block breaks).
- **Client-side lighting updates:** block edits (`block_update` / `section_blocks_update`) re-light the affected
  area locally with a sky + block light flood-fill engine over the chunk nibble arrays (using each block's
  `filterLight` opacity and `emitLight` luminance, supporting direct-sky columns, light removal and re-propagation
  across loaded chunks, exactly like the vanilla client's own light engine) and remesh every chunk whose light or
  blocks changed plus its neighbours. This means breaking or placing blocks immediately lights revealed faces,
  opens sun shafts, creates shadows and propagates torches/glowstone; `light_update` packets from the server (which
  vanilla only sends for chunks at the view-distance edge) are still applied on top as authoritative corrections.
- **Entity combat & interaction:** the crosshair ray also tests entity bounding boxes; left-click attacks the targeted
  mob/player (`interact` action 1, with a swing animation and attack cadence) and right-click interacts (`interact`
  action 0); block targeting is skipped while an entity is closer than the block.
- **Inventory & containers:** a full survival inventory screen (armour, offhand, 2x2 crafting grid with output slot,
  9x3 main inventory, hotbar) and generic server-container screens (chest, barrel, shulker box, hopper, dispenser, etc.
  sized from the server's slot count). Item icons, stack counts, hover names (including item custom names) and the
  carried stack follow the cursor. Left-click picks/places/swaps, right-click splits, Shift-click quick-moves, number
  keys swap with the hotbar, `F` swaps the hovered slot with the offhand, `Q` / `Ctrl+Q` throw one / the whole stack
  from the hovered slot, and the carried-stack button drops the cursor stack. Creative mode keeps its searchable item
  palette when no container is open; creative hotbar slots and the offhand stay in sync through the server's window-0
  slot updates.
- **Special container screens (1.21.1 menu registry):** dedicated, server-synchronised UIs for the **crafting table**
  (3x3 grid), **anvil** (rename field with live `rename_item`, enchantment cost, XP level), **enchanting table**
  (three offers from the server's enchantment powers/seed, lapis + level checks via `container_button_click`),
  **brewing stand** (bottles, ingredient, blaze-powder fuel bar and live brew progress), **furnace / blast furnace /
  smoker** (flame and cook progress), **grindstone**, **stonecutter** (paged recipe grid built from the server's
  `update_recipes` stonecutting list, filtered and sorted like vanilla `RecipeManager.getAllMatches`, button ids match
  the server's recipe indices), **loom** (banner patterns from the client jar's `banner_pattern` tags, paged grid),
  **cartography table**, **smithing table** (template / base / addition / result), **crafter** (disabled-slot X
  overlays from the properties; clicking an empty slot toggles it through `container_slot_state_changed`),
  **villager trading** (offer list with live demand/special prices, uses, out-of-stock, paged list, trade selection via
  `select_trade`, auto-fill, XP bar + villager level, optimistic uses/XP prediction when taking a result),
  **beacon** (payment slot, pyramid level, tier-appropriate primary powers, level-II secondary toggle, `set_beacon`
  with raw effect ids, Reset/Done) and **mount inventories** (`horse_screen_open`: saddle, horse armor/carpet, and
  saddlebag columns for donkeys/mules/llamas). Screen titles and chat components resolve translatable keys against
  the client jar's `en_us.json` language table.
- **Signs & books:** the in-game **sign editor** opens from `open_sign_editor` for front/back faces with the sign's
  existing text loaded from chunk block-entity NBT or `block_entity_data`, four line fields (Enter advances, Done/Esc
  saves via `sign_update`) and hanging-sign hint; edited signs update optimistically and the server's
  `block_entity_data` refreshes them. **Signs render in-world** with their full wood/hanging models (built from the
  vanilla sign texture sheets) and their text on front and back faces through a dedicated font pipeline that samples
  the vanilla `ascii.png` glyph sheet, using vanilla's sign-text transforms, dye colours and glowing-ink scaling.
  **Written books** open in a reader (`open_book`) with title, author, copied-generation note and page navigation;
  **writable books** open the book editor locally (right-click a book or in the air) with up to 100 pages / 1024
  characters per page, page add/delete/navigation, unsigned save on Esc/Done (`edit_book` without title) and a signing
  step that sends the title so the server converts the writable book into a signed written book.
- Death screen with working Respawn / Disconnect, freeing the cursor while dead and re-capturing it on respawn.
- Chat and commands (`T` or `/`), chat history overlay, full chat screen, autocomplete-free but functional command entry.
- Hotbar, health/food/XP HUD, item name toast, target name, break progress, player list (`Tab`), F1 key help.

### Sound effects
- Vanilla sound events are resolved through the official 1.21.1 sound-event registry (embedded, generated from the
  data generator's `registries.json`) and `sounds.json` + OGG Vorbis clips downloaded on demand and cached under the
  data directory. Objects are fetched from Mojang's hash-addressed asset CDN first; because that host currently
  answers 404 for many 1.21.1 sound objects, RustCraft then falls back to community mirrors of the official asset
  index (`InventivetalentDev/minecraft-assets` via raw.githubusercontent.com and jsDelivr). Every downloaded clip is
  verified against the official index SHA-1 before it is decoded or cached.
- Playback is decoded in-process with `lewton` and mixed on a `cpal` output stream (dedicated loader + mixer threads),
  with distance attenuation, master volume in `Graphics & HUD` and variant/weight selection, including `type: event`
  redirects and fallback sound types for crops/buds.
- Client-side events use the real clips too: block break (from `level_event` 2001, mapped from the block's vanilla
  sound type: stone, wood, grass, gravel, sand, glass, wool, metal, snow, deepslate, copper, ...), repeated block hit
  thumps while mining, footsteps and landing sounds from the block underfoot, attack swings, local player hurt/death
  and menu/overlay UI clicks (`ui.button.click`). Server-sent `sound`/`sound_entity` packets cover entities, doors,
  chests, note blocks, pickups and everything else the server announces.
- If the sound files cannot be fetched (offline, or all sources are unreachable), RustCraft falls back to a small
  procedural synthesizer for common events (block break/place/step, clicks, hurt, pickups/level-up, explosions, water,
  eating...) so the game is never silent. Jukebox records (`LEVEL_EVENT` 1010/1011) play their vanilla `music_disc.*`
  tracks, background music rotates dimension-appropriate `music.*` events (paused while a record plays, with a
  separate **Music & discs** slider), and `stop_sound` packets stop matching events.

### The built-in optimizer
RustCraft's optimizer is not a wrapper around another launcher — every feature is part of its own engine:

| Optimization | What it does |
| --- | --- |
| **Parallel chunk meshing** | A worker pool bakes chunk meshes off the game thread from immutable `Arc<Chunk>` snapshots. Placement is topology-aware: on hybrid CPUs (Intel 12th gen+: P-cores + E-cores) it runs one worker per E-core, pinned at below-normal priority, so the P-cores stay free for the game/render thread; on homogeneous CPUs it pins one worker per physical core except the first (e.g. a single worker on a 2C/4T laptop) so the game thread keeps a core of its own; single-core/unknown hosts fall back to OS placement. The mesher pre-bakes the 3x3 neighborhood into a flat state table, so the inner loop has no hash lookups, block-name searches or per-corner heap allocations, and it is compiled with AVX2/FMA/BMI2 for runtime selection on CPUs that support it. Stale jobs are version-checked and dropped. |
| **Hidden-face culling** | Only block faces exposed to air/transparent neighbours become quads. Emissive blocks and same-block glass/leaves/water/ice neighbours use explicit rules. |
| **Baked ambient occlusion + smooth light** | Per-vertex AO and smooth sky/block light are computed once at mesh time and packed into the vertex stream (no extra lighting pass). |
| **Frustum + distance culling** | Each frame, chunk AABBs are tested against the six frustum planes and the effective render distance; skipped chunks are reported live. Players are culled the same way. |
| **Time-sliced GPU uploads** | Finished meshes go through an upload queue with a budget of 5 uploads/frame (2/frame when the frame budget is already strained). |
| **Dynamic resolution scaling** | Engine-native render-scale adjustment (0.50×–1.00×) targeting a configurable FPS goal, followed by a contrast-adaptive sharpening blit. HUD stays native. |
| **Adaptive render distance** | In Performance mode, sustained frame overruns trim the visible chunk radius (with recovery hysteresis) without touching the server. |
| **Cloud modes** | Fast clouds sample the vanilla `clouds.png` cell grid with a DDA (3–5 steps through the 4-block slab for typical sky pixels; at most 28 on integrated GPUs; a single shader branch skips them entirely when clouds are off). Realistic Clouds lazily builds a 96³ Perlin-Worley volume once, marches 64 steps (36 on integrated GPUs) through the cumulus deck with three-probe lighting and early termination, and costs nothing when disabled. |
| **Optional HDR pipeline** | The default scene target is 8-bit sRGB (`Rgba8UnormSrgb`), so the default blit only reads 4 bytes/pixel and the optional bloom/shadow passes are never encoded. Advanced Lighting switches the target to linear `Rgba16Float`, uses the vanilla-faithful light model (fixed face shading, sky/block lightmap curves, warm torches, twilight palette), and adds a depth-only sun shadow pass (2048², or 1024² on integrated GPUs; nearby chunks only, disabled below ~2° sun elevation), a soft shadowed sun kicker, quarter-resolution bloom (two blur iterations, one on integrated GPUs; subtle strength, output stays vanilla-coloured) and a shoulder tonemap in the blit with no colour grade. Both optional features default to off. |
| **Optimizer modes** | Quality, Balanced and Performance presets on the main menu and in-game. |
| **Live telemetry** | Responsive FPS (last ~0.35 s window, so the HUD reading reacts right away; the debug overlay also shows the long-window average), average/p99 frame time, mesh timings, per-frame visible/culled chunks, draw calls, triangle split (opaque/cutout/water/players), GPU mesh memory and an optimizer action log. |
| **Mob-heavy scenes & hit registration** | Entity animation state machines and the metadata pre-pass run at 20 Hz in the game-tick loop instead of every rendered frame (only lightweight age/walk blending is per-frame), the look/entity raycast is refreshed before clicks are handled (no one-frame targeting lag), fresh clicks always attack immediately without waiting for the repeat cooldown, and the local vanilla server uses G1GC pause tuning plus a lighter view/simulation profile on integrated-GPU / ≤ 4-thread machines (simulation distance 4). |

Measured locally while developing (RTX 3060, Ryzen 5 5600, Windows 11, 1280×800 window, render distance 10, vanilla
1.21.1 server): ~180 FPS average, ~5.6 ms frame time, 300+ stored chunks, 100–130 visible chunks per frame, 6–8
worker threads. These numbers are scene- and hardware-dependent; the F3 overlay and Performance panel report live
values on your machine.

---

## Quick start (Windows)

```powershell
# Build and run (Release build strongly recommended). No jar needs to be installed beforehand:
# on first launch RustCraft opens its permanent launcher and can download the official
# Minecraft: Java Edition 1.21.1 client jar from Mojang directly.
cargo run --release
```

- **Permanent built-in launcher:** RustCraft always opens on its launcher screen (unless started with `--connect` /
  `--world`), and the main menu's **Launcher** button reopens it any time. It has a **version dropdown** (currently
  **Minecraft 1.21.1**, protocol 767, the only supported version; future versions appear in the same list), a big
  **Launch RustCraft / Install 1.21.1 & Launch** button, the 1.21.1 files card with **Install / Reinstall 1.21.1**,
  Java 21 runtime status, and your worlds list with **Play** and **Delete** (Confirm/Cancel).
  - **Install / Launch:** when no client jar is present, Install downloads the official client jar (~26 MB) from
    Mojang's public version manifest (`piston-meta.mojang.com` → version file → `piston-data.mojang.com`), shows live
    progress, verifies SHA-1 and caches it at `<data dir>\assets\minecraft-client.jar` (default
    `%APPDATA%\RustCraft\RustCraft\data\assets\minecraft-client.jar`), then loads the vanilla assets. Launching with
    the jar already installed loads it and opens the main menu; later launches reuse the cached jar.
  - **Reinstall 1.21.1:** deletes the cached client jar and singleplayer server jar and downloads fresh, SHA-1
    verified copies (the server jar is best-effort; singleplayer retries it on demand). Use it to repair a corrupt or
    partially downloaded install; progress and errors are shown inline.
- **Bundled Java 21:** the Windows installer includes a compact Java 21 runtime (built with `jlink`, ~59 MB
  extracted) and extracts it to `<install dir>\runtime` only when no Java 21+ is found on `PATH`, so machines that
  already have Java 21 keep the small footprint. Singleplayer finds the bundled runtime automatically.
- **Headless download:** `RustCraft.exe --download-assets` fetches and verifies the jar (into `<data dir>\assets`, or
  `--data-dir <path>`) without opening a window - handy for scripts and CI.
- **Existing jars still work:** an explicit `--client-jar <path>`, `RUSTCRAFT_MC_JAR`,
  `assets\minecraft-client.jar` next to `RustCraft.exe` or in the working directory, a Fabric Loom cache copy
  (`%USERPROFILE%\.gradle\caches\fabric-loom\1.21.1\minecraft-client.jar`), a local Minecraft installation
  (`%APPDATA%\.minecraft\versions\1.21.1\1.21.1.jar`) and the original `scripts/setup.ps1` PowerShell helper are all
  detected automatically. RustCraft never redistributes Mojang assets or code; the client jar is downloaded straight
  from Mojang's servers at your request. You still need your own copy of Minecraft for any server that requires a
  legitimate account.

On Linux/macOS, build the same crate; the built-in launcher / `--download-assets` work there too, or point
`--client-jar` at a 1.21.1 client jar. (Development and testing so far were done on Windows; the bundled
Java 21 runtime in the installer is Windows-only.)

### Connecting

- The server list opens after pressing **LAUNCH RUSTCRAFT** in the launcher. **Local Test Server**
  (`127.0.0.1:25565`) and **Hypixel** are pre-filled; add, delete, double-click or use Direct Connect.
- Launch straight into a server with `cargo run --release -- --connect 127.0.0.1:25565 --username RustCraft`
  (skips the launcher).
- **Singleplayer:** open the **SINGLEPLAYER** tab (or use the Play button on the launcher's world list), create a world
  and press **Create & Play** (or click **Play** on an existing one), or run `cargo run --release -- --world "My World"`.
  The installer bundles Java 21 when no Java 21 is installed (a system Java 21 or `RUSTCRAFT_JAVA` also works); the
  vanilla server jar is downloaded on first use. You can also start an offline-mode server yourself and connect with
  `--connect`.
- **Online-mode servers:** click **Sign in with Microsoft** in the Play panel, open `https://www.microsoft.com/link`
  and enter the one-time code shown in RustCraft. After approval the account name replaces the username and the session
  token is used for future joins (saved in `account.json`; tokens last about a day, sign in again when expired).
  `RUSTCRAFT_ACCESS_TOKEN` (Minecraft session access token) + `RUSTCRAFT_UUID` (32 hex characters) override the signed-in
  account when both are set.
- Offline-mode servers need no account; the username is sent as-is. Change it in the Play panel or in
  **Settings → Account** (main menu **Settings** button top-right, or `Esc` in-game): usernames are limited to
  **16 characters** (Minecraft's limit) in the text field, in `settings.json`, via `--username`/`RUSTCRAFT_USERNAME`
  and when connecting. The Account tab also shows the Microsoft sign-in state.
- The **Hypixel** entry can be pinged; joining it needs a valid online-mode account.
- **Settings:** the **Settings** button (top-right of the main menu) opens the same tabs as the in-game `Esc` menu —
  Performance, Graphics & HUD, **Account** (username, Microsoft account status), **Controls** (rebindable keyboard
  bindings, reset to defaults) and About/updates. `Esc` or **Back to menu** closes it.

### Installer & auto-updates

- **Installer:** `RustCraft-Setup-<version>.exe` is built with Inno Setup from `installer/rustcraft.iss`. It installs
  per-user into `%LOCALAPPDATA%\Programs\RustCraft` (no admin prompt), creates a Start Menu shortcut and an optional
  desktop shortcut, registers an uninstaller in Windows Settings → Apps, and bundles `RustCraft.exe`, `README.txt`,
  `RustCraft.ico` and `scripts\setup.ps1`. It also carries a compact **Java 21 runtime** (built by
  `scripts\build_runtime.ps1` with JDK 21's `jlink`) that is extracted to `runtime\` only when no Java 21+ is found
  on `PATH`, so singleplayer works on machines without Java. Settings, worlds, accounts and resource packs stay in the
  data folder (`%APPDATA%\RustCraft\RustCraft\data` by default) and are never touched by updates. Vanilla assets are
  still not redistributed: the built-in launcher downloads the official 1.21.1 client jar from Mojang on demand
  (SHA-1 verified, cached under the data folder); existing jars (`%APPDATA%\.minecraft\versions\1.21.1\1.21.1.jar`,
  `assets\minecraft-client.jar` next to the exe, `--client-jar <path>`) are detected automatically. `RustCraft.exe
  --download-assets` performs the download headlessly.
- **Auto-updates:** on startup RustCraft checks the latest release at
  `https://api.github.com/repos/NASAModded/rustcraft/releases/latest` on a background thread (15 s timeout, never
  blocks the game). When a newer version exists the main menu shows an update banner (**Install now** / **What's new**
  / **Later**) and the optimizer panel shows a compact **Updates** row with **Install**; the pause menu's **About**
  tab has the full update card with release notes, a manual **Check for updates** button and the "Automatically check
  for updates on startup" switch (on by default, saved as `auto_update` in `settings.json`). **Install now**
  downloads `RustCraft-Setup-<version>.exe` to `%TEMP%\RustCraft-Update` with a progress bar, verifies the size and
  PE header, saves settings, stops the local vanilla server, launches the installer silently
  (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS`) after a short delay and exits; the installer
  upgrades the per-user install and starts the new version again. Only HTTPS URLs (plus loopback HTTP for the test
  override) are accepted.
- **Update flags / env:** `--no-update` skips the startup check, `--check-update` prints whether a newer release is
  available and exits, and `--update-feed <URL>` (or `RUSTCRAFT_UPDATE_FEED`) points the checker at another release
  JSON feed for testing; `RUSTCRAFT_UPDATE_DRY_RUN=1` downloads the installer without launching it.
- **Environment variables:** `RUSTCRAFT_MC_JAR`, `RUSTCRAFT_USERNAME`, `RUSTCRAFT_DATA_DIR`,
  `RUSTCRAFT_ACCESS_TOKEN` and `RUSTCRAFT_UUID` are used; the legacy `FERRITE_*` names are still read as fallbacks.
- **Publishing a release:** bump `version` in `Cargo.toml`, run `cargo build --release`, copy
  `target\release\rustcraft.exe` to `dist\RustCraft.exe`, run
  `powershell -ExecutionPolicy Bypass -File scripts\build_installer.ps1` (writes
  `dist\RustCraft-Setup-<version>.exe` and `dist\SHA256SUMS.txt`), tag `v<version>`, and publish a GitHub Release
  with the installer, portable exe and `SHA256SUMS.txt` attached. The updater always reads the newest
  non-prerelease release and picks the `RustCraft-Setup*.exe` asset.

Useful flags: `--world <name>` (open or create a singleplayer world), `--ping host:port`, `--probe host:port`,
`--probe-game host:port`, `--assets-test`, `--debug`, `--perf`, `--open-perf`, `--data-dir <dir>`,
`--width <px> --height <px>`, `--quit-after <seconds>`, `--check-update`, `--no-update`,
`--update-feed <url>`. Run `rustcraft --help` for details.

---

## Controls

All keyboard bindings can be changed in **Settings → Controls**: click a key button, then press the new
key (`Esc` cancels); if the key is already used by another action, the two actions swap keys. **Reset to
defaults** restores the table below, and bindings are saved in `settings.json` (`keybindings`). Settings
opens from the **Settings** button in the top-right of the main menu or with `Esc` in-game. Rebound keys
are used everywhere, including inventory/container shortcuts (hotbar slots, drop, offhand swap), the
`F1` key hints overlay and the `F3` debug chip. Mouse buttons, `Esc`, `Enter` and `Shift`-click are fixed.

| Input (default) | Action |
| --- | --- |
| `W A S D` | Move |
| `Space` | Jump / swim up / climb ladder; **double-tap** to toggle creative flight |
| `Left Shift` | Sneak / fly down / climb down |
| `Left Ctrl` | Sprint (hold while moving forward; double-tap `W` also starts sprinting) |
| `F` | Swap the selected hotbar item with the offhand (in the inventory: swap the hovered slot) |
| `Q` | Drop one item from the selected slot (in the inventory: from the hovered slot) |
| `Ctrl+Q` | Drop the whole selected stack (in the inventory: the hovered stack) |
| `F5` | Cycle camera: first person → third person (behind) → third person (front) |
| Left mouse | Attack targeted entity, or break the targeted block (hold to repeat); pick up / place / swap items in the inventory |
| Right mouse | Interact with targeted entity or block (chests, doors…), or place the selected block (offhand when the main hand is empty); split stacks in the inventory |
| `Shift` + click | Quick-move a stack between container and inventory |
| `1`–`9` / mouse wheel | Select hotbar slot; while hovering an inventory slot: swap with that hotbar slot |
| `E` | Open/close inventory, crafting or the active container; `Esc` also closes containers |
| `T` or `/` | Open chat / command input |
| `Enter` | Send chat or command |
| `Tab` (hold) | Player list |
| `F3` | Detailed optimizer + debug overlay |
| `F1` | Key hints overlay |
| `Esc` | Pause / release mouse / close overlays; opens the Performance panel |

---

## Architecture

```
src/
  main.rs              CLI, jar discovery (data-dir cache, --client-jar, env, .minecraft), diagnostics
  app.rs               winit ApplicationHandler, pointer capture, input, egui/wgpu frame loop, launcher handoff
  launcher.rs          permanent launcher: version dropdown, Install / Reinstall 1.21.1 (official client + server jars, SHA-1), Java 21 status, worlds list with Play/Delete, first-run setup
  audio.rs             sound event table, asset-index/object downloader with CDN + mirror fallback and SHA-1 verification, block sound-type mapping, Vorbis decode, mixer, synth fallback
  ui.rs                server list, Microsoft sign-in modal, HUD, boss bars, scoreboard, titles, chat,
                       survival/creative inventory, sign editor, book editor/viewer, Settings (Performance,
                       Graphics & HUD, Account/username, Controls, About & updates) from menu or in-game pause
  keys.rs              rebindable key bindings: defaults, action list, swap-on-conflict rebinding, key-name tables
  ui/screens.rs        special 1.21.1 container screens (anvil, beacon, brewing, furnace family, crafter, enchanting,
                       grindstone, cartography, smithing, stonecutter, loom, merchant, lectern, horse, crafting table)
  recipes.rs           update_recipes parser (skips all 1.21.1 recipe serializers), stonecutting list + vanilla sort order
  update.rs            GitHub Releases update checker, installer download with progress, silent-install launcher, --check-update
  game.rs              protocol play-state handling, world/GPU queue, physics, entities/equipment/particles,
                       resource-pack pipeline, remote players, skins, scoreboard/titles/boss bars, sounds, raycast,
                       combat/actions, camera modes, chat
  local.rs             singleplayer worlds: world list/metadata, robust world deletion, local-server profile (low-end tuning), Java 21 runtime discovery (bundled/system), server jar download, local server process with G1GC flags
  perf.rs              settings, optimizer modes, frame-time stats, adaptive resolution / render distance
  hybrid.rs            CPU topology detection (Intel P/E cores, physical cores) + worker placement / pinning helpers
  simd.rs              runtime x86-64 AVX2/FMA/BMI2 dispatch for the mesher, chunk unpacking and light engine
  math.rs              column-major matrix/vector math, camera, frustum planes + AABB tests
  nbt.rs               network NBT reader/skipper + chat component flattening / translation handling
  mc/
    proto.rs           varint/varlong/string/UUID/position readers + writer
    ids.rs             official 1.21.1 packet IDs (from the vanilla data generator report)
    crypto.rs          AES-128-CFB8 streaming cipher, DER RSA PKCS#1 v1.5, Mojang server hash + session join
    auth.rs            Microsoft OAuth 2.0 device-code flow -> Xbox Live -> XSTS -> Minecraft profile
    status.rs          server list ping
    client.rs          login/config/play state machine, framing, compression, encryption, play reader/writer
    slot.rs            1.21.1 ItemStack + data-component patch parser (inventory sync)
  world/
    registry.rs        embedded official block-state/item registry (26,684 states, 1,333 items, 1,060 blocks)
  shapes.rs          per-state collision-shape table (full blocks, slabs, stairs, fences, walls, doors, panes, ...)
    assets.rs          client-jar resource loader, texture atlas, blockstate/model baker, chest + sign geometry, iso icons
    chunk.rs           chunk storage + paletted-container decoder + light + section block updates + sign block entities
    signs.rs           sign block-entity NBT (front/back messages, dye colour, glowing, waxed) + dye colour tables
    mesh.rs            hidden-face culling, AO, smooth light, quad emission, 28-byte vertex format
    mesher.rs          background mesh worker pool (topology-aware core pinning)
  render/
    mod.rs             shared render bridge, settings, feedback, sky/time-of-day palette
    renderer.rs        HDR offscreen scene target, 2048² sun shadow map + depth pass, bloom chain, pipelines, skins/armor/overlay layers, mobs, dropped/held items, hand, GPU chunk cache, 96³ cloud noise volume (parallel build), vanilla cloud-cell grid, atlas hot-swap, blit
    player.rs          first-person arm, player mesh builder (skin UVs, slim/wide arms, armor layers), mob mesh/armor wiring, held item cubes
    vmodel.rs          packed vanilla entity model data (vanilla_models.bin) + ModelPart-compatible transform hierarchy renderer + baby transforms
    poses.rs           per-mob pose/animation rules ported from vanilla setAngles/animateModel, keyframe state wiring, variant layer selection, AnimalModel baby specs
    vanim.rs           vanilla keyframe animation data (vanilla_anims.bin) + AnimationHelper-compatible evaluator (linear/Catmull-Rom cubic)
    entities.rs        dropped/held item meshes, mob definition table (101 vanilla layers, textures, scales, armor prefixes), armor ids
    particles.rs       procedural particle sprites + block-fragment billboards
    shader.wgsl        sky (vanilla cell clouds via clouds.png DDA + optional Perlin-Worley volumetric ray-march), HDR sun/moon, PCF sun-shadow lookup, vanilla-faithful light model (default + advanced path, fixed face shading, canopy/plant lighting), cutout/item atlas, water (waves/Fresnel/shadows), player shader
    shadow.wgsl        sun shadow map depth-only pass (opaque + alpha-tested cutout chunks)
    text.wgsl          in-world sign text glyph quads sampled from the vanilla ascii.png font sheet
    blit.wgsl          fullscreen sharpen/upscale blit, bloom composite, luminance-preserving shoulder tonemap (no colour grade)
    post.wgsl          quarter-resolution bloom bright-pass extract + separable Gaussian blur passes
resources/
  registry.json        generated block-state table, block metadata and item IDs for 1.21.1
  sound_events.json    official 1.21.1 sound-event registry id -> name table
  entity_types.json    official 1.21.1 entity-type registry id -> name table
  particle_types.json  official 1.21.1 particle-type registry id -> name table
scripts/setup.ps1      optional PowerShell helper that fetches/verifies a 1.21.1 client jar (the app can download it itself)
scripts/build_installer.ps1  builds the bundled Java 21 runtime, the Inno Setup installer + SHA256SUMS.txt into dist/
scripts/build_runtime.ps1    builds the compact Java 21 runtime (jlink) that the installer bundles when no Java 21 is installed
scripts/pack_vanilla_models.js  packs the vanilla entity model dump into src/render/vanilla_models.bin
installer/rustcraft.iss  Inno Setup script (per-user install, shortcuts, uninstaller, conditional bundled Java 21)
installer/icon.ico     RustCraft app/shortcut/installer icon
docs/                  screenshots used in this README
```

Block states, block metadata and item IDs in `resources/registry.json`, and the sound-event table in
`resources/sound_events.json`, were generated from the official 1.21.1 data generator reports (`blocks.json`,
`registries.json`, `packets.json`) and public Minecraft data metadata for hardness/bounding boxes. The entity model
geometry in `src/render/vanilla_models.bin` (part pivots, rotations, cuboid quads and UVs) was extracted from the
1.21.1 client's own entity model definitions so mobs match vanilla 1:1; it contains geometry/UV data only. All textures,
block model JSON, language strings and HUD sprites are read from the official 1.21.1 client jar at runtime (downloaded
from Mojang by the built-in launcher or `--download-assets`, or supplied via `--client-jar`); sounds are fetched
from Mojang's asset CDN on demand. No Mojang assets or code are redistributed with RustCraft.

---

## Toward full vanilla support & more versions

RustCraft targets **seamless vanilla parity on 1.21.1 first**, then additional Java Edition versions. The current
structure keeps version-specific facts together so that can happen without a rewrite:

- `mc/ids.rs` and `resources/sound_events.json` and `resources/registry.json` are generated from vanilla data-generator
  reports; adding a version means adding a version profile (protocol number, packet id tables, registry tables)
  selected at handshake time. Today the 1.21.1 profile is compiled in.
- World, chunk, light, player and UI systems are already version-agnostic; the main version-specific pieces are packet
  layouts, registry ids and per-version asset lookups.

Planned order of work:

Done so far toward that goal: singleplayer worlds (real vanilla worldgen through a local server), vanilla
first-person hand rendering (`HeldItemRenderer` arm/held-item transforms, equip dip, swing and view bobbing),
sprinting (state machine, FOV boost, dust particles, server sync), offhand swap/use, item dropping, client-side
sky/block relighting on block edits, local dropped-item physics, continuous mining swing, improved water shading,
optional Perlin-Worley volumetric clouds and an optional shader-style lighting path (vanilla-faithful light model,
2048² PCF sun shadow map with soft sun shadows, HDR sky/fog, subtle bloom, shoulder tonemap), a Windows setup
installer with a bundled Java 21 runtime and GitHub Releases auto-updates,
a permanent launcher (version dropdown, Install / Reinstall 1.21.1, Java status, worlds with Play/Delete) that
downloads the official Minecraft 1.21.1 client jar from Mojang (progress, SHA-1 check, cached in the data folder;
`--download-assets` for headless use),
third-person camera with
your own armored body, dropped items and projectiles,
**every mob type in 1.21.1 rendered with its exact vanilla model geometry and textures** (humanoids, villagers/illagers
with composited outfits, animals, ocean life, nether mobs, warden, wither, ender dragon, vehicles), vanilla armor layer
models, **metadata-driven variants, wool colours, AnimalModel baby transforms, sitting/sleeping/armor-stand poses**,
the imported vanilla keyframe animations, the ender-dragon segment-chain renderer, wither side-head tracking, riding
poses and the sheep/horse/panda/parrot/ravager/golem/axolotl/boat animation work, off-hand items,
minecarts/boats/falling blocks/TNT, particles, live server resource-pack download + application
(hot-swapped textures/models/lang), chest models, live light/section updates, Microsoft device-code sign-in with
refresh tokens, sound effects, boss bars, scoreboards and titles, slot parsing for trims/banner patterns/
instruments/jukebox data, **special container UIs** (crafter, anvil, enchanting, brewing, furnace family, grindstone,
cartography, smithing, stonecutter, loom, villager trading, beacon, lectern, horse inventory, crafting table),
**sign editing and in-world sign text rendering**, and **book reading/editing/signing** (including lecterns).

Also done in 0.7.0: **per-state collision shapes** (slabs, stairs, fences, walls, fence gates, doors, trapdoors,
panes, beds, chests, hoppers, cauldrons, snow layers, carpets and more) with 0.6-block step-up, sneaking edge
protection and cobweb slowdown; **client-side block placement prediction**; **3D extruded generated item models**
with enchantment glint sheen, dyed-leather tinting and potion/tipped-arrow liquid colours; **synthetic block-entity
models** for coloured shulker boxes, beds, banners (base colour + pole), mob/player heads and skulls (default Steve
for player heads), decorated pots and bell bodies; **item frames** and entity-texture billboards for shulker bullets,
llama spit, evoker fangs and fishing bobbers; **jukebox music discs, background music with a Music & discs volume
slider, and stop-sound packet handling**; and a **client resource pack manager** (`Settings -> Graphics & HUD ->
Resource Packs`, folder/zip packs, server packs on top) including pack `sounds.json` event and OGG file overrides.

1. **Remaining vanilla parity (1.21.1):** paintings, display entities and map art; chat signing / profile keys
   for strict online servers; elytra and vehicle steering; armor trim rendering and block-predicate/tool
   components; the remaining mob/animation edge cases below.
2. **Version layer:** runtime version profiles generated from each version's data-generator reports, with 1.21.x
   first (1.21 → 1.21.1 is mostly identical) and older/newer releases after. Singleplayer would download the matching
   server jar per version from the same profile.
3. **Account polish:** persistent token refresh for Microsoft accounts, better error reporting for Xbox/family settings.

---

## Known limitations (honest scope)

- **Protocol version:** supports Minecraft: Java Edition **1.21.1 (767)**. Other protocol versions are rejected; 26.x is not supported.
- **Entities:** every living mob in the 1.21.1 registry is drawn with its **exact vanilla model geometry and
  texture** (101 definitions, including armour stands and the zombie giant), plus dropped items, projectiles,
  experience orbs, minecarts, boats, falling blocks and primed TNT. Metadata drives variants, wool colours, baby
  transforms, equipment and poses. Caveats:
  - The imported keyframe animations cover breeze, armadillo, bat, camel, frog, sniffer and warden, and the
    metadata/equipment-driven layers cover collars, saddles, horse armor, llama carpets, wolf armor, charged
    creepers, energy-swirl glow on creepers/withers, iron-golem cracks, the snow-golem pumpkin, the dragon/breeze
    eye layers and the listed poses. Remaining model/animation gaps: the ender dragon's death explosion overlay and
    rays, crystal beam and block-slowdown wing-rate change are not drawn (landing/takeoff neck pitch uses the
    hover-style approximation); the energy-swirl overlays scroll their UVs instead of using the additive glow
    shader; wolf-armor crackiness overlays and the sheep `jeb_` rainbow coat are not modelled; vehicle steering
    (boat paddling input, horse/camel steering) is not simulated, though the riding pose, saddle straps, camel reins
    and boat paddles react to server state.
  - Exact horizontal arm poses depend on equipment metadata, but held item sprites are still placed at a computed
    hand position rather than parented to the animated arm.
  - Item frames are tracked and drawn with their held item sprite (including tint/glint); shulker bullets, llama
    spit, evoker fangs and fishing bobbers use their entity textures. Still not drawn: paintings, display entities
    (block/item/text display), map art, and experience-bottle/eye-of-ender details.
  - Generated/handheld items are extruded 3D plates with a thin edge, and the dynamic item atlas honours enchantment
    glint, dyed-leather tints and potion/tipped-arrow liquid colours; block items on mobs/players are 3D block cubes.
    Armor trims are still not rendered on armor layers or item icons, and held items on other entities are still
    camera-facing billboard sprites rather than being attached to animated hands.
- **Resource packs:** server and client packs are layered over the client jar for blockstates, block models,
  block/entity/item textures (block atlas, item icons, mob/skin textures), language strings, armor layers and audio
  (`sounds.json` events and OGG file overrides). Client packs live in `<data dir>/resourcepacks/` (`.zip` or folder)
  and are toggled in `Settings -> Graphics & HUD -> Resource Packs`; server packs always layer on top. Non-vanilla
  pack features such as custom fonts, shaders, custom GUI layouts and `.mcmeta` animation interpolation are not
  supported, and pack icons/descriptions are not parsed (the pack file/folder name is shown).
- **Chat signing:** messages and commands are sent without Mojang profile signatures. Offline servers and command usage
  work; servers that strictly enforce signed chat for public messages may reject them. Messages from other players are parsed
  for the preview text only.
- **Inventory items:** every 1.21.1 data-component patch payload is now skipped/decoded for inventory sync — including
  armor trims, banner patterns, goat-horn instruments, jukebox playables, dyed colour, enchanted books, potions
  (`potion_contents`), written/writable books, shulker/bundle contents, custom `tool` rules, `can_place_on`/`can_break`
  block predicates and more; the custom-name, book, banner-layer, dye, enchantment, potion and trim components are
  decoded for rendering. Item *rendering* now applies enchantment glint, dyed-leather tints, potion/tipped-arrow
  colours and extruded held-item geometry; armor trims and block-predicate/tool rule effects are still not shown.
- **Audio:** sound effects, music discs and background music are real vanilla OGG Vorbis clips, downloaded on demand
  from the official asset CDN with a verified community-mirror fallback (the official object host currently returns 404
  for many objects) and cached under `audio/objects` in the data folder. Music tracks are decoded fully in memory (up
  to a 10-minute safety cap) so long songs can use tens of MB of RAM while playing.
- **Microsoft sign-in:** device-code issuance and the UI were verified against Microsoft's live endpoint; the final token
  exchange requires an account that owns Minecraft and could not be completed in the sandbox. The OAuth refresh token is
  now stored in `account.json` and used to renew expired sessions silently at startup (the refresh call itself is also
  unverified without a real account; if it fails, sign in again).
- **Movement** is a compact custom implementation (walk/sprint/sneak/swim/fly/jump/ladder) using a per-state
  collision-shape table built at load: full blocks plus slabs, stairs, fences, walls, fence gates, doors, trapdoors,
  panes, beds, chests, hoppers, cauldrons, snow layers, carpets and other common non-full blocks collide accurately,
  with 0.6-block step-up, sneak edge protection and cobweb slowdown. Sprinting replicates the vanilla client state
  machine, speed, FOV boost, dust particles and server sync. Block placement is predicted client-side (the server
  block update confirms/adjusts it and a short TTL reverts rejected ghost blocks). Still not reproduced: elytra
  flight, boat paddling / horse steering, and exact collision shapes for some exotic blocks (e.g. some redstone
  components, dripstone nuances and complex modded/rare shapes fall back to simple approximations).
- **Block entities:** chests (single/trapped/ender), lecterns, signs (standing, wall, ceiling-hanging and wall
  hanging, with in-world text), coloured shulker boxes, beds, bells (frame + body), base-coloured banners, mob/player
  heads and skulls (default Steve for player heads) and decorated pots (base + side texture) have dedicated models.
  Placed banner patterns, dyed pot sherd patterns, custom player-head skins/profile textures, placed-sherd pot
  patterns and banner glow effects are not rendered yet. Sign text renders the vanilla `ascii.png` font (no
  unicode/HD font glyphs); lines wider than the sign's 90 px text area are condensed horizontally instead of wrapping
  like vanilla, and the editor does not expose the dye/glow-ink changes (those are applied by the server when you use
  dye/glow ink on a sign).
- **Rendering options & approximations:** Fast clouds reproduce vanilla's 12×12×4-block cell layer from
  `clouds.png` by stepping the occupancy grid in the sky shader (a DDA through the 4-block slab) instead of uploading
  vanilla's box mesh; they ignore terrain/mob shadows. Realistic Clouds (off by default) ray-march an 80-block cumulus
  deck in 64 steps (36 on integrated GPUs) against a 96³ Perlin-Worley noise volume (built in parallel on first use)
  with three density probes toward the sun, a multi-scattering approximation, fixed-step sampling and early
  termination rather than true multiple scattering or temporal accumulation, so very close clouds look soft and the
  3D noise still shows some interpolation limits. Advanced Lighting (off by default) is a shader/vertex-lighting
  pipeline, not a ray tracer: the base lighting follows vanilla's lightmap curves and fixed face shading, while
  sun shadows only remove a soft sunlight boost from a single 2048² orthographic depth map covering roughly ±96 blocks
  around the view position (3×3 PCF, border fade, shadows disabled below ~2° sun elevation and beyond the map radius),
  so distant terrain receives no shadows; shadow casting covers opaque and alpha-tested cutout chunk geometry (not
  mobs, players or water), and cross-quad plants sample the shadow map slightly above the sprite so they do not
  self-shadow; bloom is a subtle screen-space quarter-resolution Gaussian chain and the blit applies only exposure and
  a shoulder tonemap. Water shading uses analytic scrolling wave normals and a procedural Fresnel sky reflection
  rather than world-space screen-space reflections or vanilla's exact fluid mesh animation.
- **Auto-updates & installer:** Windows only. The updater checks the public GitHub Releases API without a token (60
  requests/hour per IP, so shared NATs can occasionally get a rate-limit error; the UI just reports the check
  failed and can retry) and has no prerelease channels or delta updates. The installer is not code-signed yet, so
  Windows SmartScreen may show a warning on first run. Auto-updates install the per-user copy under
  `%LOCALAPPDATA%\Programs\RustCraft`; if you run the portable `RustCraft.exe` from elsewhere, an update still
  installs into that per-user folder and starts the installed copy.
- **Lighting on block edits:** the client-side light engine works on loaded chunks with block-level
  opacity/emission values; partial-shape occlusion (for example stacked slabs, farmland or leaves' full-cube face
  shapes) is approximated by the block's light-filter value, and light propagation into chunks that are not loaded
  is deferred until they arrive with server light data. Dropped-item simulation collides against full bounding-box
  block shapes rather than exact voxel shapes (slabs, stairs and fences act as full cubes for items).
- **Hand, held items & camera:** the first-person hand and held items use the vanilla `HeldItemRenderer` transforms
  (arm model/sleeve, block and generated/handheld/rod display transforms, equip dip, swing, view bobbing, fixed 70°
  hand projection). Caveats: generated/handheld items are extruded 3D plates sampling the dynamic item atlas (which
  now honours glint/tints) rather than vanilla's exact per-item extruded models; special first-person item states and
  models (eating/drinking, shield blocking, bow/crossbow drawing, spyglass, filled maps, riptide, brush, special
  shield/trident models) are drawn with the generic item transform; the first-person hand always uses the default
  Steve arm texture (custom account skins are not applied anywhere yet); third-person held items still use computed
  hand anchors rather than being parented to the animated arm. Third-person camera and your own armored body are
  shown; capes and elytra are not rendered.
- **Singleplayer:** the Windows installer bundles a Java 21 runtime (extracted when no Java 21 is found on `PATH`); a
  portable exe needs Java 21 installed (or `RUSTCRAFT_JAVA`) for singleplayer. The official 1.21.1 server jar (~50 MB)
  downloads once on first play plus the usual chunk-generation time on the first start of a world, and runs on localhost
  (ours ships G1GC tuning and a lighter view/simulation profile on low-end machines, with simulation distance 4-5 vs
  vanilla's 10). The world is saved when you leave the world normally or close the window; if the process is force-killed
  the world may lose the last few seconds of unsaved progress (the next launch stops the stale server process). Only
  Minecraft 1.21.1 is offered in the launcher's version dropdown for now; other versions would need their own registry,
  protocol and asset wiring. "Open to LAN", world options after creation and datapacks are not exposed in
  the UI (the world folder under `saves/` can be edited or replaced like any vanilla world).
- First launch with a large render distance can take a few seconds while chunks arrive from the server; the streaming
  scheduler prioritizes near chunks and uploads progressively.
- Screenshot notes: the screenshots were taken against unmodified vanilla 1.21.1 servers (and the singleplayer worlds
  are plain vanilla 1.21.1 worlds). `/time`, `/weather`, `/tp`, `/give`, `/fill`, `/setblock`, `/bossbar`, `/scoreboard`,
  `/title` and `/item replace` were used to stage the scenes; the terrain itself is untouched vanilla world generation.

---

## License / trademarks

The RustCraft source code is MIT-licensed. It is not affiliated with, endorsed by, or containing code or assets from
Mojang Studios or Microsoft. Minecraft is a trademark of Mojang Synergies AB. RustCraft reads assets from a client jar
that you supply yourself and downloads public game resources from Mojang's CDN at runtime.
