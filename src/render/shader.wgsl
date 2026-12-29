// RustCraft scene shader: sky (fast + optional volumetric clouds), blocks, water, entities.
//
// Quality flags live in g.sky_params:
//   x = clouds enabled (0/1)
//   y = realistic volumetric clouds (0/1, off by default)
//   z = advanced HDR lighting (0/1)
//   w = animated water (0/1)

struct Globals {
  view_proj: mat4x4<f32>,
  cam_pos: vec4<f32>,      // xyz + time (seconds)
  cam_fwd: vec4<f32>,      // xyz + tan(half fov)
  cam_right: vec4<f32>,    // xyz + aspect
  cam_up: vec4<f32>,       // xyz + unused
  sun_dir: vec4<f32>,      // xyz + daylight
  sky_zenith: vec4<f32>,   // rgb + cloud cover
  sky_horizon: vec4<f32>,  // rgb + star visibility
  sun_color: vec4<f32>,    // rgb * intensity + unused
  ambient: vec4<f32>,      // rgb + unused
  fog_color: vec4<f32>,    // rgb + underwater flag
  fog_params: vec4<f32>,   // start, end, enabled, render distance
  sky_params: vec4<f32>,   // clouds, hd_clouds, advanced_lighting, animated_water
  light_vp: mat4x4<f32>,   // sun shadow map view-projection
  shadow_params: vec4<f32>, // x = shadows enabled, y = 1 / map size, z = depth bias, w = integrated GPU (cheaper clouds)
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var atlas_tex: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(0) @binding(3) var item_tex: texture_2d<f32>;
// Precomputed tileable 3D cloud noise (R = Perlin-Worley cumulus base shape, G = fine
// cellular erosion mask, B = wispy gradient detail). Generated once on demand when
// volumetric clouds are enabled.
@group(0) @binding(4) var cloud_noise: texture_3d<f32>;
@group(0) @binding(5) var cloud_noise_sampler: sampler;
// Sun shadow map (rendered only with Advanced Lighting; 1.0 when disabled).
@group(0) @binding(6) var shadow_map: texture_depth_2d;
@group(0) @binding(7) var shadow_sampler: sampler_comparison;
// Occupancy grid of vanilla cloud cells (textures/environment/clouds.png, 256x256, R8):
// each texel is a 12x12-block cloud cell for the fast cloud layer.
@group(0) @binding(8) var cloud_cells: texture_2d<f32>;

// ---------------------------------------------------------------------------
// Sky
// ---------------------------------------------------------------------------
struct SkyOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) idx: u32) -> SkyOut {
  let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
  var out: SkyOut;
  out.clip = vec4<f32>(p[idx], 1.0, 1.0);
  out.uv = vec2<f32>(p[idx].x * 0.5 + 0.5, 0.5 - p[idx].y * 0.5);
  return out;
}

// Hash without sine (Dave Hoskins) for a cheap 2D gradient vector.
fn hash22(p: vec2<f32>) -> vec2<f32> {
  var p3 = fract(vec3<f32>(p.x, p.y, p.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
  p3 = p3 + vec3<f32>(dot(p3, vec3<f32>(p3.y + 33.33, p3.z + 33.33, p3.x + 33.33)));
  return fract(vec2<f32>((p3.x + p3.y) * p3.z, (p3.x + p3.z) * p3.y));
}

fn grad2(cell: vec2<f32>, d: vec2<f32>) -> f32 {
  let h = hash22(cell) * 2.0 - 1.0;
  return dot(h, d);
}

// Smooth 2D gradient (Perlin) noise in 0..1: continuous gradients with no lattice plateaus,
// so cloud silhouettes stay organic instead of showing square value-noise cells.
fn vnoise(p: vec2<f32>) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  let a = grad2(i, f);
  let b = grad2(i + vec2<f32>(1.0, 0.0), f - vec2<f32>(1.0, 0.0));
  let c = grad2(i + vec2<f32>(0.0, 1.0), f - vec2<f32>(0.0, 1.0));
  let d = grad2(i + vec2<f32>(1.0, 1.0), f - vec2<f32>(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y) * 0.5 + 0.5;
}

fn fbm_clouds(p0: vec2<f32>) -> f32 {
  var p = p0;
  var a = 0.5;
  var v = 0.0;
  var norm = 0.0;
  // Five octaves with a per-octave 2D rotation so the noise lattice never lines up with
  // the cloud plane axes (integrated GPUs skip the fifth octave: shadow_params.w > 0.5).
  // Contrast is stretched to use the full 0..1 range.
  let octaves: i32 = select(5, 4, g.shadow_params.w > 0.5);
  for (var i: i32 = 0; i < octaves; i = i + 1) {
    v = v + a * vnoise(p);
    norm = norm + a;
    let r = vec2<f32>(p.x * 0.80 - p.y * 0.60, p.x * 0.60 + p.y * 0.80);
    p = r * 2.03 + vec2<f32>(13.7, 7.1);
    a = a * 0.55;
  }
  return (v / norm - 0.5) * 4.2 + 0.5;
}

fn hash31(p: vec3<f32>) -> f32 {
  return fract(sin(dot(p, vec3<f32>(127.1, 311.7, 74.7))) * 43758.5453123);
}

// Percentage-closer filtered sun shadow lookup (3x3 taps with bilinear comparison = soft
// edges). Returns 1.0 in sunlight and 0.0 in full shadow; always 1.0 when shadows are off.
fn sun_shadow(world_pos: vec3<f32>, n: vec3<f32>) -> f32 {
  if (g.shadow_params.x < 0.5) {
    return 1.0;
  }
  let wp = world_pos + n * 0.06 + g.sun_dir.xyz * 0.04;
  let lp = g.light_vp * vec4<f32>(wp, 1.0);
  let ndc = lp.xyz / lp.w;
  if (ndc.x < -1.0 || ndc.x > 1.0 || ndc.y < -1.0 || ndc.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
    return 1.0;
  }
  let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
  let z = ndc.z - g.shadow_params.z;
  let texel = g.shadow_params.y;
  var sum = 0.0;
  for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
    for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
      let off = vec2<f32>(f32(dx), f32(dy)) * texel * 1.25;
      sum = sum + textureSampleCompareLevel(shadow_map, shadow_sampler, uv + off, z);
    }
  }
  let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
  let fade = smoothstep(0.0, 0.035, edge);
  return mix(1.0, sum / 9.0, fade);
}

