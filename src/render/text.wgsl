// In-world sign text: textured quads sampled from the vanilla ascii font sheet.
struct TextGlobals {
  view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> tg: TextGlobals;
@group(0) @binding(1) var font_tex: texture_2d<f32>;
@group(0) @binding(2) var font_sampler: sampler;

struct VIn {
  @location(0) pos: vec3<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) color: vec4<f32>,
};

struct VOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) color: vec4<f32>,
};

@vertex
fn vs_text(in: VIn) -> VOut {
  var out: VOut;
  out.clip = tg.view_proj * vec4<f32>(in.pos, 1.0);
  out.uv = in.uv;
  out.color = in.color;
  return out;
}

@fragment
fn fs_text(in: VOut) -> @location(0) vec4<f32> {
  let a = textureSample(font_tex, font_sampler, in.uv).a;
  if (a < 0.5) {
    discard;
  }
  return vec4<f32>(in.color.rgb, in.color.a);
}
