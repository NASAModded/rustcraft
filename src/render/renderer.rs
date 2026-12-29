//! wgpu scene renderer. Runs inside an egui paint callback:
//! `prepare` renders sky + chunks + water to an offscreen target (optionally at a
//! dynamic resolution), then `paint` blits and sharpens it into the swapchain pass
//! before egui draws HUD widgets on top.

use crate::math::{aabb_in_frustum, frustum_planes, v3, Mat4};
use crate::render::entities::{ITEM_ATLAS_SIZE, ITEM_TILE_SIZE};
use crate::render::player::{build_hand_mesh, build_mob_mesh, build_mob_overlay_mesh, build_player_mesh, normalize_skin, LayeredMesh, PlayerMesh, PlayerVertex};
use crate::render::{GpuMeshOp, RenderBridge, RenderFeedback, SkinUpload};
use crate::world::assets::Assets;
use crate::world::mesh::{ChunkMesh, Vertex};
use crate::world::mesher::ChunkPos;
use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use wgpu::util::DeviceExt;

// HDR linear scene target used when Advanced Lighting is on (bloom + filmic tonemapping need
// the extra range). When Advanced Lighting is off the scene renders to an 8-bit sRGB target
// instead: half the colour bandwidth per rendered pixel and per blit sample (4 vs 8 bytes),
// which matters most on integrated GPUs such as Intel UHD / Iris Xe.
const HDR_SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LDR_SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const CLOUD_NOISE_SIZE: usize = 96;
/// Vanilla clouds.png is 256x256 cloud cells of 12x12 blocks each.
const CLOUD_CELL_GRID: usize = 256;
/// Sun shadow map edge on discrete GPUs.
const SHADOW_SIZE: u32 = 2048;
/// Sun shadow map edge on integrated GPUs (4x fewer shadow texels to rasterise and filter).
const SHADOW_SIZE_INTEGRATED: u32 = 1024;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    cam_fwd: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    sun_dir: [f32; 4],
    sky_zenith: [f32; 4],
    sky_horizon: [f32; 4],
    sun_color: [f32; 4],
    ambient: [f32; 4],
    fog_color: [f32; 4],
    fog_params: [f32; 4],
    /// x = clouds enabled, y = realistic volumetric clouds, z = advanced HDR lighting,
    /// w = animated water.
    sky_params: [f32; 4],
    light_vp: [[f32; 4]; 4],
    /// x = shadows enabled, y = 1 / shadow map size, z = depth bias, w = 1 on integrated GPUs
    /// (enables the cheaper cloud / post-processing paths).
    shadow_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShadowGlobals {
    view_proj: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlitParams {
    /// x = advanced post-processing on/off, y = exposure, z = bloom strength, w = sharpen.
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostParams {
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TextVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

fn sign_text_color(color: [u8; 3], glowing: bool, light: f32) -> [f32; 4] {
    let mut r = color[0] as f32 / 255.0;
    let mut g = color[1] as f32 / 255.0;
    let mut b = color[2] as f32 / 255.0;
    if glowing {
        if color == [0, 0, 0] {
            // Vanilla replaces glowing black with a warm pale outline colour.
            r = 0.94;
            g = 0.91;
            b = 0.78;
        }
        [r.powf(2.2) * 1.75, g.powf(2.2) * 1.75, b.powf(2.2) * 1.75, 1.0]
    } else {
        let k = light.clamp(0.18, 1.0);
        let s = 0.42;
        [((r * s).max(0.02)).powf(2.2) * k, ((g * s).max(0.02)).powf(2.2) * k, ((b * s).max(0.02)).powf(2.2) * k, 1.0]
    }
}

/// Builds world-space glyph quads for one face (front or back) of a sign, matching vanilla's
/// SignBlockEntityRenderer.setTextAngles / renderText transforms.
fn build_sign_side(out: &mut Vec<TextVertex>, sign: &crate::render::SignRenderData, front: bool, adv: &[u8; 128]) {
    let (lines, color, glowing) = if front {
        (&sign.front, sign.front_color, sign.front_glow)
    } else {
        (&sign.back, sign.back_color, sign.back_glow)
    };
    if lines.iter().all(|l| l.is_empty()) {
        return;
    }
    let (text_scale, y0, text_off, extra_off) = if sign.hanging {
        (0.9f32, 0.9375f32, [0.0f32, -0.32, 0.073], [0.0f32, -0.3125, 0.0])
    } else if sign.wall {
        (2.0 / 3.0, 0.5f32, [0.0f32, 0.33333334, 0.046666667], [0.0f32, -0.3125, -0.4375])
    } else {
        (2.0 / 3.0, 0.5f32, [0.0f32, 0.33333334, 0.046666667], [0.0f32, 0.0, 0.0])
    };
    let s = 0.015625 * text_scale;
    let a = -sign.rotation_deg.to_radians();
    let (sa, ca) = a.sin_cos();
    let rot = |x: f32, z: f32| (x * ca + z * sa, -x * sa + z * ca);
    let c4 = sign_text_color(color, glowing, sign.light);
    for (line_idx, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut glyphs: Vec<(usize, f32)> = Vec::new();
        let mut total = 0.0f32;
        let mut skip_next = false;
        for ch in line.chars() {
            if skip_next {
                skip_next = false;
                continue;
            }
            if ch == '\u{00a7}' {
                skip_next = true;
                continue;
            }
            if ch == ' ' {
                glyphs.push((32, 4.0));
                total += 4.0;
            } else {
                let code = ch as u32;
                let (cell, width) = if (0x21..=0x7E).contains(&code) {
                    (code as usize, adv[(code as usize).min(127)] as f32)
                } else {
                    (b'?' as usize, adv[b'?' as usize] as f32)
                };
                glyphs.push((cell, width));
                total += width;
            }
        }
        if glyphs.is_empty() {
            continue;
        }
        // Vanilla wraps long sign lines to the sign's 90 px text width and renders only the
        // first wrapped line; scale horizontally instead so no characters are lost.
        let xscale = if total > 90.0 { 90.0 / total } else { 1.0 };
        let mut cursor = -total * xscale * 0.5;
        let line_y = line_idx as f32 * 10.0 - 20.0;
        for (cell, adv) in glyphs {
            let u0 = (cell % 16) as f32 / 16.0;
            let v0 = (cell / 16) as f32 / 16.0;
            let u1 = u0 + 1.0 / 16.0;
            let v1 = v0 + 1.0 / 16.0;
            let gx0 = cursor;
            let gx1 = cursor + 8.0 * xscale;
            let gy0 = line_y;
            let gy1 = line_y + 8.0;
            let quad = [(gx0, gy0, u0, v0), (gx1, gy0, u1, v0), (gx1, gy1, u1, v1), (gx0, gy1, u0, v1)];
            let mut corners = [([0.0f32; 3], [0.0f32; 2]); 4];
            for (k, (qx, qy, u, v)) in quad.iter().enumerate() {
                let tx = text_off[0] + s * qx;
                let ty = text_off[1] + s * (-qy);
                let tz = text_off[2];
                let (lx, lz) = if front { (tx, tz) } else { (-tx, -tz) };
                let lx = extra_off[0] + lx;
                let lz = extra_off[2] + lz;
                let (rx, rz) = rot(lx, lz);
                corners[k] = (
                    [sign.pos[0] + 0.5 + rx, sign.pos[1] + y0 + extra_off[1] + ty, sign.pos[2] + 0.5 + rz],
                    [*u, *v],
                );
            }
            for idx in [0usize, 1, 2, 0, 2, 3] {
                let (p, uv) = corners[idx];
                out.push(TextVertex { pos: p, uv, color: c4 });
            }
            cursor += adv * xscale;
        }
    }
}

fn build_sign_text_vertices(signs: &[crate::render::SignRenderData], adv: &[u8; 128], out: &mut Vec<TextVertex>) {
    out.clear();
    for sign in signs {
        build_sign_side(out, sign, true, adv);
        build_sign_side(out, sign, false, adv);
    }
}

struct GpuSubMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    tris: usize,
}

struct GpuChunk {
    opaque: Option<GpuSubMesh>,
    cutout: Option<GpuSubMesh>,
    water: Option<GpuSubMesh>,
    min: [f32; 3],
    max: [f32; 3],
    center: [f32; 3],
    bytes: usize,
}

fn make_sub_mesh(device: &wgpu::Device, data: &crate::world::mesh::MeshData) -> Option<GpuSubMesh> {
    if data.indices.is_empty() || data.vertices.is_empty() {
        return None;
    }
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("sub_vertices"),
        contents: bytemuck::cast_slice(&data.vertices),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    });
    let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("sub_indices"),
        contents: bytemuck::cast_slice(&data.indices),
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
    });
    Some(GpuSubMesh {
        vertices,
        indices,
        index_count: data.indices.len() as u32,
        tris: data.tri_count(),
    })
}