// ---------------------------------------------------------------------------
// Volumetric ("realistic") clouds: a ray-marched cumulus deck against the
// precomputed Perlin-Worley volume. Large-scale weather noise groups clouds
// into banks with clearings; a billowed height field gives flat bases and
// towering tops whose height grows with local cloud mass; higher-frequency
// octaves + cellular erosion carve cauliflower edges. Lighting uses three sun
// probes (local puffs, medium, large-scale body shadow) through a Beer-Lambert
// + multi-scattering model with forward-scattering silver lining, height-based
// ambient fill, sunset tinting and aerial perspective.
// ---------------------------------------------------------------------------
const HD_CLOUD_BASE: f32 = 192.0;
const HD_CLOUD_TOP: f32 = 272.0;
const HD_CLOUD_MAX_DIST: f32 = 540.0;

fn hd_cloud_height(p: vec3<f32>) -> f32 {
  return clamp((p.y - HD_CLOUD_BASE) / (HD_CLOUD_TOP - HD_CLOUD_BASE), 0.0, 1.0);
}

fn hd_cloud_density(p: vec3<f32>, cover: f32) -> f32 {
  if (p.y <= HD_CLOUD_BASE || p.y >= HD_CLOUD_TOP) {
    return 0.0;
  }
  let h = hd_cloud_height(p);
  let wind = vec2<f32>(g.cam_pos.w * 0.0055, g.cam_pos.w * 0.0018);
  let uv = vec3<f32>(p.x * 0.0022 + wind.x, p.y * 0.0042, p.z * 0.0022 + wind.y);
  let n = textureSampleLevel(cloud_noise, cloud_noise_sampler, uv, 0.0);
  // Rotated, ~5x finer octave: adds billowing sub-puffs and crisp erosion at the edges.
  let rp = vec2<f32>(p.x * 0.72 - p.z * 0.69, p.x * 0.69 + p.z * 0.72);
  let uv2 = vec3<f32>(rp.x * 0.0105 + wind.x * 4.8, p.y * 0.0125, rp.y * 0.0105 + wind.y * 4.8) + vec3<f32>(0.31, 0.17, 0.73);
  let dn = textureSampleLevel(cloud_noise, cloud_noise_sampler, uv2, 0.0);
  let thresh = mix(0.74, 0.16, cover);
  let mass = (n.r - thresh) * 1.35 + (dn.r - 0.54) * 0.28;
  // Flat-ish base fading in over the first few blocks, then rising towers whose tops grow
  // with the local cloud mass (dense cores reach ~70 blocks high, wisps stay low).
  let base = smoothstep(0.0, 0.045, h);
  var d = mass * 2.55 - h * 0.80 - h * h * 1.70;
  // Erode the boundary with independent cellular detail for crisp, billowing edges.
  let edge = clamp(d * 3.2 + 0.32, 0.0, 1.0);
  d -= (1.0 - dn.g) * 0.62 * edge;
  d *= base;
  // Wispy interior variation so dense cores are not a flat density.
  d += (dn.b - 0.5) * 0.10 * clamp(d * 4.0, 0.0, 1.0);
  return smoothstep(0.0, 0.15, d);
}

