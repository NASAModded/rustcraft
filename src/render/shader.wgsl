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

fn interleaved_gradient_noise(pos: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(pos, vec2<f32>(0.06711056, 0.00583715))));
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

// Evaluates one 3D cloud noise lookup and shapes it into a vertical cloud density.
// Sampling the precomputed volume is far cheaper than stacking procedural 3D octaves
// per ray-march step.
fn cloud_density(p: vec3<f32>, h: f32, cover: f32) -> f32 {
  let wind = vec2<f32>(g.cam_pos.w * 0.0100, g.cam_pos.w * 0.0038);
  let uv = vec3<f32>(p.x * 0.0034 + wind.x, p.y * 0.0068, p.z * 0.0034 + wind.y);
  let n = textureSampleLevel(cloud_noise, cloud_noise_sampler, uv, 0.0);
  // Cumulus height field: the coverage mask selects cloud columns at the flat base and
  // only the densest cores keep rising, giving a flat base and billowing towers.
  let thresh = 0.92 - cover * 0.78;
  var d = (n.r - thresh) * 2.1 - h * 0.58;
  // Fade in just above the flat cloud base.
  d = d * smoothstep(0.0, 0.05, h);
  // Second, higher-frequency lookup only near the cloud boundary carves crisp fractal
  // puffs into the silhouette and thins the interior.
  if (d > -0.30) {
    let uv2 = uv * vec3<f32>(2.85, 2.55, 2.85) + vec3<f32>(0.37, 0.19, 0.63);
    let dn = textureSampleLevel(cloud_noise, cloud_noise_sampler, uv2, 0.0);
    let detail = dn.g * 0.46 + dn.b * 0.54;
    d = d - (1.0 - detail) * 0.55 * clamp(d * 4.0 + 0.45, 0.0, 1.0);
  }
  return smoothstep(0.02, 0.20, d);
}