/// Grow-only GPU vertex/index buffers for geometry that is rebuilt every frame (players, mobs,
/// first-person hand, dropped items). Re-uploading through `queue.write_buffer` into existing
/// buffers avoids allocating fresh wgpu buffers in the driver every frame, which is noticeably
/// cheaper on integrated GPUs such as Intel Iris Xe.
struct DynamicMesh {
    vertices: Option<wgpu::Buffer>,
    indices: Option<wgpu::Buffer>,
    vertex_cap: u64,
    index_cap: u64,
    index_count: u32,
    tris: usize,
}

impl DynamicMesh {
    const fn new() -> Self {
        Self { vertices: None, indices: None, vertex_cap: 0, index_cap: 0, index_count: 0, tris: 0 }
    }

    fn is_empty(&self) -> bool {
        self.index_count == 0
    }

    fn clear(&mut self) {
        self.index_count = 0;
        self.tris = 0;
    }

    fn upload<V: bytemuck::Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, label: &str, vertices: &[V], indices: &[u32]) {
        if vertices.is_empty() || indices.is_empty() {
            self.clear();
            return;
        }
        let vbytes: &[u8] = bytemuck::cast_slice(vertices);
        let ibytes: &[u8] = bytemuck::cast_slice(indices);
        let vlen = vbytes.len() as u64;
        let ilen = ibytes.len() as u64;
        if self.vertices.is_none() || self.vertex_cap < vlen {
            let cap = vlen.next_power_of_two().max(4096);
            self.vertices = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.vertex_cap = cap;
        }
        if self.indices.is_none() || self.index_cap < ilen {
            let cap = ilen.next_power_of_two().max(2048);
            self.indices = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: cap,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.index_cap = cap;
        }
        if let Some(vb) = &self.vertices {
            queue.write_buffer(vb, 0, vbytes);
        }
        if let Some(ib) = &self.indices {
            queue.write_buffer(ib, 0, ibytes);
        }
        self.index_count = indices.len() as u32;
        self.tris = indices.len() / 3;
    }

    fn upload_mesh_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        data: Option<&crate::world::mesh::MeshData>,
    ) {
        match data {
            Some(d) if !d.vertices.is_empty() && !d.indices.is_empty() => {
                self.upload(device, queue, label, &d.vertices, &d.indices);
            }
            _ => self.clear(),
        }
    }
}

impl GpuChunk {
    fn from_mesh(device: &wgpu::Device, mesh: &ChunkMesh, pos: ChunkPos) -> Self {
        let make = |data: &crate::world::mesh::MeshData| -> Option<GpuSubMesh> { make_sub_mesh(device, data) };
        let x = (pos.0 * 16) as f32;
        let z = (pos.1 * 16) as f32;
        let min_y = mesh.min_y as f32 - 1.0;
        let max_y = mesh.max_y as f32 + 2.0;
        let bytes = mesh.byte_len();
        Self {
            opaque: make(&mesh.opaque),
            cutout: make(&mesh.cutout),
            water: make(&mesh.water),
            min: [x - 1.0, min_y, z - 1.0],
            max: [x + 17.0, max_y, z + 17.0],
            center: [x + 8.0, (min_y + max_y) * 0.5, z + 8.0],
            bytes,
        }
    }
}

struct SceneTarget {
    width: u32,
    height: u32,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    blit_bind_group: wgpu::BindGroup,
    bloom_a_view: wgpu::TextureView,
    bloom_b_view: wgpu::TextureView,
    bloom_extract_bg: wgpu::BindGroup,
    bloom_blur_h_bg: wgpu::BindGroup,
    bloom_blur_v_bg: wgpu::BindGroup,
    _bloom_a: wgpu::Texture,
    _bloom_b: wgpu::Texture,
    _blur_h_buf: wgpu::Buffer,
    _blur_v_buf: wgpu::Buffer,
}

pub struct SceneRenderer {
    target_format: wgpu::TextureFormat,
    globals_buf: wgpu::Buffer,
    scene_layout: wgpu::BindGroupLayout,
    scene_bind_group: wgpu::BindGroup,
    atlas_tex: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    item_atlas_view: wgpu::TextureView,
    atlas_sampler: wgpu::Sampler,
    sky_pipeline: wgpu::RenderPipeline,
    opaque_pipeline: wgpu::RenderPipeline,
    cutout_pipeline: wgpu::RenderPipeline,
    water_pipeline: wgpu::RenderPipeline,
    /// Pixel format of the offscreen scene target: LDR sRGB by default, HDR (Rgba16Float) when
    /// Advanced Lighting is enabled. The pipelines above are rebuilt when this toggles.
    scene_format: wgpu::TextureFormat,
    scene_shader: wgpu::ShaderModule,
    scene_pl: wgpu::PipelineLayout,
    player_layout: wgpu::BindGroupLayout,
    player_pl: wgpu::PipelineLayout,
    player_pipeline: wgpu::RenderPipeline,
    /// Integrated GPU detected (Intel UHD / Iris Xe, AMD APU): enables the bandwidth- and
    /// ALU-saving paths (smaller shadow map, one bloom blur iteration, 4-octave fast clouds).
    integrated_gpu: bool,
    shadow_size: u32,
    default_skins: [(wgpu::Texture, wgpu::BindGroup); 2],
    skins: HashMap<u128, (wgpu::Texture, wgpu::BindGroup)>,
    skin_sampler: wgpu::Sampler,
    player_mesh: DynamicMesh,
    player_draws: Vec<(u32, u32, u128, bool)>,
    mob_mesh: DynamicMesh,
    mob_draws: Vec<(u32, u32, u128, bool)>,
    hand_mesh: DynamicMesh,
    hand_block_opaque: DynamicMesh,
    hand_block_cutout: DynamicMesh,
    item_atlas: wgpu::Texture,
    world_items_opaque: DynamicMesh,
    world_items_cutout: DynamicMesh,
    blit_layout: wgpu::BindGroupLayout,
    blit_pipeline: wgpu::RenderPipeline,
    blit_sampler: wgpu::Sampler,
    blit_params_buf: wgpu::Buffer,
    bloom_extract_params: wgpu::Buffer,
    post_layout: wgpu::BindGroupLayout,
    bloom_extract_pipeline: wgpu::RenderPipeline,
    bloom_blur_pipeline: wgpu::RenderPipeline,
    cloud_noise_sampler: wgpu::Sampler,
    cloud_noise_view: wgpu::TextureView,
    cloud_noise_tex: Option<wgpu::Texture>,
    cloud_noise_ready: bool,
    /// 256x256 R8 occupancy grid of vanilla cloud cells (12x12 blocks each) for fast clouds.
    _cloud_cells_tex: wgpu::Texture,
    cloud_cells_view: wgpu::TextureView,
    shadow_view: wgpu::TextureView,
    _shadow_tex: wgpu::Texture,
    shadow_sampler: wgpu::Sampler,
    shadow_layout: wgpu::BindGroupLayout,
    shadow_uniform_buf: wgpu::Buffer,
    shadow_bind_group: wgpu::BindGroup,
    shadow_pipeline: wgpu::RenderPipeline,
    text_layout: wgpu::BindGroupLayout,
    text_shader: wgpu::ShaderModule,
    text_pl: wgpu::PipelineLayout,
    text_pipeline: wgpu::RenderPipeline,
    text_bind_group: wgpu::BindGroup,
    _text_font_tex: wgpu::Texture,
    font_adv: [u8; 128],
    text_vbuf: Option<wgpu::Buffer>,
    text_vcap: usize,
    text_vcount: u32,
    chunks: HashMap<ChunkPos, GpuChunk>,
    target: Option<SceneTarget>,
    gpu_mesh_bytes: usize,
    visible_scratch: Vec<(f32, ChunkPos, [f32; 3], usize)>,
    water_scratch: Vec<(f32, ChunkPos)>,
    casters_scratch: Vec<ChunkPos>,
    text_scratch: Vec<TextVertex>,
    feedback: RenderFeedback,
}

fn create_skin_texture(device: &wgpu::Device, queue: &wgpu::Queue, w: u32, h: u32, rgba: &[u8]) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustcraft_skin"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    texture
}

fn make_skin_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("skin_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

fn create_atlas(device: &wgpu::Device, queue: &wgpu::Queue, assets: &Assets) -> (wgpu::Texture, wgpu::TextureView) {
    let size = assets.atlas_size;
    let mips = (size as f32).log2().floor() as u32 + 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustcraft_atlas"),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    upload_atlas_mips(queue, &texture, size, &assets.atlas_rgba);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_atlas_rgba(device: &wgpu::Device, queue: &wgpu::Queue, size: u32, rgba: &[u8]) -> (wgpu::Texture, wgpu::TextureView) {
    let mips = (size as f32).log2().floor() as u32 + 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustcraft_atlas_reload"),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    upload_atlas_mips(queue, &texture, size, rgba);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn upload_atlas_mips(queue: &wgpu::Queue, texture: &wgpu::Texture, size: u32, rgba: &[u8]) {
    let mips = (size as f32).log2().floor() as u32 + 1;
    let mut level: Vec<u8> = rgba.to_vec();
    let mut w = size;
    let mut h = size;
    for mip in 0..mips {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: mip,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &level,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        if w == 1 && h == 1 {
            break;
        }
        let nw = (w / 2).max(1);
        let nh = (h / 2).max(1);
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut acc = [0u32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(w - 1);
                        let sy = (y * 2 + dy).min(h - 1);
                        let i = ((sy * w + sx) * 4) as usize;
                        for c in 0..4 {
                            acc[c] += level[i + c] as u32;
                        }
                    }
                }
                let o = ((y * nw + x) * 4) as usize;
                for c in 0..4 {
                    next[o + c] = (acc[c] / 4) as u8;
                }
            }
        }
        level = next;
        w = nw;
        h = nh;
    }
}