fn render_hd_clouds(dir: vec3<f32>, sky_col: vec3<f32>) -> vec3<f32> {
  let ro = g.cam_pos.xyz;
  var tmin = 0.0;
  var tmax = 0.0;
  if (abs(dir.y) < 0.0005) {
    if (ro.y < HD_CLOUD_BASE - 1.0 || ro.y > HD_CLOUD_TOP + 1.0) {
      return sky_col;
    }
    tmin = 0.0;
    tmax = HD_CLOUD_MAX_DIST;
  } else {
    let ta = (HD_CLOUD_BASE - ro.y) / dir.y;
    let tb = (HD_CLOUD_TOP - ro.y) / dir.y;
    tmin = max(min(ta, tb), 0.0);
    tmax = min(max(ta, tb), HD_CLOUD_MAX_DIST);
  }
  if (tmax <= tmin) {
    return sky_col;
  }
  // Weather field at the cloud deck entry: varies coverage on a ~1 km scale so clouds form
  // banks with clear sky between them instead of evenly scattered puffs (also hides tiling).
  let entry = ro + dir * tmin;
  let weather = fbm_clouds(entry.xz * 0.0011 + vec2<f32>(g.cam_pos.w * 0.00275, g.cam_pos.w * 0.0009));
  let cover = clamp(g.sky_zenith.w + (smoothstep(0.15, 0.85, weather) - 0.5) * 0.62, 0.04, 0.96);
  let steps: i32 = select(36, 64, g.shadow_params.w > 0.5);
  let dt = (tmax - tmin) / f32(steps);
  // Fixed mid-step sampling: the soft density profile and 64 steps hide slicing without the
  // structured screen-door grain that per-pixel ray jitter leaves on detailed cloud edges.
  var t = tmin + dt * 0.5;
  var trans = 1.0;
  var acc = vec3<f32>(0.0);
  let sun = g.sun_dir.xyz;
  let day = g.sun_dir.w;
  let sun_col = g.sun_color.rgb;
  let cos_sun = dot(dir, sun);
  let sun_fwd = pow(max(cos_sun, 0.0), 5.0);
  let sun_tight = pow(max(cos_sun, 0.0), 28.0);
  let day_direct = 0.10 + 0.90 * day;
  // Dawn/dusk: low-angle sunlight gets a warm orange tint so cloud rims and undersides glow
  // while the upper/far sides stay dusky (vanishes at night and at high sun).
  let twilight = 1.0 - smoothstep(0.0, 0.42, abs(sun.y));
  let dusk = twilight * smoothstep(-0.30, -0.05, sun.y) * (1.0 - smoothstep(0.08, 0.30, sun.y));
  let dusk_col = vec3<f32>(1.0, 0.40, 0.15) * dusk;
  // Ambient sky fill: bright cool light above, dim blue shadow under the cloud base.
  let amb_top = g.ambient.rgb * 0.70 + g.sky_zenith.rgb * 0.26 + vec3<f32>(0.030, 0.032, 0.038) + dusk_col * 0.14;
  let amb_bot = g.ambient.rgb * 0.22 + g.sky_zenith.rgb * 0.14 + vec3<f32>(0.014, 0.019, 0.030) + dusk_col * 0.26;
  let haze_base = mix(sky_col, g.fog_color.rgb, 0.32);
  for (var i: i32 = 0; i < steps; i = i + 1) {
    let p = ro + dir * t;
    let dens = hd_cloud_density(p, cover);
    if (dens > 0.012) {
      // Three sun probes at growing distance: local puffs + medium + large-scale body shadow.
      let d1 = hd_cloud_density(p + sun * 10.0, cover);
      let d2 = hd_cloud_density(p + sun * 28.0, cover);
      let d3 = hd_cloud_density(p + sun * 64.0, cover);
      let od = d1 * 0.60 + d2 * 1.25 + d3 * 1.90;
      let beer = exp(-od * 1.35);
      // Multi-scattering octaves keep thick cores softly lit instead of black.
      let ms = exp(-od * 0.95) * 0.42 + exp(-od * 0.36) * 0.27 + exp(-od * 0.13) * 0.16;
      let h = hd_cloud_height(p);
      let h_up = smoothstep(0.04, 0.78, h);
      let amb = mix(amb_bot, amb_top, h_up) * (0.42 + 0.58 * exp(-od * 0.55));
      var c = amb;
      c = c + sun_col * day_direct * (beer * (0.55 + 0.95 * sun_fwd) + ms * (0.55 + 0.45 * h_up)) * 1.05;
      // Forward-scattering silver lining / sun glow on thin rims.
      c = c + sun_col * day_direct * (sun_fwd * 0.35 + sun_tight * 0.55) * (1.0 - dens * 0.55) * (0.30 + 0.70 * beer);
      c = c + dusk_col * (sun_fwd * 0.55 + 0.20) * (0.55 + 0.45 * (1.0 - h_up)) * (0.45 + 0.55 * beer);
      // Aerial perspective: distant clouds melt into the sky/haze colour.
      let haze_t = clamp(1.0 - exp(-max(t - 130.0, 0.0) * 0.0027), 0.0, 0.84);
      let haze = haze_base + sun_col * sun_fwd * 0.10 * day + dusk_col * 0.10;
      c = mix(c, haze, haze_t);
      let sigma = dens * dt * 0.070;
      let a = 1.0 - exp(-sigma);
      acc = acc + trans * a * c;
      trans = trans * (1.0 - a);
      if (trans < 0.02) {
        break;
      }
    }
    t = t + dt;
  }
  return acc + sky_col * trans;
}

// ---------------------------------------------------------------------------
// Fast clouds: vanilla-style 12x12x4-block cloud cells driven by the real
// textures/environment/clouds.png occupancy grid, marched with a 2D DDA
// through the cloud slab. Faces use vanilla's flat shading factors (top 1.0,
// X sides 0.9, Z sides 0.8, bottom 0.7) with vanilla's 0.8 alpha, tinted by
// time of day and blended into the sky with distance haze.
// ---------------------------------------------------------------------------
const CLOUD_BASE_Y: f32 = 192.0;
const CLOUD_TOP_Y: f32 = 196.0;
const CLOUD_CELL: f32 = 12.0;
const CLOUD_GRID_MASK: i32 = 255;
const CLOUD_FAR: f32 = 560.0;

fn cloud_cell_occupied(ix: i32, iz: i32) -> bool {
  let x = ix & CLOUD_GRID_MASK;
  let z = iz & CLOUD_GRID_MASK;
  return textureLoad(cloud_cells, vec2<i32>(x, z), 0).r > 0.5;
}