// Optional high-quality clouds: a ray-march through a 96-block cumulus slab using the
// precomputed Perlin-Worley 3D noise volume, with two-sample sun optical depth,
// multiple-scattering approximation, silver lining and early termination.
fn render_hd_clouds(dir: vec3<f32>, frag: vec2<f32>, sky_col: vec3<f32>) -> vec3<f32> {
  let ro = g.cam_pos.xyz;
  let base_y = 184.0;
  let top_y = 280.0;
  let cover = clamp(g.sky_zenith.w, 0.05, 0.95);
  var tmin = 0.0;
  var tmax = 0.0;
  if (abs(dir.y) < 0.0005) {
    if (ro.y < base_y - 1.0 || ro.y > top_y + 1.0) {
      return sky_col;
    }
    tmin = 0.0;
    tmax = 380.0;
  } else {
    let ta = (base_y - ro.y) / dir.y;
    let tb = (top_y - ro.y) / dir.y;
    tmin = max(min(ta, tb), 0.0);
    tmax = min(max(ta, tb), 480.0);
  }
  if (tmax <= tmin) {
    return sky_col;
  }
  let steps: i32 = 34;
  let dt = (tmax - tmin) / f32(steps);
  let jitter = interleaved_gradient_noise(frag);
  var t = tmin + dt * (0.25 + 0.50 * jitter);
  var trans = 1.0;
  var acc = vec3<f32>(0.0);
  let sun = g.sun_dir.xyz;
  let day = g.sun_dir.w;
  let sun_col = g.sun_color.rgb;
  // Ambient sky fill: bright above, cool/dark under the cloud base.
  let amb_top = g.ambient.rgb * 0.52 + g.sky_zenith.rgb * 0.30;
  let amb_bottom = g.ambient.rgb * 0.20 + g.sky_zenith.rgb * 0.10 + vec3<f32>(0.008, 0.012, 0.024);
  let haze_col = g.fog_color.rgb * 0.88 + sun_col * 0.20;
  let sun_fwd = pow(max(dot(dir, sun), 0.0), 6.0);
  let day_direct = 0.08 + 0.92 * day;
  for (var i: i32 = 0; i < steps; i = i + 1) {
    let p = ro + dir * t;
    let h = clamp((p.y - base_y) / (top_y - base_y), 0.0, 1.0);
    let dens = cloud_density(p, h, cover);
    if (dens > 0.015) {
      // Two-sample optical depth toward the sun: local puffs + large-scale body shadow.
      let p1 = p + sun * 18.0;
      let h1 = clamp((p1.y - base_y) / (top_y - base_y), 0.0, 1.0);
      let p2 = p + sun * 60.0;
      let h2 = clamp((p2.y - base_y) / (top_y - base_y), 0.0, 1.0);
      let od = cloud_density(p1, h1, cover) * 1.00 + cloud_density(p2, h2, cover) * 0.72;
      let direct_tr = exp(-od * 4.8);
      // Cheap multiple-scattering lobe keeps dense cores luminous instead of black.
      let ms = exp(-od * 1.20) * 0.17 + exp(-od * 0.35) * 0.06;
      let hlight = 0.56 + 0.44 * smoothstep(0.06, 0.70, h);
      let amb = mix(amb_bottom, amb_top, smoothstep(0.05, 0.85, h)) * (0.22 + 0.78 * (1.0 - dens * 0.85));
      var c = amb + sun_col * (direct_tr + ms) * hlight * 2.05 * day_direct;
      // Silver lining when looking toward the sun through thinner cloud.
      c = c + sun_col * sun_fwd * (1.0 - dens * 0.75) * (0.35 + 0.65 * direct_tr) * 0.80 * day_direct;
      // Aerial perspective with distance.
      c = mix(c, haze_col, clamp(t / 560.0, 0.0, 1.0) * 0.55);
      let sigma = dens * dt * 0.052;
      let a = 1.0 - exp(-sigma);
      acc = acc + trans * a * c;
      trans = trans * (1.0 - a);
      if (trans < 0.025) {
        break;
      }
    }
    t = t + dt;
  }
  return sky_col * trans + acc;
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
  col = col + g.sun_color.rgb * side * 0.45;

  if (adv) {
    let day = g.sun_dir.w;
    let sun_az = normalize(vec2<f32>(sun.x, sun.z) + vec2<f32>(1e-5, 0.0));
    let dir_az = normalize(vec2<f32>(dir.x, dir.z) + vec2<f32>(1e-5, 0.0));
    let az = max(dot(dir_az, sun_az), 0.0);
    let twilight = 1.0 - smoothstep(0.0, 0.42, abs(sun.y));
    // Deeper zenith gradient with extra horizon scattering toward the sun's azimuth.
    col = col + g.sky_zenith.rgb * 0.10 * up * up;
    col = col + (g.ambient.rgb * 0.10 + g.sun_color.rgb * (pow(az, 3.0) * 0.55)) * pow(1.0 - up, 3.0) * (0.35 + 0.65 * day);
    col = col + vec3<f32>(1.0, 0.36, 0.12) * (pow(az, 4.0) * pow(1.0 - up, 4.0) * twilight * 0.95);
    let anti = pow(max(dot(dir_az, -sun_az), 0.0), 2.0) * twilight * pow(1.0 - up, 3.0);
    col = col + vec3<f32>(0.24, 0.10, 0.30) * anti * 0.45;
    // HDR sun: blinding core + layered halo / Mie forward scattering feeds bloom.
    let halo = pow(sd, 24.0) * 0.28 + pow(sd, 180.0) * 0.75 + pow(sd, 6.0) * 0.10;
    col = col + g.sun_color.rgb * halo * (0.55 + 0.85 * sun_up) * (0.35 + 0.65 * day) * 1.25;
    let disc = smoothstep(0.99935, 0.99982, sd) * sun_up;
    col = col + (g.sun_color.rgb * 20.0 + vec3<f32>(1.0, 0.86, 0.62) * 7.0) * disc;
    // Pale moon opposite the sun at night.
    let moon_dir = normalize(vec3<f32>(-sun.x, -sun.y, -sun.z));
    let md = max(dot(dir, moon_dir), 0.0);
    let night = 1.0 - day;
    let moon = smoothstep(0.9993, 0.99975, md) * night;
    col = col + vec3<f32>(0.86, 0.92, 1.0) * moon * 2.4 + vec3<f32>(0.30, 0.42, 0.68) * pow(md, 160.0) * night * 0.45;
  } else {
    // Sun halo + disc.
    let halo = pow(sd, 24.0) * 0.18 + pow(sd, 180.0) * 0.55;
    col = col + g.sun_color.rgb * halo * (0.35 + 0.65 * sun_up);
    let disc = smoothstep(0.99945, 0.99982, sd) * sun_up;
    col = mix(col, g.sun_color.rgb * 2.4 + vec3<f32>(0.45, 0.38, 0.28), disc);
  }

  // Stars (visible at night).
  let stars_vis = g.sky_horizon.w;
  if (stars_vis > 0.01 && dir.y > 0.0) {
    let sp = dir * 170.0;
    let cell = floor(sp);
    let f = fract(sp) - 0.5;
    let h = hash31(cell);
    let twinkle = 0.78 + 0.22 * sin(g.cam_pos.w * 1.7 + h * 43.0);
    let star = smoothstep(0.11, 0.0, length(f)) * step(0.9935, h);
    col = col + vec3<f32>(0.85, 0.9, 1.0) * star * stars_vis * twinkle * 0.9;
  }

  // Clouds: fast procedural layer by default, optional volumetric ray-march when enabled.
  if (g.sky_params.x > 0.5) {
    if (g.sky_params.y > 0.5) {
      col = render_hd_clouds(dir, in.clip.xy, col);
    } else if (dir.y > 0.012) {
      // Fast cloud plane (single 4-octave fbm lookup per sky pixel).
      let plane_h = 190.0;
      let t = (plane_h - g.cam_pos.y) / dir.y;
      let wp = g.cam_pos.xz + dir.xz * t;
      let wind = vec2<f32>(g.cam_pos.w * 0.010, g.cam_pos.w * 0.004);
      let n = fbm_clouds(wp * 0.0120 + wind + vec2<f32>(1.72, 2.31));
      let cover = g.sky_zenith.w;
      let threshold = 0.93 - cover * 0.62;
      let c = smoothstep(threshold, threshold + 0.11, n);
      let horizon_fade = smoothstep(0.012, 0.09, dir.y);
      let dist_fade = exp(-max(t - 140.0, 0.0) * 0.0042);
      let sun_lit = smoothstep(-0.18, 0.45, sun.y);
      let day = g.sun_dir.w;
      let lit = smoothstep(threshold, threshold + 0.20, n);
      // Soft white sunlit tops fading to cool ambient shadow at the base.
      let cloud_bright = (mix(g.sky_horizon.rgb * 0.72, vec3<f32>(0.93, 0.94, 0.96), 0.74) * (0.78 + 0.22 * sun_lit) + g.sun_color.rgb * 0.08) * (0.18 + 0.82 * day);
      let cloud_dark = mix(g.ambient.rgb * 0.62, g.sky_horizon.rgb * 0.62, 0.50) * (0.35 + 0.65 * day);
      var ccol = mix(cloud_dark, cloud_bright, lit);
      ccol = ccol + g.sun_color.rgb * pow(sd, 9.0) * 0.30 * sun_lit;
      let alpha = clamp(c * horizon_fade * dist_fade * 0.94, 0.0, 0.97);
      col = mix(col, ccol, alpha);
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

fn shade_block(in: VOut, albedo: vec3<f32>) -> vec3<f32> {
  let face = (in.data >> 16u) & 0xFu;
  let flags = (in.data >> 20u) & 0x7u;
  let sky_l = f32((in.data >> 24u) & 0xFu) / 15.0;
  let block_l = f32((in.data >> 28u) & 0xFu) / 15.0;
  var n = face_normal(face);
  // Foliage is treated as semi-translucent canopy: lit from above instead of harsh side shading.
  if ((flags & 4u) != 0u) {
    n = normalize(vec3<f32>(0.22, 1.0, 0.16));
  }
  let adv = g.sky_params.z > 0.5;
  let emissive = (flags & 1u) != 0u;

  if (adv) {
    let ndl = dot(n, g.sun_dir.xyz);
    let sky_curve = pow(sky_l, 1.5);
    let blk_curve = pow(block_l, 1.5) + block_l * 0.06;
    // Hemisphere ambient: cool sky fill from above, warm ground bounce from below.
    let up = n.y * 0.5 + 0.5;
    let sky_fill = mix(
      g.ambient.rgb * 0.55 + vec3<f32>(0.035, 0.03, 0.025),
      g.ambient.rgb * 0.82 + g.sky_zenith.rgb * 0.20,
      up
    );
    let diffuse = clamp((ndl + 0.10) / 1.10, 0.0, 1.0);
    let sh = sun_shadow(in.world, n);
    let sun_elev = abs(g.sun_dir.xyz.y);
    let sun_low = 1.0 - smoothstep(0.0, 0.5, sun_elev);
    // Golden-hour fill: at low sun angles, tint and lift the hemisphere light toward the
    // warm sunset colour so terrain stays readable and glowing instead of going black.
    let twilight = clamp(sun_low * (0.30 + 0.70 * g.sun_dir.w), 0.0, 1.0);
    let sky_fill_tw = mix(sky_fill, sky_fill * 2.4 + g.sun_color.rgb * vec3<f32>(0.90, 0.55, 0.25), twilight * 0.90);
    // Punchy sun/ambient balance: direct sunlight dominates open surfaces while the
    // hemisphere fill stays dim (and neutral-warm at golden hour) so cast shadows read.
    let amb_k = mix(mix(0.90, 0.58, g.sun_dir.w), 1.05, twilight);
    let direct = g.sun_color.rgb * (pow(diffuse, 1.7) * 1.70) * sky_curve * (0.55 + 0.45 * g.sun_dir.w) * (sh * 0.95 + 0.05);
    let ambient_term = sky_fill_tw * amb_k;
    let warm_block = vec3<f32>(1.0, 0.60, 0.30);
    let block_term = warm_block * (blk_curve * 1.85 + block_l * 0.10);
    var col = albedo * (ambient_term + direct + block_term);
    if (emissive) {
      // Emissive blocks write HDR values (> 1) so the bloom pass picks them up.
      col = albedo * vec3<f32>(1.28, 1.14, 0.94) * (1.35 + 1.75 * block_l);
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
  let ambient_term = g.ambient.rgb * (0.11 + 0.89 * sky_l) * (0.82 + 0.18 * n.y) * select(0.92, 0.82, adv);
  let sun_term = g.sun_color.rgb * ((0.25 + 0.75 * ndl_w) * sky_l) * select(0.75, 0.68, adv) * (0.15 + 0.85 * wsh);
  let block_term = warm_block * (blk_l * 1.45);
  let body_light = ambient_term + sun_term + block_term;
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
    let sky = pow(sky_l, 1.5);
    let blk = pow(blk_l, 1.5);
    let sky_fill = g.ambient.rgb * 0.86 + g.sky_zenith.rgb * 0.16;
    let psh = sun_shadow(in.world + vec3<f32>(0.0, 0.6, 0.0), vec3<f32>(0.0, 1.0, 0.0));
    let sun_low_p = 1.0 - smoothstep(0.0, 0.5, abs(g.sun_dir.xyz.y));
    let twilight_p = clamp(sun_low_p * (0.30 + 0.70 * g.sun_dir.w), 0.0, 1.0);
    let sky_fill_p = mix(sky_fill, sky_fill * 2.4 + g.sun_color.rgb * vec3<f32>(0.90, 0.55, 0.25), twilight_p * 0.90);
    let amb_p = mix(mix(0.90, 0.66, g.sun_dir.w), 1.05, twilight_p);
    let direct = g.sun_color.rgb * (0.30 + 0.70 * shade) * sky * (0.50 + 0.50 * g.sun_dir.w) * (0.12 + 0.88 * psh) * 1.38;
    let ambient = sky_fill_p * amb_p * (0.66 + 0.34 * shade) * mix(0.20 + 0.80 * sky, 1.0, twilight_p);
    light = ambient + direct + vec3<f32>(1.0, 0.62, 0.32) * (blk * 1.75);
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
