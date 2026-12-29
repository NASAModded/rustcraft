// Blits the offscreen HDR scene to the swapchain with a lightweight contrast-adaptive
// sharpen pass so lower render scales stay readable. When Advanced Lighting is enabled the
// blit also composites the bloom buffer and applies exposure, a luminance-preserving filmic
// shoulder curve (keeps hue/saturation while soft-clipping HDR highlights) and a gentle
// filmic grade. The swapchain target is sRGB, so the hardware encodes linear output.

struct VOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

struct BlitParams {
  // x = advanced post-processing (0/1), y = exposure, z = bloom strength, w = sharpen.
  flags: vec4<f32>,
};

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
@group(0) @binding(2) var<uniform> params: BlitParams;
@group(0) @binding(3) var bloom_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> VOut {
  let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
  var out: VOut;
  out.clip = vec4<f32>(p[idx], 0.0, 1.0);
  out.uv = vec2<f32>(p[idx].x * 0.5 + 0.5, 0.5 - p[idx].y * 0.5);
  return out;
}

// C1-continuous filmic shoulder: linear below the knee so shadow/mid-tone colours are
// untouched, smoothly exponential above it so HDR values roll off toward 1.0.
fn shoulder(x: f32) -> f32 {
  let k = 0.62;
  if (x <= k) {
    return x;
  }
  let t = (x - k) / (1.0 - k);
  return k + (1.0 - k) * (1.0 - exp(-t));
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
  let dims = vec2<f32>(textureDimensions(scene_tex));
  let px = vec2<f32>(1.0 / dims.x, 1.0 / dims.y) * 1.2;
  let c = textureSample(scene_tex, scene_sampler, in.uv);
  let n = textureSample(scene_tex, scene_sampler, in.uv + vec2<f32>(0.0, px.y));
  let s = textureSample(scene_tex, scene_sampler, in.uv - vec2<f32>(0.0, px.y));
  let e = textureSample(scene_tex, scene_sampler, in.uv + vec2<f32>(px.x, 0.0));
  let w = textureSample(scene_tex, scene_sampler, in.uv - vec2<f32>(px.x, 0.0));
  let avg = (n.rgb + s.rgb + e.rgb + w.rgb) * 0.25;
  // Sharpen mostly in mid-tones so noisy dark areas don't get amplified.
  var col = max(c.rgb + (c.rgb - avg) * params.flags.w, vec3<f32>(0.0));

  if (params.flags.x > 0.5) {
    let bloom = textureSampleLevel(bloom_tex, scene_sampler, in.uv, 0.0).rgb;
    let scene = (col + bloom * params.flags.z) * params.flags.y;
    let lum = max(dot(scene, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
    let mapped = shoulder(lum);
    var gcol = scene * (mapped / lum);
    // Soft highlight desaturation as luminance climbs into the HDR range.
    let hi = clamp((lum - 1.0) * 0.22, 0.0, 0.35);
    gcol = mix(gcol, vec3<f32>(mapped), hi);
    // Gentle filmic grade: saturation lift, S-curve contrast and a subtle vignette.
    let l2 = dot(gcol, vec3<f32>(0.2126, 0.7152, 0.0722));
    gcol = mix(vec3<f32>(l2), gcol, 1.12);
    gcol = clamp(gcol, vec3<f32>(0.0), vec3<f32>(1.0));
    gcol = mix(gcol, gcol * gcol * (3.0 - 2.0 * gcol), 0.16);
    let v = in.uv - vec2<f32>(0.5);
    let vig = clamp(1.0 - dot(v, v) * 0.22, 0.80, 1.0);
    gcol = gcol * vig;
    return vec4<f32>(gcol, 1.0);
  }

  return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