fn render_simple_clouds(dir: vec3<f32>, sky_col: vec3<f32>) -> vec3<f32> {
  let ro = g.cam_pos.xyz;
  let inside_slab = ro.y > CLOUD_BASE_Y && ro.y < CLOUD_TOP_Y;
  var t0: f32;
  var t1: f32;
  if (abs(dir.y) < 1e-4) {
    if (!inside_slab) {
      return sky_col;
    }
    t0 = 0.0;
    t1 = CLOUD_FAR;
  } else {
    let ta = (CLOUD_BASE_Y - ro.y) / dir.y;
    let tb = (CLOUD_TOP_Y - ro.y) / dir.y;
    t0 = max(min(ta, tb), 0.0);
    t1 = min(max(ta, tb), CLOUD_FAR);
  }
  if (t1 <= t0) {
    return sky_col;
  }
  // Vanilla drift: the grid slides west at 0.6 blocks/s; Z has a fixed 0.33-cell phase.
  let drift = g.cam_pos.w * 0.6;
  let p0 = ro + dir * t0;
  let u = (p0.x + drift) / CLOUD_CELL;
  let v = p0.z / CLOUD_CELL + 0.33;
  var ix = i32(floor(u));
  var iz = i32(floor(v));
  let has_x = abs(dir.x) > 1e-5;
  let has_z = abs(dir.z) > 1e-5;
  let step_x: i32 = select(-1, 1, dir.x > 0.0);
  let step_z: i32 = select(-1, 1, dir.z > 0.0);
  let dt_x = select(1e9, CLOUD_CELL / max(abs(dir.x), 1e-5), has_x);
  let dt_z = select(1e9, CLOUD_CELL / max(abs(dir.z), 1e-5), has_z);
  var next_x = 1e9;
  var next_z = 1e9;
  if (has_x) {
    let bx = select(f32(ix), f32(ix + 1), dir.x > 0.0);
    next_x = t0 + (bx - u) * CLOUD_CELL / dir.x;
  }
  if (has_z) {
    let bz = select(f32(iz), f32(iz + 1), dir.z > 0.0);
    next_z = t0 + (bz - v) * CLOUD_CELL / dir.z;
  }
  let max_steps: i32 = select(28, 44, g.shadow_params.w > 0.5);
  var t_cur = t0;
  var entry = 0; // 0 = slab face, 1 = X side, 2 = Z side
  var first = true;
  var hit_t = -1.0;
  var hit_shade = 0.7;
  for (var i: i32 = 0; i < max_steps; i = i + 1) {
    if (!(first && inside_slab) && cloud_cell_occupied(ix, iz)) {
      hit_t = t_cur;
      if (entry == 0) {
        hit_shade = select(1.0, 0.7, ro.y < CLOUD_BASE_Y);
      } else if (entry == 1) {
        hit_shade = 0.9;
      } else {
        hit_shade = 0.8;
      }
      break;
    }
    first = false;
    if (next_x < next_z) {
      t_cur = next_x;
      if (t_cur > t1) {
        break;
      }
      next_x = next_x + dt_x;
      ix = ix + step_x;
      entry = 1;
    } else {
      t_cur = next_z;
      if (t_cur > t1) {
        break;
      }
      next_z = next_z + dt_z;
      iz = iz + step_z;
      entry = 2;
    }
  }
  if (hit_t < 0.0) {
    return sky_col;
  }
  let day = g.sun_dir.w;
  let sun = g.sun_dir.xyz;
  let sun_lit = smoothstep(-0.18, 0.45, sun.y);
  let cloud_white = mix(g.sky_horizon.rgb * 0.35, vec3<f32>(0.95, 0.96, 0.98), 0.88) * (0.82 + 0.18 * sun_lit) + g.sun_color.rgb * 0.06;
  let night_col = g.sky_zenith.rgb * 0.55 + g.ambient.rgb * 0.35 + vec3<f32>(0.012, 0.016, 0.028);
  let base_col = mix(night_col, cloud_white, day);
  // Dawn/dusk warm tint: low sunlight catches the undersides and sun-facing faces.
  let twilight = 1.0 - smoothstep(0.0, 0.42, abs(sun.y));
  let dusk = twilight * smoothstep(-0.30, -0.05, sun.y) * (1.0 - smoothstep(0.08, 0.30, sun.y));
  let dusk_col = vec3<f32>(1.0, 0.42, 0.17) * dusk;
  var c = base_col * hit_shade;
  var fnrm = vec3<f32>(0.0, 0.0, 0.0);
  if (entry == 0) {
    fnrm = vec3<f32>(0.0, select(1.0, -1.0, ro.y < CLOUD_BASE_Y), 0.0);
  } else if (entry == 1) {
    fnrm = vec3<f32>(-f32(step_x), 0.0, 0.0);
  } else {
    fnrm = vec3<f32>(0.0, 0.0, -f32(step_z));
  }
  c = c + dusk_col * (0.52 + 0.48 * max(dot(fnrm, sun), 0.0)) * (0.35 + 0.65 * hit_shade);
  c = c + g.sun_color.rgb * day * 0.10 * max(dot(fnrm, sun), 0.0) * hit_shade;
  // Distance haze into the sky, then vanilla's 0.8 cloud alpha with horizon/far fade.
  let haze_mix = clamp((hit_t - 60.0) / 470.0, 0.0, 1.0);
  let haze = mix(sky_col, g.fog_color.rgb, 0.35);
  c = mix(c, haze, haze_mix * 0.9);
  let far_fade = 1.0 - smoothstep(CLOUD_FAR * 0.72, CLOUD_FAR, hit_t);
  let horizon_fade = smoothstep(0.0, 0.03, abs(dir.y));
  let alpha = 0.8 * far_fade * horizon_fade;
  return mix(sky_col, c, alpha);
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
  let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
  let tan_half = g.cam_fwd.w;
  let aspect = g.cam_right.w;
  let dir = normalize(g.cam_fwd.xyz + g.cam_right.xyz * (ndc.x * aspect * tan_half) + g.cam_up.xyz * (ndc.y * tan_half));
  let adv = g.sky_params.z > 0.5;

  let up = clamp(dir.y, 0.0, 1.0);
  var col = mix(g.sky_zenith.rgb, g.sky_horizon.rgb, pow(1.0 - up, 2.4));

  // Below the horizon: haze into fog colour.
  if (dir.y < 0.0) {
    col = mix(g.sky_horizon.rgb, g.fog_color.rgb * 0.82, clamp(-dir.y * 3.0, 0.0, 1.0));
  }

  let sun = g.sun_dir.xyz;
  let sd = max(dot(dir, sun), 0.0);
  let sun_up = smoothstep(-0.16, 0.04, sun.y);

  // Warm zenith/horizon glow around the sun azimuth near sunrise/sunset.
  let hd = normalize(vec2<f32>(dir.x, dir.z) + vec2<f32>(1e-5, 0.0));
  let hs = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1e-5, 0.0));
  let side = pow(max(dot(hd, hs), 0.0), 5.0) * pow(1.0 - up, 5.0);
  col = col + g.sun_color.rgb * side * select(0.45, 0.20, adv);

  if (adv) {
    let day = g.sun_dir.w;
    let sun_az = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1e-5, 0.0));
    let dir_az = normalize(vec2<f32>(dir.x, dir.z) + vec2<f32>(1e-5, 0.0));
    let az = max(dot(dir_az, sun_az), 0.0);
    // Vanilla-like sunrise/sunset band hugging the horizon toward the sun; the upper sky
    // stays blue/night so dusk never floods the whole dome orange.
    let low_sun = 1.0 - smoothstep(0.0, 0.30, abs(sun.y));
    let dusk = smoothstep(-0.26, 0.0, sun.y) * low_sun;
    let horizon = pow(1.0 - up, 5.0);
    col = col + vec3<f32>(1.0, 0.44, 0.20) * (dusk * horizon * (0.25 + 0.75 * pow(az, 2.0)) * 0.45);
    let anti = pow(max(dot(dir_az, -sun_az), 0.0), 2.0) * dusk * horizon;
    col = col + vec3<f32>(0.42, 0.24, 0.42) * anti * 0.28;
    // HDR sun: bright core + soft halo / forward scattering feeds bloom.
    let halo = pow(sd, 24.0) * 0.18 + pow(sd, 180.0) * 0.55 + pow(sd, 6.0) * 0.05;
    col = col + g.sun_color.rgb * halo * (0.45 + 0.55 * sun_up) * (0.35 + 0.65 * day) * 1.10;
    let disc = smoothstep(0.99935, 0.99982, sd) * sun_up;
    col = col + (g.sun_color.rgb * 14.0 + vec3<f32>(1.0, 0.86, 0.62) * 5.0) * disc;
    // Pale moon opposite the sun at night.
    let moon_dir = normalize(vec3<f32>(-sun.x, -sun.y, -sun.z));
    let md = max(dot(dir, moon_dir), 0.0);
    let night = 1.0 - day;
    let moon = smoothstep(0.9993, 0.99975, md) * night;
    col = col + vec3<f32>(0.86, 0.92, 1.0) * moon * 2.0 + vec3<f32>(0.30, 0.42, 0.68) * pow(md, 160.0) * night * 0.35;
  } else {
    // Sun halo + disc.
    let halo = pow(sd, 24.0) * 0.18 + pow(sd, 180.0) * 0.55;
    col = col + g.sun_color.rgb * halo * (0.35 + 0.65 * sun_up);
    let disc = smoothstep(0.99945, 0.99982, sd) * sun_up;
    col = mix(col, g.sun_color.rgb * 2.4 + vec3<f32>(0.45, 0.38, 0.28), disc);
  }

  // Stars (visible at night; in advanced mode they fade in only after the sun has set).
  let star_gate = select(1.0, 1.0 - smoothstep(-0.22, -0.06, sun.y), adv);
  let stars_vis = g.sky_horizon.w * star_gate;
  if (stars_vis > 0.01 && dir.y > 0.0) {
    let sp = dir * 170.0;
    let cell = floor(sp);
    let f = fract(sp) - 0.5;
    let h = hash31(cell);
    let twinkle = 0.78 + 0.22 * sin(g.cam_pos.w * 1.7 + h * 43.0);
    let star = smoothstep(0.11, 0.0, length(f)) * step(0.9935, h);
    col = col + vec3<f32>(0.85, 0.9, 1.0) * star * stars_vis * twinkle * 0.9;
  }

  // Clouds: vanilla-style cell clouds by default, optional volumetric ray-march when enabled.
  if (g.sky_params.x > 0.5) {
    if (g.sky_params.y > 0.5) {
      col = render_hd_clouds(dir, col);
    } else {
      col = render_simple_clouds(dir, col);
    }
  }

  // Underwater fog.
  if (g.fog_params.w > 0.5) {
    col = mix(col, g.fog_color.rgb, 0.92);
  }
  return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}