fn make_scene_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals_buf: &wgpu::Buffer,
    atlas_view: &wgpu::TextureView,
    atlas_sampler: &wgpu::Sampler,
    item_atlas_view: &wgpu::TextureView,
    cloud_noise_view: &wgpu::TextureView,
    cloud_noise_sampler: &wgpu::Sampler,
    cloud_cells_view: &wgpu::TextureView,
    shadow_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: globals_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(atlas_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(atlas_sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(item_atlas_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(cloud_noise_view) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(cloud_noise_sampler) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(shadow_view) },
            wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(shadow_sampler) },
            wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(cloud_cells_view) },
        ],
    })
}

// ---------------------------------------------------------------------------
// Precomputed tileable 3D cloud noise (generated once on demand when the
// optional Realistic Clouds toggle is first enabled).
// ---------------------------------------------------------------------------
fn hash3i(x: i64, y: i64, z: i64, seed: u64) -> f32 {
    let mut h = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (z as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h >> 40) & 0xFF_FFFF) as f32 / 16_777_215.0
}

fn grad3(cx: i64, cy: i64, cz: i64, seed: u64) -> [f32; 3] {
    [
        hash3i(cx, cy, cz, seed) * 2.0 - 1.0,
        hash3i(cx, cy, cz, seed ^ 0xA5A5_5A5A_1234_5678) * 2.0 - 1.0,
        hash3i(cx, cy, cz, seed ^ 0x5A5A_A5A5_8765_4321) * 2.0 - 1.0,
    ]
}

/// Tileable 3D gradient (Perlin) noise. Returns roughly -0.7..0.7.
fn perlin3(x: f32, y: f32, z: f32, period: i64, seed: u64) -> f32 {
    let xi = x.floor() as i64;
    let yi = y.floor() as i64;
    let zi = z.floor() as i64;
    let fx = x - xi as f32;
    let fy = y - yi as f32;
    let fz = z - zi as f32;
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let uz = fz * fz * fz * (fz * (fz * 6.0 - 15.0) + 10.0);
    let mut acc = 0.0f32;
    for dz in 0..2i64 {
        for dy in 0..2i64 {
            for dx in 0..2i64 {
                let cx = (xi + dx).rem_euclid(period);
                let cy = (yi + dy).rem_euclid(period);
                let cz = (zi + dz).rem_euclid(period);
                let g = grad3(cx, cy, cz, seed);
                let v = g[0] * (fx - dx as f32) + g[1] * (fy - dy as f32) + g[2] * (fz - dz as f32);
                let wx = if dx == 0 { 1.0 - ux } else { ux };
                let wy = if dy == 0 { 1.0 - uy } else { uy };
                let wz = if dz == 0 { 1.0 - uz } else { uz };
                acc += v * wx * wy * wz;
            }
        }
    }
    acc
}

fn fbm_perlin3(x: f32, y: f32, z: f32, base_period: i64, octaves: u32, seed: u64) -> f32 {
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    let mut amp = 0.5f32;
    let mut freq = 1.0f32;
    let mut period = base_period;
    for o in 0..octaves {
        sum += amp * perlin3(x * freq, y * freq, z * freq, period, seed.wrapping_add(o as u64 * 131));
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
        period *= 2;
    }
    ((sum / norm) * 0.85 + 0.5).clamp(0.0, 1.0)
}

/// Tileable 3D cellular (Worley F1) noise, returns 0..1 distance to nearest feature point.
fn worley3(x: f32, y: f32, z: f32, period: i64, seed: u64) -> f32 {
    let xi = x.floor() as i64;
    let yi = y.floor() as i64;
    let zi = z.floor() as i64;
    let fx = x - xi as f32;
    let fy = y - yi as f32;
    let fz = z - zi as f32;
    let mut best = 1.0f32;
    for dz in -1..=1i64 {
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                let cx = (xi + dx).rem_euclid(period);
                let cy = (yi + dy).rem_euclid(period);
                let cz = (zi + dz).rem_euclid(period);
                let px = dx as f32 + hash3i(cx, cy, cz, seed) - fx;
                let py = dy as f32 + hash3i(cx, cy, cz, seed.wrapping_add(17)) - fy;
                let pz = dz as f32 + hash3i(cx, cy, cz, seed.wrapping_add(37)) - fz;
                let d = px * px + py * py + pz * pz;
                if d < best {
                    best = d;
                }
            }
        }
    }
    best.sqrt().min(1.0)
}

/// 96^3 tileable Perlin-Worley cloud noise volume (generated in parallel):
///   R = billowy cumulus base (multi-octave inverted Worley puffs blended with gradient fbm)
///   G = independent cellular erosion mask (period 16/32 Worley) that carves crisp edges
///   B = wispy gradient-noise interior detail (period 8 Perlin fbm)
fn make_cloud_noise_data() -> Vec<u8> {
    let n = CLOUD_NOISE_SIZE;
    let mut out = vec![0u8; n * n * n * 4];
    let threads = std::thread::available_parallelism().map(|p| p.get()).unwrap_or(4).clamp(1, 16);
    let rows_per_thread = n.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (ti, chunk) in out.chunks_mut(rows_per_thread * n * n * 4).enumerate() {
            let z0 = ti * rows_per_thread;
            scope.spawn(move || {
                for (zi, zslice) in chunk.chunks_mut(n * n * 4).enumerate() {
                    let z = z0 + zi;
                    let w = (z as f32 + 0.5) / n as f32;
                    for y in 0..n {
                        let v = (y as f32 + 0.5) / n as f32;
                        for x in 0..n {
                            let u = (x as f32 + 0.5) / n as f32;
                            let p = fbm_perlin3(u * 3.0, v * 3.0, w * 3.0, 3, 4, 0x1234_5678);
                            let w4 = 1.0 - worley3(u * 4.0, v * 4.0, w * 4.0, 4, 0xDEAD_BEEF);
                            let w8 = 1.0 - worley3(u * 8.0, v * 8.0, w * 8.0, 8, 0x0BAD_F00D);
                            let w16 = 1.0 - worley3(u * 16.0, v * 16.0, w * 16.0, 16, 0x1357_9BDF);
                            let wfbm = w4 * 0.52 + w8 * 0.30 + w16 * 0.18;
                            let shape = ((wfbm * 0.62 + p * 0.38 - 0.5) * 2.0 + 0.5).clamp(0.0, 1.0);
                            // Independent cellular erosion mask (different seeds/phase from the
                            // shape) so boundary detail never lines up with the base puffs.
                            let e16 = 1.0 - worley3(u * 16.0 + 0.11, v * 16.0 + 0.29, w * 16.0 + 0.07, 16, 0xFEDC_BA98);
                            let e32 = 1.0 - worley3(u * 32.0 + 0.23, v * 32.0 + 0.41, w * 32.0 + 0.13, 32, 0x0F1E_2D3C);
                            let erode = (((e16 * 0.55 + e32 * 0.45) - 0.22) * 1.55).clamp(0.0, 1.0);
                            let wisp = fbm_perlin3(u * 8.0, v * 8.0, w * 8.0, 8, 2, 0x55AA_33CC);
                            let i = (y * n + x) * 4;
                            zslice[i] = (shape * 255.0) as u8;
                            zslice[i + 1] = (erode * 255.0) as u8;
                            zslice[i + 2] = (wisp * 255.0) as u8;
                            zslice[i + 3] = 255;
                        }
                    }
                }
            });
        }
    });
    out
}

/// Vanilla `textures/environment/clouds.png` is a 256x256 mask of the cloud layer: every pixel
/// is one 12x12-block cloud cell (alpha > 0 = cloud). Load it as an R8 occupancy grid for the
/// fast cloud DDA pass; fall back to a tileable procedural mask if the asset is unavailable.
fn make_cloud_cells_data(assets: &Assets) -> Vec<u8> {
    let n = CLOUD_CELL_GRID;
    let mut out = vec![0u8; n * n];
    if let Some((w, h, rgba)) = assets.jar_png("textures/environment/clouds.png") {
        if w as usize == n && h as usize == n && rgba.len() == n * n * 4 {
            for i in 0..n * n {
                out[i] = if rgba[i * 4 + 3] >= 128 { 255 } else { 0 };
            }
            return out;
        }
    }
    for z in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = z as f32 / n as f32;
            let f = fbm_perlin3(u * 8.0, v * 8.0, 0.37, 8, 4, 0xC10D_5EED);
            out[z * n + x] = if f > 0.56 { 255 } else { 0 };
        }
    }
    out
}
fn append_player_mesh(verts: &mut Vec<PlayerVertex>, idx: &mut Vec<u32>, draws: &mut Vec<(u32, u32, u128, bool)>, m: &PlayerMesh, skin: u128, slim: bool) {
    if m.indices.is_empty() {
        return;
    }
    let base_v = verts.len() as u32;
    let first_i = idx.len() as u32;
    verts.extend_from_slice(&m.vertices);
    idx.extend(m.indices.iter().map(|i| i + base_v));
    draws.push((first_i, m.indices.len() as u32, skin, slim));
}

