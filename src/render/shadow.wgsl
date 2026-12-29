// Depth-only sun shadow map pass (Advanced Lighting only). Renders opaque + alpha-tested
// blocks from the sun's point of view into a 2048x2048 depth texture that the main scene
// shaders sample with PCF filtering.

struct ShadowGlobals {
  view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> sg: ShadowGlobals;
@group(0) @binding(1) var atlas_tex: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;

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
};

@vertex
fn vs_shadow(in: VIn) -> VOut {
  var out: VOut;
  out.clip = sg.view_proj * vec4<f32>(in.pos, 1.0);
  out.uv = in.uv;
  out.data = in.data;
  return out;
}

@fragment
fn fs_shadow(in: VOut) {
  let tex = textureSample(atlas_tex, atlas_sampler, in.uv);
  // Cutout geometry (leaves, grass, flowers, ...) casts shaped shadows; opaque texels pass.
  if (tex.a < 0.45) {
    discard;
  }
}