// ---------------------------------------------------------------------------
// Blocks (opaque / cutout)
// ---------------------------------------------------------------------------
struct VIn {
  @location(0) pos: vec3<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) data: u32,
  @location(3) color: vec4<f32>,
};

struct VOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) @interpolate(flat) data: u32,
  @location(2) color: vec4<f32>,
  @location(3) world: vec3<f32>,
};

@vertex
fn vs_block(in: VIn) -> VOut {
  var out: VOut;
  out.clip = g.view_proj * vec4<f32>(in.pos, 1.0);
  out.uv = in.uv;
  out.data = in.data;
  out.color = in.color;
  out.world = in.pos;
  return out;
}

fn face_normal(face: u32) -> vec3<f32> {
  switch face {
    case 0u: { return vec3<f32>(0.0, -1.0, 0.0); }
    case 1u: { return vec3<f32>(0.0, 1.0, 0.0); }
    case 2u: { return vec3<f32>(0.0, 0.0, -1.0); }
    case 3u: { return vec3<f32>(0.0, 0.0, 1.0); }
    case 4u: { return vec3<f32>(-1.0, 0.0, 0.0); }
    case 5u: { return vec3<f32>(1.0, 0.0, 0.0); }
    default: { return vec3<f32>(0.0, 1.0, 0.0); }
  }
}

fn apply_fog(col: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
  let start = g.fog_params.x;
  let end = g.fog_params.y;
  let enabled = g.fog_params.z;
  let dist = length(world - g.cam_pos.xyz);
  let f = pow(clamp((dist - start) / max(end - start, 1.0), 0.0, 1.0), 1.45) * enabled;
  var fogc = g.fog_color.rgb;
  if (g.sky_params.z > 0.5) {
    // Sun-tinted aerial perspective: looking toward the sun warms the haze.
    let view_dir = normalize(world - g.cam_pos.xyz);
    let sun_amt = pow(max(dot(view_dir, g.sun_dir.xyz), 0.0), 3.0) * 0.65;
    fogc = mix(fogc, g.sun_color.rgb * 0.72 + g.fog_color.rgb * 0.46, sun_amt);
  }
  return mix(col, fogc, f);
}

