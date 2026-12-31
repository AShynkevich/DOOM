// SPDX-License-Identifier: GPL-2.0-only

//! Optional wgpu presentation backend (M8).
//!
//! The software renderer still produces the palette-indexed frame; this
//! backend uploads that indexed texture/palette to the GPU and performs
//! palette lookup, fit/aspect scaling, and presentation filters in WGSL.
//! It never touches simulation/demo state and is only selected explicitly
//! (`-renderer gpu` / `renderer gpu`).

use std::sync::Arc;

use wgpu::util::DeviceExt as _;
use winit::window::Window;

use crate::paths::FilterMode;
use crate::presenter::{FitMode, compute_scale_rect};
use crate::window::PlatformError;

const FILTER_SHADER: &str = r#"
struct Uniforms {
    src: vec4<f32>,
    dst: vec4<f32>,
    rect: vec4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var index_tex: texture_2d<u32>;
@group(0) @binding(2) var palette_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(positions[idx], 0.0, 1.0);
    return out;
}

fn fetch_index(pixel: vec2<i32>) -> vec3<f32> {
    let size = vec2<i32>(i32(u.src.x), i32(u.src.y));
    let clamped = clamp(pixel, vec2<i32>(0, 0), size - vec2<i32>(1, 1));
    let index = textureLoad(index_tex, clamped, 0).r;
    return textureLoad(palette_tex, vec2<i32>(i32(index), 0), 0).rgb;
}

struct Axis {
    i0: i32,
    i1: i32,
    w0: f32,
    w1: f32,
};

fn sharp_axis(pos: f32, scale: f32, size: i32) -> Axis {
    let base = i32(floor(pos));
    let frac = pos - f32(base);
    let half = min(0.5 / max(scale, 1.0), 0.5);
    let base_i = clamp(base, 0, size - 1);
    if (frac < half && base > 0) {
        let left = clamp(base - 1, 0, size - 1);
        let w = 0.5 * (1.0 - frac / half);
        return Axis(left, base_i, w, 1.0 - w);
    }
    if (frac > 1.0 - half && base + 1 < size) {
        let right = clamp(base + 1, 0, size - 1);
        let w = 0.5 * (1.0 - (1.0 - frac) / half);
        return Axis(base_i, right, 1.0 - w, w);
    }
    return Axis(base_i, base_i, 1.0, 0.0);
}

fn sharp_sample(pos: vec2<f32>, scale: vec2<f32>) -> vec3<f32> {
    let ax = sharp_axis(pos.x, scale.x, i32(u.src.x));
    let ay = sharp_axis(pos.y, scale.y, i32(u.src.y));
    let c00 = fetch_index(vec2<i32>(ax.i0, ay.i0));
    let c10 = fetch_index(vec2<i32>(ax.i1, ay.i0));
    let c01 = fetch_index(vec2<i32>(ax.i0, ay.i1));
    let c11 = fetch_index(vec2<i32>(ax.i1, ay.i1));
    let top = c00 * ax.w0 + c10 * ax.w1;
    let bottom = c01 * ax.w0 + c11 * ax.w1;
    return top * ay.w0 + bottom * ay.w1;
}

