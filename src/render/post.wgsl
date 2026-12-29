// Bloom post-processing passes (used only when Advanced Lighting is enabled):
//   fs_bloom_extract : thresholded 4-tap downsample of the HDR scene to quarter resolution
//   fs_bloom_blur    : 5-tap separable Gaussian blur (run horizontally then vertically)

struct VOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

struct PostParams {
  // extract: x = threshold, y = knee
  // blur:    xy = step direction * radius in UV space
  params: vec4<f32>,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var<uniform> params: PostParams;

@vertex
fn vs_post(@builtin(vertex_index) idx: u32) -> VOut {
  let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
  var out: VOut;
  out.clip = vec4<f32>(p[idx], 0.0, 1.0);
  out.uv = vec2<f32>(p[idx].x * 0.5 + 0.5, 0.5 - p[idx].y * 0.5);
  return out;
}

@fragment
fn fs_bloom_extract(in: VOut) -> @location(0) vec4<f32> {
  let dims = vec2<f32>(textureDimensions(src_tex));
  let o = vec2<f32>(0.5 / dims.x, 0.5 / dims.y);
  let c = (
    textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-o.x, -o.y)).rgb +
    textureSample(src_tex, src_sampler, in.uv + vec2<f32>(o.x, -o.y)).rgb +
    textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-o.x, o.y)).rgb +
    textureSample(src_tex, src_sampler, in.uv + vec2<f32>(o.x, o.y)).rgb
  ) * 0.25;
  let br = max(c.r, max(c.g, c.b));
  let thr = params.params.x;
  let knee = params.params.y;
  let soft = clamp(br - thr + knee, 0.0, 2.0 * knee);
  let soft2 = soft * soft / (4.0 * knee + 1e-5);
  let contrib = max(soft2, br - thr) / max(br, 1e-5);
  return vec4<f32>(c * contrib, 1.0);
}

@fragment
fn fs_bloom_blur(in: VOut) -> @location(0) vec4<f32> {
  let d = params.params.xy;
  var col = textureSample(src_tex, src_sampler, in.uv).rgb * 0.2270270270;
  let o1 = d * 1.3846153846;
  let o2 = d * 3.2307692308;
  col += (textureSample(src_tex, src_sampler, in.uv + o1).rgb + textureSample(src_tex, src_sampler, in.uv - o1).rgb) * 0.3162162162;
  col += (textureSample(src_tex, src_sampler, in.uv + o2).rgb + textureSample(src_tex, src_sampler, in.uv - o2).rgb) * 0.0702702703;
  return vec4<f32>(col, 1.0);
}