// ---------------------------------------------------------------------------
// Vanilla-faithful light model used by the Advanced Lighting path.
// Celestial (sky) light and warm block light follow Minecraft's lightmap curves and
// per-face brightness uses vanilla's fixed shade factors, calibrated so fully sky-lit
// surfaces render at ~1.0 (their vanilla colours). Advanced Lighting only layers a soft
// shadowed sun boost plus subtle HDR emissive/bloom on top of that base.
// ---------------------------------------------------------------------------
const BLOCK_LIGHT_COLOR: vec3<f32> = vec3<f32>(1.0, 0.82, 0.60);

/// Vanilla fixed face brightness: top 1.0, north/south 0.8, west/east 0.6, bottom 0.5.
fn vanilla_face_shade(face: u32) -> f32 {
  if (face == 0u) {
    return 0.5;
  }
  if (face == 2u || face == 3u) {
    return 0.8;
  }
  if (face == 4u || face == 5u) {
    return 0.6;
  }
  return 1.0;
}

/// Day / twilight / night factor: 1 in daylight, 0 at night, smooth through civil twilight.
fn sky_daylight() -> f32 {
  return smoothstep(-0.22, 0.14, g.sun_dir.xyz.y);
}

/// Celestial (sky) light colour: neutral daylight, warm sunrise/sunset, dim blue night.
fn celestial_light() -> vec3<f32> {
  let y = g.sun_dir.xyz.y;
  let day = sky_daylight();
  let golden = (1.0 - smoothstep(0.02, 0.38, abs(y))) * smoothstep(-0.26, -0.04, y);
  let day_col = vec3<f32>(0.90, 0.93, 1.0);
  let night_col = vec3<f32>(0.17, 0.21, 0.36);
  var c = mix(night_col, day_col, day);
  let warm = vec3<f32>(1.15, 0.78, 0.52);
  let golden_col = c * vec3<f32>(1.16, 0.93, 0.78) + warm * 0.16;
  return mix(c, golden_col, clamp(golden * 0.9, 0.0, 1.0));
}

/// Direct sunlight energy (0 at night, ~1 at noon) for the shadowed sun boost.
fn sun_strength() -> f32 {
  let y = g.sun_dir.xyz.y;
  return smoothstep(-0.02, 0.22, y) * (0.30 + 0.70 * sky_daylight());
}

/// Sunlight tint: warm white at noon, golden at the horizon.
fn sun_tint() -> vec3<f32> {
  let y = g.sun_dir.xyz.y;
  let golden = (1.0 - smoothstep(0.02, 0.38, abs(y))) * smoothstep(-0.26, -0.04, y);
  return mix(vec3<f32>(1.0, 0.97, 0.90), vec3<f32>(1.0, 0.72, 0.46), golden);
}

/// Vanilla-style combined sky + block light, scaled so full daylight sky is ~1.0.
fn vanilla_scene_light(sky_l: f32, block_l: f32, face_shade: f32) -> vec3<f32> {
  let sky_curve = pow(clamp(sky_l, 0.0, 1.0), 1.25);
  let blk_curve = pow(clamp(block_l, 0.0, 1.0), 1.35) + block_l * 0.05;
  let sky_term = celestial_light() * (sky_curve * 1.03);
  let block_term = BLOCK_LIGHT_COLOR * (blk_curve * 1.18);
  // Block light fades as sky light approaches full daylight (vanilla's lightmap saturates
  // there, so torches barely change sunlit surfaces but fully light up night and caves).
  let sky_luma = clamp(dot(sky_term, vec3<f32>(0.299, 0.587, 0.114)), 0.0, 1.0);
  let combined = sky_term + block_term * (1.0 - 0.72 * sky_luma);
  return combined * face_shade;
}

fn shade_block(in: VOut, albedo: vec3<f32>) -> vec3<f32> {
  let face = (in.data >> 16u) & 0xFu;
  let flags = (in.data >> 20u) & 0x7u;
  let sky_l = f32((in.data >> 24u) & 0xFu) / 15.0;
  let block_l = f32((in.data >> 28u) & 0xFu) / 15.0;
  var n = face_normal(face);
  let is_plant = (flags & 2u) != 0u;
  // Cross-quad plants (grass, flowers, saplings, crops) have no meaningful facing: each block
  // is two intersecting double-sided sprites. Foliage leaves and plants use an upward canopy
  // normal for sunlight/shadow sampling so the sprites do not shade against each other.
  if ((flags & 4u) != 0u || is_plant) {
    n = normalize(vec3<f32>(0.22, 1.0, 0.16));
  }
  let adv = g.sky_params.z > 0.5;
  let emissive = (flags & 1u) != 0u;

  if (adv) {
    // Vanilla-faithful base light: fixed per-face shading and the day/night + torch
    // lightmap curves. Cross-quad plants are unshaded like vanilla's "shade": false.
    let face_shade = select(vanilla_face_shade(face), 1.0, is_plant);
    var light = vanilla_scene_light(sky_l, block_l, face_shade);
    // Shadowed sun kicker: brightens sky-exposed surfaces facing the sun and disappears in
    // cast shadows. Plants are sampled slightly above the sprite so their own thin geometry
    // never self-shadows, while trees and walls still shade them.
    if (g.sun_dir.xyz.y > -0.02 && sun_strength() > 0.001) {
      let shade_world = select(in.world, in.world + vec3<f32>(0.0, 0.35, 0.0), is_plant);
      let sh = sun_shadow(shade_world, select(n, vec3<f32>(0.0, 1.0, 0.0), is_plant));
      let sky_curve = pow(clamp(sky_l, 0.0, 1.0), 1.25);
      let ndl = max(dot(n, g.sun_dir.xyz), 0.0);
      light = light + sun_tint() * (sun_strength() * sh * (0.30 + 0.70 * ndl) * sky_curve * 0.55);
    }
    var col = albedo * light;
    if (emissive) {
      // Slightly above 1.0 so bright emissive blocks just reach the bloom threshold.
      col = albedo * vec3<f32>(1.10, 1.04, 0.92);
    }
    return apply_fog(col, in.world);
  }

  let ndl = max(dot(n, g.sun_dir.xyz), 0.0);
  // Server-driven sky and block light with smooth vertex interpolation. Caves with no sky
  // light stay dark unless torches/lava/glowstone provide block light.
  let sky_curve = pow(sky_l, 1.25);
  let block_curve = pow(block_l, 1.35);
  let ambient_term = g.ambient.rgb * (0.055 + 0.945 * sky_curve) * (0.88 + 0.12 * max(n.y, 0.0));
  let sun_term = g.sun_color.rgb * ((0.30 + 0.70 * ndl) * sky_curve);
  let block_term = vec3<f32>(1.0, 0.72, 0.42) * (block_curve * 1.35 + block_l * 0.12);
  let light = ambient_term + sun_term + block_term;
  var col = albedo * light;
  // Emissive blocks ignore world lighting.
  if (emissive) {
    col = albedo * vec3<f32>(1.45, 1.38, 1.22);
  }
  return apply_fog(col, in.world);
}