fn append_layered(verts: &mut Vec<PlayerVertex>, idx: &mut Vec<u32>, draws: &mut Vec<(u32, u32, u128, bool)>, mesh: LayeredMesh, base_skin: u128, slim: bool) {
    append_player_mesh(verts, idx, draws, &mesh.base, base_skin, slim);
    for (skin, m) in &mesh.armor {
        append_player_mesh(verts, idx, draws, m, *skin, false);
    }
}

/// Every pipeline that renders into the offscreen scene texture. Their colour target format
/// follows the scene target (LDR sRGB by default, HDR when Advanced Lighting is on), so the set
/// is rebuilt when that format toggles.
struct ScenePipelines {
    sky: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    cutout: wgpu::RenderPipeline,
    water: wgpu::RenderPipeline,
    player: wgpu::RenderPipeline,
    text: wgpu::RenderPipeline,
}

#[allow(clippy::too_many_arguments)]
fn build_scene_pipelines(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    scene_shader: &wgpu::ShaderModule,
    scene_pl: &wgpu::PipelineLayout,
    player_pl: &wgpu::PipelineLayout,
    text_shader: &wgpu::ShaderModule,
    text_pl: &wgpu::PipelineLayout,
) -> ScenePipelines {
    let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Unorm8x4];
    let vbuf_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attrs,
    };
    let vbuf_opt = Some(vbuf_layout);
    let make_pipeline = |label: &'static str, vs: &'static str, fs: &'static str, blend: Option<wgpu::BlendState>, cull: Option<wgpu::Face>, topology: wgpu::PrimitiveTopology, depth: Option<wgpu::DepthStencilState>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(scene_pl),
            vertex: wgpu::VertexState {
                module: scene_shader,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers: if topology == wgpu::PrimitiveTopology::TriangleList && label != "sky" {
                    std::slice::from_ref(&vbuf_opt)
                } else {
                    &[]
                },
            },
            primitive: wgpu::PrimitiveState {
                topology,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: cull,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: depth,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: scene_shader,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let sky = make_pipeline(
        "sky",
        "vs_sky",
        "fs_sky",
        None,
        None,
        wgpu::PrimitiveTopology::TriangleList,
        Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
    );
    let depth_opaque = wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::Less),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let opaque = make_pipeline(
        "opaque",
        "vs_block",
        "fs_block_opaque",
        None,
        Some(wgpu::Face::Back),
        wgpu::PrimitiveTopology::TriangleList,
        Some(depth_opaque.clone()),
    );
    let cutout = make_pipeline(
        "cutout",
        "vs_block",
        "fs_block_cutout",
        None,
        None,
        wgpu::PrimitiveTopology::TriangleList,
        Some(depth_opaque),
    );
    let water = make_pipeline(
        "water",
        "vs_block",
        "fs_water",
        Some(wgpu::BlendState::ALPHA_BLENDING),
        None,
        wgpu::PrimitiveTopology::TriangleList,
        Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
    );
    let pattrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Unorm8x4];
    let player_vlayout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<PlayerVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &pattrs,
    };
    let player = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("player"),
        layout: Some(player_pl),
        vertex: wgpu::VertexState {
            module: scene_shader,
            entry_point: Some("vs_player"),
            compilation_options: Default::default(),
            buffers: &[Some(player_vlayout)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: scene_shader,
            entry_point: Some("fs_player"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let tattrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4];
    let text_vlayout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<TextVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &tattrs,
    };
    let text = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("rustcraft_text_pipeline"),
        layout: Some(text_pl),
        vertex: wgpu::VertexState {
            module: text_shader,
            entry_point: Some("vs_text"),
            compilation_options: Default::default(),
            buffers: &[Some(text_vlayout)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState { constant: -2, slope_scale: -1.0, clamp: 0.0 },
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: text_shader,
            entry_point: Some("fs_text"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    ScenePipelines { sky, opaque, cutout, water, player, text }
}

impl SceneRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat, assets: &Assets, integrated_gpu: bool) -> Self {
        let (atlas_tex, atlas_view) = create_atlas(device, queue, assets);
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rustcraft_globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Dynamic item-sprite atlas: 32x32 tiles of 32 px (1024 slots). Tiles are generated on
        // demand and written into sub-rectangles of this texture.
        let item_atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustcraft_item_atlas"),
            size: wgpu::Extent3d { width: ITEM_ATLAS_SIZE, height: ITEM_ATLAS_SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let item_atlas_view = item_atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let cloud_noise_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cloud_noise_sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        // 1x1x1 dummy so the scene bind group is valid until the real 3D noise is generated.
        let dummy_noise = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustcraft_cloud_noise_dummy"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &dummy_noise,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[128u8, 128, 128, 255],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let cloud_noise_view = dummy_noise.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });
        // Sun shadow map (depth-only; unused unless Advanced Lighting is on). Integrated GPUs
        // get a 1024x1024 map instead of 2048x2048 to cut shadow-pass + PCF-filter bandwidth.
        let shadow_size = if integrated_gpu { SHADOW_SIZE_INTEGRATED } else { SHADOW_SIZE };
        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustcraft_shadow_map"),
            size: wgpu::Extent3d { width: shadow_size, height: shadow_size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rustcraft_shadow_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let cloud_cells_data = make_cloud_cells_data(assets);
        let cloud_cells_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustcraft_cloud_cells"),
            size: wgpu::Extent3d { width: CLOUD_CELL_GRID as u32, height: CLOUD_CELL_GRID as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &cloud_cells_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &cloud_cells_data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(CLOUD_CELL_GRID as u32), rows_per_image: Some(CLOUD_CELL_GRID as u32) },
            wgpu::Extent3d { width: CLOUD_CELL_GRID as u32, height: CLOUD_CELL_GRID as u32, depth_or_array_layers: 1 },
        );
        let cloud_cells_view = cloud_cells_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_bind_group = make_scene_bind_group(
            device,
            &scene_layout,
            &globals_buf,
            &atlas_view,
            &atlas_sampler,
            &item_atlas_view,
            &cloud_noise_view,
            &cloud_noise_sampler,
            &cloud_cells_view,
            &shadow_view,
            &shadow_sampler,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rustcraft_scene_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let scene_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene_pl"),
            bind_group_layouts: &[Some(&scene_layout)],
            immediate_size: 0,
        });
        // Vertex layout shared by the block/scene pipelines and the shadow pass.
        let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Unorm8x4];
        let vbuf_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attrs,
        };

        // ----- Remote players: skinned box models -----
        let player_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("player_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let player_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("player_pl"),
            bind_group_layouts: &[Some(&scene_layout), Some(&player_layout)],
            immediate_size: 0,
        });
        let skin_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("skin_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let make_default_skin = |path: &str| -> (wgpu::Texture, wgpu::BindGroup) {
            let rgba = assets
                .jar_png(path)
                .map(|(w, h, data)| normalize_skin(w, h, &data))
                .unwrap_or_else(|| vec![200u8; 64 * 64 * 4]);
            let tex = create_skin_texture(device, queue, 64, 64, &rgba);
            let bg = make_skin_bind_group(device, &player_layout, &skin_sampler, &tex);
            (tex, bg)
        };
        let wide_skin = make_default_skin("textures/entity/player/wide/steve.png");
        let slim_skin = make_default_skin("textures/entity/player/slim/alex.png");

        // Blit pipeline (draws into egui's surface pass, no depth).
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rustcraft_blit_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
        });
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let blit_params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rustcraft_blit_params"),
            contents: bytemuck::bytes_of(&BlitParams { flags: [0.0, 1.0, 0.0, 0.22] }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        // ----- Post-processing (bloom extract + separable blur) resources -----
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rustcraft_post_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let post_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post_pl"),
            bind_group_layouts: &[Some(&post_layout)],
            immediate_size: 0,
        });
        let make_post_pipeline = |label: &'static str, fs_entry: &'static str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&post_pl),
                vertex: wgpu::VertexState {
                    module: &post_shader,
                    entry_point: Some("vs_post"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &post_shader,
                    entry_point: Some(fs_entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        // Bloom passes only run with Advanced Lighting, i.e. on the HDR target.
                        format: HDR_SCENE_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let bloom_extract_pipeline = make_post_pipeline("bloom_extract", "fs_bloom_extract");
        let bloom_blur_pipeline = make_post_pipeline("bloom_blur", "fs_bloom_blur");
        let bloom_extract_params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rustcraft_bloom_extract_params"),
            contents: bytemuck::bytes_of(&PostParams { params: [1.12, 0.50, 0.0, 0.0] }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("blit_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let blit_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blit_pl"),
            bind_group_layouts: &[Some(&blit_layout)],
            immediate_size: 0,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("blit_pipeline"),
            layout: Some(&blit_pl),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // ----- Shadow map pass pipeline (depth-only, alpha-tested cutout) -----
        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shadow_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rustcraft_shadow_globals"),
            size: std::mem::size_of::<ShadowGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow_bg"),
            layout: &shadow_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: shadow_uniform_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&atlas_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&atlas_sampler) },
            ],
        });
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rustcraft_shadow_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shadow.wgsl").into()),
        });
        let shadow_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow_pl"),
            bind_group_layouts: &[Some(&shadow_layout)],
            immediate_size: 0,
        });
        let shadow_vbuf = vbuf_layout.clone();
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rustcraft_shadow_pipeline"),
            layout: Some(&shadow_pl),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &[Some(shadow_vbuf)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 },
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_shadow"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        // ----- In-world sign text (vanilla ascii font sheet) -----
        let (fw, fh, font_rgba) = assets
            .jar_png("textures/font/ascii.png")
            .unwrap_or_else(|| (128, 128, vec![0u8; 128 * 128 * 4]));
        if font_rgba.len() != (fw * fh * 4) as usize {
            log::warn!("ascii font texture has unexpected size {fw}x{fh}");
        }
        let text_font_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustcraft_font_ascii"),
            size: wgpu::Extent3d { width: fw.max(1), height: fh.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        if font_rgba.len() == (fw * fh * 4) as usize && fw > 0 && fh > 0 {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &text_font_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &font_rgba,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(fw * 4), rows_per_image: Some(fh) },
                wgpu::Extent3d { width: fw, height: fh, depth_or_array_layers: 1 },
            );
        }
        let text_font_view = text_font_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let text_font_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rustcraft_font_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let mut font_adv = [4u8; 128];
        {
            let cw = (fw / 16) as usize;
            let ch = (fh / 16) as usize;
            if cw > 0 && ch > 0 && font_rgba.len() >= fw as usize * fh as usize * 4 {
                for code in 0x21..=0x7Eu32 {
                    let col = (code % 16) as usize;
                    let row = (code / 16) as usize;
                    let mut rightmost = 0usize;
                    for px in 0..cw.min(8) {
                        for py in 0..ch.min(8) {
                            let x = col * cw + px;
                            let y = row * ch + py;
                            let alpha = font_rgba[(y * fw as usize + x) * 4 + 3];
                            if alpha > 16 {
                                rightmost = px + 1;
                            }
                        }
                    }
                    font_adv[code as usize] = if rightmost == 0 { 4 } else { (rightmost + 1).min(9) as u8 };
                }
                font_adv[32] = 4;
            }
        }
        let text_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("text_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let text_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("text_bg"),
            layout: &text_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&text_font_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&text_font_sampler) },
            ],
        });
        let text_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rustcraft_text_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("text.wgsl").into()),
        });
        let text_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("text_pl"),
            bind_group_layouts: &[Some(&text_layout)],
            immediate_size: 0,
        });
        let initial_scene_format = LDR_SCENE_FORMAT;
        let pipelines = build_scene_pipelines(device, initial_scene_format, &shader, &scene_pipeline_layout, &player_pl, &text_shader, &text_pl);
        Self {
            target_format,
            globals_buf,
            scene_layout,
            scene_bind_group,
            atlas_tex,
            atlas_view,
            item_atlas_view,
            atlas_sampler,
            sky_pipeline: pipelines.sky,
            opaque_pipeline: pipelines.opaque,
            cutout_pipeline: pipelines.cutout,
            water_pipeline: pipelines.water,
            scene_format: initial_scene_format,
            scene_shader: shader,
            scene_pl: scene_pipeline_layout,
            player_layout,
            player_pl,
            player_pipeline: pipelines.player,
            integrated_gpu,
            shadow_size,
            default_skins: [wide_skin, slim_skin],
            skins: HashMap::new(),
            skin_sampler,
            player_mesh: DynamicMesh::new(),
            player_draws: Vec::new(),
            mob_mesh: DynamicMesh::new(),
            mob_draws: Vec::new(),
            hand_mesh: DynamicMesh::new(),
            hand_block_opaque: DynamicMesh::new(),
            hand_block_cutout: DynamicMesh::new(),
            item_atlas,
            world_items_opaque: DynamicMesh::new(),
            world_items_cutout: DynamicMesh::new(),
            blit_layout,
            blit_pipeline,
            blit_sampler,
            blit_params_buf,
            bloom_extract_params,
            post_layout,
            bloom_extract_pipeline,
            bloom_blur_pipeline,
            cloud_noise_sampler,
            cloud_noise_view,
            cloud_noise_tex: None,
            cloud_noise_ready: false,
            _cloud_cells_tex: cloud_cells_tex,
            cloud_cells_view,
            shadow_view,
            _shadow_tex: shadow_tex,
            shadow_sampler,
            shadow_layout,
            shadow_uniform_buf,
            shadow_bind_group,
            shadow_pipeline,
            text_layout,
            text_shader,
            text_pl,
            text_pipeline: pipelines.text,
            text_bind_group,
            _text_font_tex: text_font_tex,
            font_adv,
            text_vbuf: None,
            text_vcap: 0,
            text_vcount: 0,
            chunks: HashMap::new(),
            target: None,
            gpu_mesh_bytes: 0,
            visible_scratch: Vec::new(),
            water_scratch: Vec::new(),
            casters_scratch: Vec::new(),
            text_scratch: Vec::new(),
            feedback: RenderFeedback::default(),
        }
    }

    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// Switches the offscreen scene target between the default LDR sRGB format and the HDR
    /// format used by Advanced Lighting: rebuilds the format-dependent scene pipelines and
    /// drops the cached render targets so the next frame recreates them in the new format.
    fn set_scene_format(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        if self.scene_format == format {
            return;
        }
        let pl = build_scene_pipelines(device, format, &self.scene_shader, &self.scene_pl, &self.player_pl, &self.text_shader, &self.text_pl);
        self.sky_pipeline = pl.sky;
        self.opaque_pipeline = pl.opaque;
        self.cutout_pipeline = pl.cutout;
        self.water_pipeline = pl.water;
        self.player_pipeline = pl.player;
        self.text_pipeline = pl.text;
        self.scene_format = format;
        self.target = None;
    }

    /// Generates and uploads the precomputed 3D cloud noise volume and rebinds it into the
    /// scene bind group. Only runs once, the first time Realistic Clouds is enabled.
    fn init_cloud_noise(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let n = CLOUD_NOISE_SIZE as u32;
        let t0 = std::time::Instant::now();
        let data = make_cloud_noise_data();
        log::debug!("cloud noise volume {}^3 generated in {:.0} ms", n, t0.elapsed().as_secs_f32() * 1000.0);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustcraft_cloud_noise"),
            size: wgpu::Extent3d { width: n, height: n, depth_or_array_layers: n },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: Some(n) },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: n },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });
        self.cloud_noise_view = view;
        self.cloud_noise_tex = Some(tex);
        self.cloud_noise_ready = true;
        self.scene_bind_group = make_scene_bind_group(
            device,
            &self.scene_layout,
            &self.globals_buf,
            &self.atlas_view,
            &self.atlas_sampler,
            &self.item_atlas_view,
            &self.cloud_noise_view,
            &self.cloud_noise_sampler,
            &self.cloud_cells_view,
            &self.shadow_view,
            &self.shadow_sampler,
        );
    }

    fn install_skin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, up: SkinUpload) {
        let (w, h, rgba) = if up.native && up.rgba.len() == (up.width * up.height * 4) as usize {
            (up.width, up.height, up.rgba)
        } else {
            (64, 64, normalize_skin(up.width, up.height, &up.rgba))
        };
        let tex = create_skin_texture(device, queue, w, h, &rgba);
        let bg = make_skin_bind_group(device, &self.player_layout, &self.skin_sampler, &tex);
        self.skins.insert(up.id, (tex, bg));
    }

    fn ensure_target(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if let Some(t) = &self.target {
            if t.width == w && t.height == h {
                return;
            }
        }
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene_color"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.scene_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene_depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        // Quarter-resolution HDR bloom buffers.
        let bw = (w / 4).max(8);
        let bh = (h / 4).max(8);
        let make_bloom_tex = |label: &'static str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: bw, height: bh, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_SCENE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let bloom_a = make_bloom_tex("rustcraft_bloom_a");
        let bloom_b = make_bloom_tex("rustcraft_bloom_b");
        let bloom_a_view = bloom_a.create_view(&wgpu::TextureViewDescriptor::default());
        let bloom_b_view = bloom_b.create_view(&wgpu::TextureViewDescriptor::default());
        let blur_h_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rustcraft_bloom_h"),
            contents: bytemuck::bytes_of(&PostParams { params: [1.0 / bw as f32, 0.0, 0.0, 0.0] }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let blur_v_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rustcraft_bloom_v"),
            contents: bytemuck::bytes_of(&PostParams { params: [0.0, 1.0 / bh as f32, 0.0, 0.0] }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let make_post_bg = |tex: &wgpu::TextureView, buf: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("post_bg"),
                layout: &self.post_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(tex) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.blit_sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: buf.as_entire_binding() },
                ],
            })
        };
        let bloom_extract_bg = make_post_bg(&color_view, &self.bloom_extract_params);
        let bloom_blur_h_bg = make_post_bg(&bloom_a_view, &blur_h_buf);
        let bloom_blur_v_bg = make_post_bg(&bloom_b_view, &blur_v_buf);
        let blit_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit_bg"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&color_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.blit_sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: self.blit_params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&bloom_a_view) },
            ],
        });
        self.target = Some(SceneTarget {
            width: w,
            height: h,
            color_view,
            depth_view,
            blit_bind_group,
            bloom_a_view,
            bloom_b_view,
            bloom_extract_bg,
            bloom_blur_h_bg,
            bloom_blur_v_bg,
            _bloom_a: bloom_a,
            _bloom_b: bloom_b,
            _blur_h_buf: blur_h_buf,
            _blur_v_buf: blur_v_buf,
        });
    }

    pub fn prepare_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, bridge: &Arc<Mutex<RenderBridge>>, sd: &ScreenDescriptor) {
        let start = Instant::now();
        let (frame, settings, scale, ops, players, mobs, uploads, hand, hand_block, world_items, item_tiles, atlas_reload, bridge_w, bridge_h, signs) = {
            let mut b = bridge.lock().unwrap();
            let frame = b.frame;
            let settings = b.settings;
            let scale = b.render_scale.clamp(0.25, 1.0);
            let ops = std::mem::take(&mut b.mesh_ops);
            // The game thread rebuilds all of these every frame in `Game::update_bridge`
            // (and clears them on the menu), so move them out instead of deep-cloning.
            let players = std::mem::take(&mut b.players);
            let mobs = std::mem::take(&mut b.mobs);
            let uploads = std::mem::take(&mut b.skin_uploads);
            let hand = b.hand.take();
            let hand_block = b.hand_block.take();
            let world_items = b.world_items.take();
            let item_tiles = std::mem::take(&mut b.item_tile_uploads);
            let atlas_reload = b.atlas_reload.take();
            let bw = b.screen_dimensions[0];
            let bh = b.screen_dimensions[1];
            let signs = std::mem::take(&mut b.signs);
            (frame, settings, scale, ops, players, mobs, uploads, hand, hand_block, world_items, item_tiles, atlas_reload, bw, bh, signs)
        };
        let _ = (bridge_w, bridge_h);
        // Default path renders into the 8-bit sRGB target (half the colour bandwidth); Advanced
        // Lighting needs the HDR target for bloom + tonemapping, so swap pipelines + target when
        // the setting toggles.
        let want_scene_format = if settings.advanced_lighting { HDR_SCENE_FORMAT } else { LDR_SCENE_FORMAT };
        self.set_scene_format(device, want_scene_format);
        if settings.hd_clouds && !self.cloud_noise_ready {
            self.init_cloud_noise(device, queue);
        }
        // Hot-swap the block atlas (e.g. after applying a server resource pack): upload the new
        // tiles with fresh mipmaps and rebuild the scene bind group against the new texture.
        if let Some(rgba) = atlas_reload {
            let size = crate::world::assets::ATLAS_SIZE;
            if rgba.len() == (size * size * 4) as usize {
                let (tex, view) = create_atlas_rgba(device, queue, size, &rgba);
                self.scene_bind_group = make_scene_bind_group(
                    device,
                    &self.scene_layout,
                    &self.globals_buf,
                    &view,
                    &self.atlas_sampler,
                    &self.item_atlas_view,
                    &self.cloud_noise_view,
                    &self.cloud_noise_sampler,
                    &self.cloud_cells_view,
                    &self.shadow_view,
                    &self.shadow_sampler,
                );
                self.shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shadow_bg"),
                    layout: &self.shadow_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.shadow_uniform_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.atlas_sampler) },
                    ],
                });
                self.atlas_tex = tex;
                self.atlas_view = view;
            }
        }
        // Upload any skins fetched on background threads.
        for up in uploads {
            self.install_skin(device, queue, up);
        }
        // Write newly generated 32x32 item sprites into the dynamic item atlas.
        for tile in item_tiles {
            if tile.rgba.len() != (ITEM_TILE_SIZE * ITEM_TILE_SIZE * 4) as usize {
                continue;
            }
            let col = tile.slot % (ITEM_ATLAS_SIZE / ITEM_TILE_SIZE);
            let row = tile.slot / (ITEM_ATLAS_SIZE / ITEM_TILE_SIZE);
            let x = col * ITEM_TILE_SIZE;
            let y = row * ITEM_TILE_SIZE;
            if x + ITEM_TILE_SIZE > ITEM_ATLAS_SIZE || y + ITEM_TILE_SIZE > ITEM_ATLAS_SIZE {
                continue;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.item_atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &tile.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ITEM_TILE_SIZE * 4),
                    rows_per_image: Some(ITEM_TILE_SIZE),
                },
                wgpu::Extent3d { width: ITEM_TILE_SIZE, height: ITEM_TILE_SIZE, depth_or_array_layers: 1 },
            );
        }
        // Apply mesh ops
        for op in ops {
            match op {
                GpuMeshOp::Upsert { pos, mesh } => {
                    let gpu = GpuChunk::from_mesh(device, &mesh, pos);
                    if let Some(old) = self.chunks.insert(pos, gpu) {
                        self.gpu_mesh_bytes = self.gpu_mesh_bytes.saturating_sub(old.bytes);
                    }
                    if let Some(new) = self.chunks.get(&pos) {
                        self.gpu_mesh_bytes += new.bytes;
                    }
                }
                GpuMeshOp::Remove(pos) => {
                    if let Some(old) = self.chunks.remove(&pos) {
                        self.gpu_mesh_bytes = self.gpu_mesh_bytes.saturating_sub(old.bytes);
                    }
                }
                GpuMeshOp::Clear => {
                    self.chunks.clear();
                    self.gpu_mesh_bytes = 0;
                }
            }
        }
        let screen_w = sd.size_in_pixels[0].max(1);
        let screen_h = sd.size_in_pixels[1].max(1);
        let tw = ((screen_w as f32 * scale).round() as u32).max(16).min(8192);
        let th = ((screen_h as f32 * scale).round() as u32).max(16).min(8192);
        self.ensure_target(device, tw, th);

        // Upload uniforms
        let env = frame.env;
        let underwater = if frame.underwater { 1.0 } else { 0.0 };
        // Sun shadow matrix (orthographic light camera centred on the view position). Only
        // built and rendered when Advanced Lighting is enabled and the sun is above the horizon.
        let sun_v = v3(env.sun_dir[0], env.sun_dir[1], env.sun_dir[2]).normalized();
        let shadow_enabled = settings.advanced_lighting && sun_v.y > 0.03;
        let mut light_vp = Mat4::identity();
        if shadow_enabled {
            let focus = v3(frame.cam_pos[0], frame.cam_pos[1], frame.cam_pos[2]);
            let up = if sun_v.y.abs() > 0.98 { v3(1.0, 0.0, 0.0) } else { v3(0.0, 1.0, 0.0) };
            let eye = focus + sun_v * 170.0;
            let lview = Mat4::look_at(eye, focus, up);
            let half = 96.0f32;
            let lproj = Mat4::ortho(-half, half, -half, half, 8.0, 360.0);
            light_vp = lproj.mul(lview);
        }
        queue.write_buffer(&self.shadow_uniform_buf, 0, bytemuck::bytes_of(&ShadowGlobals { view_proj: light_vp.to_cols_array() }));
        let globals = Globals {
            view_proj: frame.view_proj,
            cam_pos: [frame.cam_pos[0], frame.cam_pos[1], frame.cam_pos[2], frame.time],
            cam_fwd: [frame.cam_fwd[0], frame.cam_fwd[1], frame.cam_fwd[2], frame.tan_half_fov],
            cam_right: [frame.cam_right[0], frame.cam_right[1], frame.cam_right[2], frame.aspect],
            cam_up: [frame.cam_up[0], frame.cam_up[1], frame.cam_up[2], 0.0],
            sun_dir: [env.sun_dir[0], env.sun_dir[1], env.sun_dir[2], env.daylight],
            sky_zenith: [env.zenith[0], env.zenith[1], env.zenith[2], env.cloud_cover],
            sky_horizon: [env.horizon[0], env.horizon[1], env.horizon[2], env.star_visibility],
            sun_color: [env.sun_color[0], env.sun_color[1], env.sun_color[2], 0.0],
            ambient: [env.ambient[0], env.ambient[1], env.ambient[2], 0.0],
            fog_color: [env.fog_color[0], env.fog_color[1], env.fog_color[2], underwater],
            fog_params: [frame.fog_start, frame.fog_end, if settings.fog { 1.0 } else { 0.0 }, 0.0],
            sky_params: [
                if settings.clouds { 1.0 } else { 0.0 },
                if settings.hd_clouds { 1.0 } else { 0.0 },
                if settings.advanced_lighting { 1.0 } else { 0.0 },
                if settings.water_effects { 1.0 } else { 0.0 },
            ],
            light_vp: light_vp.to_cols_array(),
            shadow_params: [
                if shadow_enabled { 1.0 } else { 0.0 },
                1.0 / self.shadow_size as f32,
                0.0014,
                if self.integrated_gpu { 1.0 } else { 0.0 },
            ],
        };
        queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));
        let blit_params = BlitParams {
            flags: [
                if settings.advanced_lighting { 1.0 } else { 0.0 },
                1.0,
                0.30,
                0.22,
            ],
        };
        queue.write_buffer(&self.blit_params_buf, 0, bytemuck::bytes_of(&blit_params));

        // Visibility
        let vp = Mat4 { cols: frame.view_proj };
        let planes = frustum_planes(&vp);
        let cam = v3(frame.cam_pos[0], frame.cam_pos[1], frame.cam_pos[2]);
        let max_dist = (frame.fog_end + 24.0).max(64.0);
        // Reuse the visibility scratch buffer allocated on an earlier frame.
        let mut visible = std::mem::take(&mut self.visible_scratch);
        visible.clear();
        if visible.capacity() < self.chunks.len() {
            visible.reserve(self.chunks.len() - visible.capacity());
        }
        let mut culled = 0usize;
        for (pos, c) in &self.chunks {
            let d = (v3(c.center[0], c.center[1], c.center[2]) - cam).length();
            if d > max_dist {
                culled += 1;
                continue;
            }
            if !aabb_in_frustum(&planes, v3(c.min[0], c.min[1], c.min[2]), v3(c.max[0], c.max[1], c.max[2])) {
                culled += 1;
                continue;
            }
            visible.push((d, *pos, c.center, 0));
        }
        // near chunks first for opaque; water sorted back-to-front separately
        visible.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut water_order = std::mem::take(&mut self.water_scratch);
        water_order.clear();
        for (d, p, _, _) in &visible {
            if self.chunks.get(p).map(|c| c.water.is_some()).unwrap_or(false) {
                water_order.push((*d, *p));
            }
        }
        water_order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

        // ----- Player geometry (rebuilt each frame; tiny compared to terrain) -----
        let mut pverts: Vec<PlayerVertex> = Vec::new();
        let mut pidx: Vec<u32> = Vec::new();
        let mut pdraws: Vec<(u32, u32, u128, bool)> = Vec::new();
        for p in &players {
            // The local player is only sent by the game in third-person mode; skip the frustum
            // test for it so the camera-facing body is never culled by its own bounding box.
            let d = (v3(p.pos[0], p.pos[1], p.pos[2]) - cam).length();
            if d > max_dist + 8.0 {
                continue;
            }
            if !p.is_self {
                let pmin = v3(p.pos[0] - 0.6, p.pos[1] - 0.1, p.pos[2] - 0.6);
                let pmax = v3(p.pos[0] + 0.6, p.pos[1] + 2.1, p.pos[2] + 0.6);
                if !aabb_in_frustum(&planes, pmin, pmax) {
                    continue;
                }
            }
            let mesh = build_player_mesh(p);
            append_layered(&mut pverts, &mut pidx, &mut pdraws, mesh, p.skin_id, p.slim);
        }
        if pdraws.is_empty() {
            self.player_mesh.clear();
            self.player_draws.clear();
        } else {
            self.player_mesh.upload(device, queue, "player", &pverts, &pidx);
            self.player_draws = pdraws;
        }
        let players_visible = self.player_draws.len();

        // ----- Mobs (box models: humanoids, quadrupeds, spiders, slimes, ...) -----
        let mut mverts: Vec<PlayerVertex> = Vec::new();
        let mut midx: Vec<u32> = Vec::new();
        let mut mdraws: Vec<(u32, u32, u128, bool)> = Vec::new();
        for mob in &mobs {
            let d = (v3(mob.pos[0], mob.pos[1], mob.pos[2]) - cam).length();
            if d > max_dist + 8.0 {
                continue;
            }
            let pmin = v3(mob.pos[0] - 1.2, mob.pos[1] - 0.1, mob.pos[2] - 1.2);
            let pmax = v3(mob.pos[0] + 1.2, mob.pos[1] + 3.0, mob.pos[2] + 1.2);
            if !aabb_in_frustum(&planes, pmin, pmax) {
                continue;
            }
            let mesh = build_mob_mesh(mob);
            append_layered(&mut mverts, &mut midx, &mut mdraws, mesh, mob.skin_id, false);
            if mob.skin_id2 != 0 {
                let overlay = build_mob_overlay_mesh(mob);
                append_player_mesh(&mut mverts, &mut midx, &mut mdraws, &overlay, mob.skin_id2, false);
            }
        }
        if mdraws.is_empty() {
            self.mob_mesh.clear();
            self.mob_draws.clear();
        } else {
            self.mob_mesh.upload(device, queue, "mob", &mverts, &midx);
            self.mob_draws = mdraws;
        }

        // ----- First-person hand: arm + held block, rebuilt each frame in camera space -----
        self.hand_mesh.clear();
        if let Some(h) = &hand {
            let mesh = build_hand_mesh(h, frame.cam_pos, frame.cam_right, frame.cam_up, frame.cam_fwd);
            if !mesh.indices.is_empty() {
                self.hand_mesh.upload(device, queue, "hand", &mesh.vertices, &mesh.indices);
            }
        }
        self.hand_block_opaque.upload_mesh_data(device, queue, "hand_block_opaque", hand_block.as_ref().map(|b| &b.opaque));
        self.hand_block_cutout.upload_mesh_data(device, queue, "hand_block_cutout", hand_block.as_ref().map(|b| &b.cutout));
        self.world_items_opaque.upload_mesh_data(device, queue, "world_items_opaque", world_items.as_ref().map(|b| &b.opaque));
        self.world_items_cutout.upload_mesh_data(device, queue, "world_items_cutout", world_items.as_ref().map(|b| &b.cutout));

        if shadow_enabled {
            let mut casters = std::mem::take(&mut self.casters_scratch);
            casters.clear();
            for (pos, c) in &self.chunks {
                let d = (v3(c.center[0], c.center[1], c.center[2]) - cam).length();
                if d < 132.0 {
                    casters.push(*pos);
                }
            }
            let depth_att = wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rustcraft_shadow_pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(depth_att),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shadow_pipeline);
            pass.set_bind_group(0, Some(&self.shadow_bind_group), &[]);
            for &pos in &casters {
                let Some(c) = self.chunks.get(&pos) else { continue };
                if let Some(m) = &c.opaque {
                    pass.set_vertex_buffer(0, m.vertices.slice(..));
                    pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, 0..1);
                }
                if let Some(m) = &c.cutout {
                    pass.set_vertex_buffer(0, m.vertices.slice(..));
                    pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, 0..1);
                }
            }
            drop(pass);
            self.casters_scratch = casters;
        }

        // In-world sign text vertex upload (scratch Vec reused across frames).
        {
            let mut tv = std::mem::take(&mut self.text_scratch);
            build_sign_text_vertices(&signs, &self.font_adv, &mut tv);
            self.text_vcount = tv.len() as u32;
            if !tv.is_empty() {
                if self.text_vbuf.is_none() || self.text_vcap < tv.len() {
                    let cap = tv.len().next_power_of_two().max(4096);
                    let buf = device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("rustcraft_text_vbuf"),
                        size: (cap * std::mem::size_of::<TextVertex>()) as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    self.text_vbuf = Some(buf);
                    self.text_vcap = cap;
                }
                if let Some(vb) = &self.text_vbuf {
                    queue.write_buffer(vb, 0, bytemuck::cast_slice(&tv));
                }
            }
            self.text_scratch = tv;
        }
        let target = self.target.as_ref().unwrap();
        let clear = if settings.show_sky && underwater < 0.5 {
            wgpu::Color { r: env.horizon[0] as f64, g: env.horizon[1] as f64, b: env.horizon[2] as f64, a: 1.0 }
        } else if underwater > 0.5 {
            wgpu::Color { r: (env.fog_color[0] * 0.35) as f64, g: (env.fog_color[1] * 0.6) as f64, b: env.fog_color[2] as f64, a: 1.0 }
        } else {
            wgpu::Color::BLACK
        };
        let mut draw_calls = 0usize;
        let mut triangles = 0usize;
        let mut opaque_tris = 0usize;
        let mut cutout_tris = 0usize;
        let mut water_tris = 0usize;
        let mut player_tris = 0usize;
        {
            let color_attachments = [Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store },
                depth_slice: None,
            })];
            let depth_att = wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rustcraft_scene_pass"),
                color_attachments: &color_attachments,
                depth_stencil_attachment: Some(depth_att),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if settings.show_sky && underwater < 0.5 {
                pass.set_pipeline(&self.sky_pipeline);
                pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                pass.draw(0..3, 0..1);
                draw_calls += 1;
            }
            // Opaque
            pass.set_pipeline(&self.opaque_pipeline);
            pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
            for (_, pos, _, _) in &visible {
                if let Some(c) = self.chunks.get(pos) {
                    if let Some(m) = &c.opaque {
                        pass.set_vertex_buffer(0, m.vertices.slice(..));
                        pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.index_count, 0, 0..1);
                        draw_calls += 1;
                        opaque_tris += m.tris;
                    }
                }
            }
            // Cutout (double sided)
            pass.set_pipeline(&self.cutout_pipeline);
            for (_, pos, _, _) in &visible {
                if let Some(c) = self.chunks.get(pos) {
                    if let Some(m) = &c.cutout {
                        pass.set_vertex_buffer(0, m.vertices.slice(..));
                        pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.index_count, 0, 0..1);
                        draw_calls += 1;
                        cutout_tris += m.tris;
                    }
                }
            }
            // Dropped item entities: block cubes (opaque) and item sprites (cutout).
            if !self.world_items_opaque.is_empty() {
                let m = &self.world_items_opaque;
                if let (Some(vb), Some(ib)) = (&m.vertices, &m.indices) {
                    pass.set_pipeline(&self.opaque_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, 0..1);
                    draw_calls += 1;
                    opaque_tris += m.tris;
                }
            }
            if !self.world_items_cutout.is_empty() {
                let m = &self.world_items_cutout;
                if let (Some(vb), Some(ib)) = (&m.vertices, &m.indices) {
                    pass.set_pipeline(&self.cutout_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, 0..1);
                    draw_calls += 1;
                    cutout_tris += m.tris;
                }
            }
            // Remote players (before translucent water so they show through it correctly)
            if !self.player_draws.is_empty() {
                if let (Some(vb), Some(ib)) = (&self.player_mesh.vertices, &self.player_mesh.indices) {
                    pass.set_pipeline(&self.player_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    for (first, count, skin_key, slim) in &self.player_draws {
                        let bg = self
                            .skins
                            .get(skin_key)
                            .map(|(_, b)| b)
                            .unwrap_or(&self.default_skins[if *slim { 1 } else { 0 }].1);
                        pass.set_bind_group(1, Some(bg), &[]);
                        pass.draw_indexed(*first..(*first + *count), 0, 0..1);
                        draw_calls += 1;
                        player_tris += (*count / 3) as usize;
                    }
                }
            }
            // Mobs share the player box-model pipeline with their own entity textures.
            if !self.mob_draws.is_empty() {
                if let (Some(vb), Some(ib)) = (&self.mob_mesh.vertices, &self.mob_mesh.indices) {
                    pass.set_pipeline(&self.player_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    for (first, count, skin_key, slim) in &self.mob_draws {
                        let bg = self
                            .skins
                            .get(skin_key)
                            .map(|(_, b)| b)
                            .unwrap_or(&self.default_skins[if *slim { 1 } else { 0 }].1);
                        pass.set_bind_group(1, Some(bg), &[]);
                        pass.draw_indexed(*first..(*first + *count), 0, 0..1);
                        draw_calls += 1;
                        player_tris += (*count / 3) as usize;
                    }
                }
            }
            // Sign text (depth-tested against the scene, drawn before translucent water).
            if self.text_vcount > 0 {
                if let Some(vb) = &self.text_vbuf {
                    pass.set_pipeline(&self.text_pipeline);
                    pass.set_bind_group(0, Some(&self.text_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.draw(0..self.text_vcount, 0..1);
                    draw_calls += 1;
                }
            }
            // Water (back to front)
            pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
            pass.set_pipeline(&self.water_pipeline);
            for (_, pos) in &water_order {
                if let Some(c) = self.chunks.get(pos) {
                    if let Some(m) = &c.water {
                        pass.set_vertex_buffer(0, m.vertices.slice(..));
                        pass.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.index_count, 0, 0..1);
                        draw_calls += 1;
                        water_tris += m.tris;
                    }
                }
            }
            // First-person view model: held block cube, then the arm, then the held-item sprite
            // (cutout) in front so the item reads as being held right at the hand.
            if !self.hand_block_opaque.is_empty() {
                let m = &self.hand_block_opaque;
                if let (Some(vb), Some(ib)) = (&m.vertices, &m.indices) {
                    pass.set_pipeline(&self.opaque_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, 0..1);
                    draw_calls += 1;
                    player_tris += m.tris;
                }
            }
            if !self.hand_mesh.is_empty() {
                if let (Some(vb), Some(ib)) = (&self.hand_mesh.vertices, &self.hand_mesh.indices) {
                    pass.set_pipeline(&self.player_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_bind_group(1, Some(&self.default_skins[0].1), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..self.hand_mesh.index_count, 0, 0..1);
                    draw_calls += 1;
                    player_tris += self.hand_mesh.tris;
                }
            }
            if !self.hand_block_cutout.is_empty() {
                let m = &self.hand_block_cutout;
                if let (Some(vb), Some(ib)) = (&m.vertices, &m.indices) {
                    pass.set_pipeline(&self.cutout_pipeline);
                    pass.set_bind_group(0, Some(&self.scene_bind_group), &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..m.index_count, 0, 0..1);
                    draw_calls += 1;
                    player_tris += m.tris;
                }
            }
        }
        self.water_scratch = water_order;
        if settings.advanced_lighting {
            // Bloom: thresholded bright-pass downsample + separable Gaussian iterations at
            // quarter resolution (5 tiny fullscreen passes on discrete GPUs, 3 on integrated
            // GPUs; skipped entirely when Advanced Lighting is off).
            let bloom_iters = if self.integrated_gpu { 1 } else { 2 };
            let target = self.target.as_ref().unwrap();
            let mut bloom_pass = |pipeline: &wgpu::RenderPipeline, bg: &wgpu::BindGroup, dst: &wgpu::TextureView| {
                let att = [Some(wgpu::RenderPassColorAttachment {
                    view: dst,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })];
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rustcraft_bloom_pass"),
                    color_attachments: &att,
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, Some(bg), &[]);
                pass.draw(0..3, 0..1);
            };
            bloom_pass(&self.bloom_extract_pipeline, &target.bloom_extract_bg, &target.bloom_a_view);
            for _ in 0..bloom_iters {
                bloom_pass(&self.bloom_blur_pipeline, &target.bloom_blur_h_bg, &target.bloom_b_view);
                bloom_pass(&self.bloom_blur_pipeline, &target.bloom_blur_v_bg, &target.bloom_a_view);
            }
        }
        triangles = opaque_tris + cutout_tris + water_tris + player_tris;
        let mut fb = RenderFeedback {
            total_chunks: self.chunks.len(),
            visible_chunks: visible.len(),
            culled_chunks: culled,
            draw_calls,
            triangles,
            opaque_triangles: opaque_tris,
            cutout_triangles: cutout_tris,
            water_triangles: water_tris,
            player_triangles: player_tris,
            players_visible,
            target_w: tw,
            target_h: th,
            gpu_mesh_mb: self.gpu_mesh_bytes as f32 / (1024.0 * 1024.0),
            scene_time_ms: start.elapsed().as_secs_f32() * 1000.0,
            has_rendered: true,
        };
        fb.visible_chunks = visible.len();
        self.feedback = fb.clone();
        self.visible_scratch = visible;
        if let Ok(mut b) = bridge.lock() {
            b.feedback = fb;
        }
    }

    pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>) {
        let Some(target) = &self.target else { return };
        pass.set_pipeline(&self.blit_pipeline);
        pass.set_bind_group(0, Some(&target.blit_bind_group), &[]);
        pass.draw(0..3, 0..1);
    }
}