@fragment
fn fs(@builtin(position) frag_pos: vec4<f32>) -> @location(0) vec4<f32> {
    let rect = u.rect;
    let p = vec2<f32>(frag_pos.x, frag_pos.y);
    if (p.x < rect.x || p.y < rect.y || p.x >= rect.x + rect.z || p.y >= rect.y + rect.w) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let local = p - rect.xy;
    let src = vec2<f32>(u.src.x, u.src.y);
    let pos = local * src / vec2<f32>(rect.z, rect.w);
    let scale = vec2<f32>(rect.z / src.x, rect.w / src.y);
    let mode = i32(u.params.x);
    var rgb = vec3<f32>(0.0, 0.0, 0.0);

    if (mode == 1 || mode == 2) {
        rgb = sharp_sample(pos, scale);
    } else {
        let pixel = clamp(
            vec2<i32>(i32(floor(pos.x)), i32(floor(pos.y))),
            vec2<i32>(0, 0),
            vec2<i32>(i32(src.x), i32(src.y)) - vec2<i32>(1, 1),
        );
        rgb = fetch_index(pixel);
    }

    if (mode == 2 || mode == 3) {
        let row = i32(floor(frag_pos.y));
        if ((row & 1) == 1) {
            rgb = rgb * 0.72;
        }
    }
    if (mode == 2) {
        let col = i32(floor(frag_pos.x)) % 3;
        if (col == 0) {
            rgb = rgb * vec3<f32>(1.0, 0.82, 0.82);
        } else if (col == 1) {
            rgb = rgb * vec3<f32>(0.82, 1.0, 0.82);
        } else {
            rgb = rgb * vec3<f32>(0.82, 0.82, 1.0);
        }
    }
    if (mode == 4 || mode == 5) {
        let luma = dot(rgb, vec3<f32>(0.299, 0.587, 0.114));
        if (mode == 4) {
            rgb = vec3<f32>(luma * 0.16, luma, luma * 0.24);
        } else {
            rgb = vec3<f32>(luma, luma * 0.72, luma * 0.16);
        }
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

struct IndexTexture {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

pub(crate) struct GpuPresenter {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    palette_texture: wgpu::Texture,
    palette_view: wgpu::TextureView,
    uniform_buffer: wgpu::Buffer,
    index: Option<IndexTexture>,
    configured_size: (u32, u32),
}

impl GpuPresenter {
    pub(crate) fn new(window: Arc<Window>) -> Result<Self, PlatformError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|err| PlatformError::Present(format!("wgpu surface: {err}")))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .map_err(|err| PlatformError::Present(format!("wgpu adapter: {err}")))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("doom-m8-gpu"),
            ..Default::default()
        }))
        .map_err(|err| PlatformError::Present(format!("wgpu device: {err}")))?;

        let caps = surface.get_capabilities(&adapter);
        if caps.formats.is_empty() {
            return Err(PlatformError::Present(
                "wgpu surface reports no formats".into(),
            ));
        }
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|format| !format.is_srgb())
            .unwrap_or(caps.formats[0]);
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::AutoVsync) {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::Fifo
        };
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps
                .alpha_modes
                .iter()
                .copied()
                .find(|m| *m == wgpu::CompositeAlphaMode::Opaque)
                .unwrap_or(caps.alpha_modes[0]),
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("doom-m8-filter"),
            source: wgpu::ShaderSource::Wgsl(FILTER_SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("doom-m8-bind-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("doom-m8-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("doom-m8-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });

        let palette_format = if format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let palette_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("doom-m8-palette"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: palette_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let palette_view = palette_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("doom-m8-uniforms"),
            contents: &[0u8; 64],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        Ok(Self {
            window,
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_group_layout,
            palette_texture,
            palette_view,
            uniform_buffer,
            index: None,
            configured_size: (0, 0),
        })
    }

    fn sync_surface(&mut self) -> Result<(u32, u32), PlatformError> {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok((0, 0));
        }
        let current = (size.width, size.height);
        if current != self.configured_size {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.device, &self.config);
            self.configured_size = current;
        }
        Ok(current)
    }

    fn ensure_index_texture(&mut self, width: u32, height: u32) {
        let needs_new = self
            .index
            .as_ref()
            .is_none_or(|tex| tex.width != width || tex.height != height);
        if !needs_new {
            return;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("doom-m8-indexed-frame"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("doom-m8-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.palette_view),
                },
            ],
        });
        self.index = Some(IndexTexture {
            width,
            height,
            texture,
            bind_group,
        });
    }

    fn upload_palette(&self, palette: &[u8; 768]) {
        let mut rgba = [0u8; 256 * 4];
        for i in 0..256 {
            rgba[i * 4] = palette[i * 3];
            rgba[i * 4 + 1] = palette[i * 3 + 1];
            rgba[i * 4 + 2] = palette[i * 3 + 2];
            rgba[i * 4 + 3] = 255;
        }
        self.queue.write_texture(
            self.palette_texture.as_image_copy(),
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    pub(crate) fn present_indexed(
        &mut self,
        pixels: &[u8],
        src_w: usize,
        src_h: usize,
        palette: &[u8; 768],
        fit: FitMode,
        filter: FilterMode,
    ) -> Result<(), PlatformError> {
        let (width, height) = self.sync_surface()?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let valid = src_w > 0 && src_h > 0 && pixels.len() >= src_w.saturating_mul(src_h);
        let (upload_pixels, tex_w, tex_h, rect) = if valid {
            let rect = compute_scale_rect(src_w, src_h, width as usize, height as usize, fit)
                .unwrap_or(crate::presenter::ScaleRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                });
            (pixels, src_w as u32, src_h as u32, rect)
        } else {
            (
                &[0u8][..],
                1u32,
                1u32,
                crate::presenter::ScaleRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
            )
        };
        self.ensure_index_texture(tex_w, tex_h);
        self.upload_palette(palette);
        if let Some(index) = self.index.as_ref() {
            self.queue.write_texture(
                index.texture.as_image_copy(),
                upload_pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(tex_w),
                    rows_per_image: Some(tex_h),
                },
                wgpu::Extent3d {
                    width: tex_w,
                    height: tex_h,
                    depth_or_array_layers: 1,
                },
            );
        }
        let src_w_f = if valid { src_w as f32 } else { 1.0 };
        let src_h_f = if valid { src_h as f32 } else { 1.0 };
        let mut uniforms = [0u8; 64];
        let values: [f32; 16] = [
            src_w_f,
            src_h_f,
            0.0,
            0.0,
            width as f32,
            height as f32,
            0.0,
            0.0,
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
            filter.index() as f32,
            0.0,
            0.0,
            0.0,
        ];
        for (i, value) in values.iter().enumerate() {
            uniforms[i * 4..i * 4 + 4].copy_from_slice(&value.to_ne_bytes());
        }
        self.queue.write_buffer(&self.uniform_buffer, 0, &uniforms);

        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                match self.surface.get_current_texture() {
                    Ok(frame) => frame,
                    Err(wgpu::SurfaceError::Timeout) => return Ok(()),
                    Err(err) => {
                        return Err(PlatformError::Present(format!("wgpu frame: {err}")));
                    }
                }
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(()),
            Err(err) => return Err(PlatformError::Present(format!("wgpu frame: {err}"))),
        };
        let frame_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("doom-m8-encoder"),
            });
        {
            let Some(index) = self.index.as_ref() else {
                return Ok(());
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("doom-m8-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &index.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_shader_parses_and_validates_as_wgsl() {
        let module = naga::front::wgsl::parse_str(FILTER_SHADER).expect("WGSL parse");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator.validate(&module).expect("WGSL validation");
    }
}