fn block_texture(in: VOut) -> vec4<f32> {
  if ((in.data & (1u << 23u)) != 0u) {
    return textureSample(item_tex, atlas_sampler, in.uv);
  }
  return textureSample(atlas_tex, atlas_sampler, in.uv);
}

@fragment
fn fs_block_opaque(in: VOut) -> @location(0) vec4<f32> {
  let tex = block_texture(in);
  let albedo = tex.rgb * in.color.rgb;
  let col = shade_block(in, albedo);
  return vec4<f32>(col, 1.0);
}

@fragment
fn fs_block_cutout(in: VOut) -> @location(0) vec4<f32> {
  let tex = block_texture(in);
  if (tex.a < 0.45) {
    discard;
  }
  let albedo = tex.rgb * in.color.rgb;
  let col = shade_block(in, albedo);
  return vec4<f32>(col, 1.0);
}

// ---------------------------------------------------------------------------
// Water
// ---------------------------------------------------------------------------
@fragment
fn fs_water(in: VOut) -> @location(0) vec4<f32> {
  let t = g.cam_pos.w;
  let anim = select(0.0, 1.0, g.sky_params.w > 0.5);
  let t_anim = t * anim;
  let face = (in.data >> 16u) & 0xFu;
  let sky_l = pow(f32((in.data >> 24u) & 0xFu) / 15.0, 1.3);
  let blk_l = pow(f32((in.data >> 28u) & 0xFu) / 15.0, 1.4);
  let adv = g.sky_params.z > 0.5;

  // Gentle UV distortion inside the water tile for surface shimmer.
  let wave_uv = in.uv + vec2<f32>(sin(t_anim * 0.9 + in.uv.y * 40.0) * 0.0005, cos(t_anim * 0.7 + in.uv.x * 40.0) * 0.0005);
  let tex = textureSample(atlas_tex, atlas_sampler, wave_uv);

  // Layered scrolling swells: analytic normal from four directional waves.
  let p = in.world.xz;
  let ph1 = p.x * 0.85 + p.y * 0.55 + t_anim * 1.5;
  let ph2 = p.x * 2.1 - p.y * 1.6 + t_anim * 2.2;
  let ph3 = p.x * 4.3 + p.y * 3.4 - t_anim * 2.9;
  let ph4 = p.x * 7.7 - p.y * 6.1 + t_anim * 3.6;
  let c1 = cos(ph1); let c2 = cos(ph2); let c3 = cos(ph3); let c4 = cos(ph4);
  let gx = c1 * 0.0405 + c2 * 0.105 + c3 * 0.055 + c4 * 0.054;
  let gz = c1 * 0.027 + c2 * -0.08 + c3 * 0.045 + c4 * -0.045;
  let n_wave = normalize(vec3<f32>(-gx, 1.0, -gz));
  // Calmer surface when animated water is disabled.
  let n_calm = normalize(mix(vec3<f32>(0.0, 1.0, 0.0), n_wave, 0.25 + 0.75 * anim));
  var n = n_calm;
  if (face != 1u) {
    n = normalize(face_normal(face) + n_calm * 0.15);
  }

  let view_vec = normalize(g.cam_pos.xyz - in.world);
  let ndv = max(dot(view_vec, n), 0.0);
  let fres = 0.02 + 0.98 * pow(1.0 - ndv, 4.5);
  let warm_block = vec3<f32>(1.0, 0.64, 0.34);

  // Deep blue-green water body: stronger tint and much higher baseline opacity so the
  // bed only shows through faintly near the surface instead of dominating the look.
  let water_tint = vec3<f32>(select(0.34, 0.30, adv), select(0.64, 0.60, adv), select(0.89, 0.88, adv));
  let albedo = tex.rgb * in.color.rgb * water_tint;
  let ndl_w = max(dot(n, g.sun_dir.xyz), 0.0);
  let wsh = sun_shadow(in.world, n);
  var body_light: vec3<f32>;
  if (adv) {
    // Same vanilla-faithful light model as blocks/entities so water sits correctly in the
    // scene through sunset and night, plus the shadowed sun kicker on the surface.
    let sky_term = celestial_light() * (sky_l * 1.03) * (0.82 + 0.18 * n.y);
    let block_term_a = BLOCK_LIGHT_COLOR * (blk_l * 1.18);
    let sky_luma_w = clamp(dot(sky_term, vec3<f32>(0.299, 0.587, 0.114)), 0.0, 1.0);
    let direct_w = sun_tint() * (sun_strength() * wsh * (0.30 + 0.70 * ndl_w) * sky_l * 0.55);
    body_light = (sky_term + block_term_a * (1.0 - 0.72 * sky_luma_w)) * 0.92 + direct_w;
  } else {
    let ambient_term = g.ambient.rgb * (0.11 + 0.89 * sky_l) * (0.82 + 0.18 * n.y) * 0.92;
    let sun_term = g.sun_color.rgb * ((0.25 + 0.75 * ndl_w) * sky_l) * 0.75 * (0.15 + 0.85 * wsh);
    body_light = ambient_term + sun_term + warm_block * (blk_l * 1.45);
  }
  let ripple = 0.5 + 0.5 * sin(ph1 * 0.7 + ph2 * 0.5);
  let body = albedo * body_light * (0.86 + 0.18 * ripple);

  // Fresnel sky reflection + sun glitter (HDR in advanced mode so highlights bloom).
  let view_out = -view_vec;
  let refl = reflect(view_out, n);
  let refl_up = clamp(refl.y, 0.0, 1.0);
  let sky_refl = mix(g.sky_horizon.rgb, g.sky_zenith.rgb, pow(refl_up, 0.55)) + g.fog_color.rgb * 0.10;
  let half_v = normalize(view_out + g.sun_dir.xyz);
  let nh = max(dot(n, half_v), 0.0);
  let spec_sharp = pow(nh, 220.0);
  let spec_broad = pow(nh, 26.0);
  let spec_amt = (spec_sharp * select(1.4, 3.4, adv) + spec_broad * 0.20) * sky_l * (0.15 + 0.85 * wsh);
  let refl_col = sky_refl + g.sun_color.rgb * spec_amt;

  let base_alpha = select(0.82, 0.87, adv);
  var alpha = clamp(base_alpha + (1.0 - base_alpha) * fres * 0.95 + spec_sharp * 0.35, base_alpha, 0.985);
  var col = mix(body, refl_col, clamp(0.06 + 0.64 * fres + spec_amt * 0.32, 0.0, 1.0));

  // Fog (sun-tinted in advanced mode).
  let dist = length(in.world - g.cam_pos.xyz);
  let f = pow(clamp((dist - g.fog_params.x) / max(g.fog_params.y - g.fog_params.x, 1.0), 0.0, 1.0), 1.45) * g.fog_params.z;
  var fogc = g.fog_color.rgb;
  if (adv) {
    let sd = pow(max(dot(normalize(in.world - g.cam_pos.xyz), g.sun_dir.xyz), 0.0), 3.0) * 0.65;
    fogc = mix(fogc, g.sun_color.rgb * 0.72 + g.fog_color.rgb * 0.46, sd);
  }
  col = mix(col, fogc, f);
  alpha = mix(alpha, 1.0, f * 0.8);
  if (g.fog_params.w > 0.5) {
    alpha = 0.55;
  }
  return vec4<f32>(col, alpha);
}