pub struct SceneCallback {
    pub bridge: Arc<Mutex<RenderBridge>>,
}

impl CallbackTrait for SceneCallback {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, sd: &ScreenDescriptor, encoder: &mut wgpu::CommandEncoder, resources: &mut CallbackResources) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = resources.get_mut::<SceneRenderer>() {
            r.prepare_frame(device, queue, encoder, &self.bridge, sd);
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        if let Some(r) = resources.get::<SceneRenderer>() {
            r.paint(pass);
        }
    }
}

pub fn install_scene_renderer(render_state: &egui_wgpu::RenderState, assets: &Assets) {
    let info = render_state.adapter.get_info();
    let integrated_gpu = matches!(info.device_type, wgpu::DeviceType::IntegratedGpu);
    if integrated_gpu {
        log::info!(
            "scene renderer: integrated GPU '{}' - default scene target is 8-bit sRGB (HDR only with Advanced Lighting), {}px shadow map, 1 bloom blur iteration, 4-octave fast clouds",
            info.name,
            SHADOW_SIZE_INTEGRATED
        );
    }
    let renderer = SceneRenderer::new(&render_state.device, &render_state.queue, render_state.target_format, assets, integrated_gpu);
    render_state.renderer.write().callback_resources.insert(renderer);
}

pub fn scene_paint_callback(rect: egui::Rect, bridge: Arc<Mutex<RenderBridge>>) -> egui::PaintCallback {
    egui_wgpu::Callback::new_paint_callback(rect, SceneCallback { bridge })
}