// ---------------------------------------------------------------------------
// Players (skinned box models)
// ---------------------------------------------------------------------------
@group(1) @binding(0) var skin_tex: texture_2d<f32>;
@group(1) @binding(1) var skin_sampler: sampler;

struct PlayerIn {
  @location(0) pos: vec3<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) light: vec4<f32>, // shade, sky, block, 1
};

struct PlayerOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) light: vec4<f32>,
  @location(2) world: vec3<f32>,
};

@vertex
fn vs_player(in: PlayerIn) -> PlayerOut {
  var out: PlayerOut;
  out.clip = g.view_proj * vec4<f32>(in.pos, 1.0);
  out.uv = in.uv;
  out.light = in.light;
  out.world = in.pos;
  return out;
}

@fragment
fn fs_player(in: PlayerOut) -> @location(0) vec4<f32> {
  let tex = textureSample(skin_tex, skin_sampler, in.uv);
  if (tex.a < 0.08) {
    discard;
  }
  let shade = in.light.x;
  let sky_l = in.light.y;
  let blk_l = in.light.z;
  var light: vec3<f32>;
  if (g.sky_params.z > 0.5) {
    // Same vanilla-faithful light model as blocks, plus the shadowed sun kicker.
    let sky = pow(clamp(sky_l, 0.0, 1.0), 1.25);
    let blk = pow(clamp(blk_l, 0.0, 1.0), 1.35) + blk_l * 0.05;
    let psh = sun_shadow(in.world + vec3<f32>(0.0, 0.6, 0.0), vec3<f32>(0.0, 1.0, 0.0));
    let sky_term = celestial_light() * (sky * 1.06);
    let block_term = BLOCK_LIGHT_COLOR * (blk * 1.18);
    let sky_luma = clamp(dot(sky_term, vec3<f32>(0.299, 0.587, 0.114)), 0.0, 1.0);
    let base = (sky_term + block_term * (1.0 - 0.72 * sky_luma)) * (0.58 + 0.42 * shade);
    let direct = sun_tint() * (sun_strength() * psh * (0.30 + 0.70 * shade) * sky * 0.55);
    light = base + direct;
  } else {
    let sky = pow(sky_l, 1.25);
    let blk = pow(blk_l, 1.35);
    light = g.ambient.rgb * (0.055 + 0.945 * sky) * (0.55 + 0.45 * shade)
      + g.sun_color.rgb * ((0.25 + 0.75 * shade) * sky)
      + vec3<f32>(1.0, 0.72, 0.42) * (blk * 1.35);
  }
  var col = tex.rgb * light;
  // Damage flash: red tint proportional to the hurt amount (stored in light.w).
  col = mix(col, vec3<f32>(1.0, 0.16, 0.10) * (0.35 + 0.65 * (tex.r * 0.5 + 0.5)), clamp(in.light.w, 0.0, 1.0) * 0.55);
  col = apply_fog(col, in.world);
  return vec4<f32>(col, 1.0);
}
