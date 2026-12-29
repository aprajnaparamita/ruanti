//! The 2D layer on the GPU: images, the glyph atlas, and the draw calls of a `UiFrame`.
use super::{DEPTH_FORMAT, PICTURE_FORMAT};
use crate::gpu::{RenderStats, UiFrame, WHITE_IMAGE};
use bevy::asset::Handle;
use bevy::mesh::VertexBufferLayout;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::shader::Shader;
use glam::UVec2;

struct Image {
    texture: Texture,
    size: UVec2,
    /// By filter and wrapping: nearest, linear, then the same two clamped to the edge.
    groups: [BindGroup; 4],
}

/// Plain 2D textures by id. Also used for the crack texture of the node shader.
pub struct Images {
    pub layout: BindGroupLayoutDescriptor,
    images: HashMap<u32, Image>,
    /// In the order of [`Image::groups`].
    samplers: [Sampler; 4],
    max_size: u32,
}

impl Images {
    pub fn new(device: &RenderDevice) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "image",
            &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        );
        // Images repeat when a command asks for more than the whole of one, as in Luanti;
        // WebGL 2 can do that for every size. The sky's images must not: their edges would
        // show the other side.
        let sampler = |filter, wrap| {
            device.create_sampler(&SamplerDescriptor {
                label: Some("image"),
                address_mode_u: wrap,
                address_mode_v: wrap,
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        Images {
            layout,
            images: HashMap::default(),
            samplers: [
                sampler(FilterMode::Nearest, AddressMode::Repeat),
                sampler(FilterMode::Linear, AddressMode::Repeat),
                sampler(FilterMode::Nearest, AddressMode::ClampToEdge),
                sampler(FilterMode::Linear, AddressMode::ClampToEdge),
            ],
            max_size: device.limits().max_texture_dimension_2d,
        }
    }

    pub fn max_size(&self) -> u32 {
        self.max_size
    }

    /// Makes or replaces an image. `rgba` may be empty: the image then starts transparent
    /// and is filled by [`Images::write`].
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        id: u32,
        size: UVec2,
        rgba: &[u8],
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        stats: &mut RenderStats,
    ) {
        if size.x == 0 || size.y == 0 || size.max_element() > self.max_size {
            return;
        }
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("image"),
            size: Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        let layout = cache.get_bind_group_layout(&self.layout);
        let group = |sampler: &Sampler| {
            device.create_bind_group(
                "image",
                &layout,
                &[
                    BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&view) },
                    BindGroupEntry { binding: 1, resource: BindingResource::Sampler(sampler) },
                ],
            )
        };
        let groups = [0, 1, 2, 3].map(|i| group(&self.samplers[i]));
        self.images.insert(id, Image { groups, texture, size });
        if !rgba.is_empty() {
            self.write(id, UVec2::ZERO, size, rgba, queue, stats);
        }
    }

    /// Replaces a rectangle of an image.
    pub fn write(
        &mut self,
        id: u32,
        origin: UVec2,
        size: UVec2,
        rgba: &[u8],
        queue: &RenderQueue,
        stats: &mut RenderStats,
    ) {
        let Some(image) = self.images.get(&id) else {
            return;
        };
        let inside = origin.x.checked_add(size.x).is_some_and(|x| x <= image.size.x)
            && origin.y.checked_add(size.y).is_some_and(|y| y <= image.size.y);
        if !inside || size.x == 0 || size.y == 0 || rgba.len() != (size.x * size.y * 4) as usize {
            return;
        }
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &image.texture,
                mip_level: 0,
                origin: Origin3d { x: origin.x, y: origin.y, z: 0 },
                aspect: TextureAspect::All,
            },
            rgba,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.x * 4),
                rows_per_image: Some(size.y),
            },
            Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
        );
        stats.uploaded_bytes += rgba.len() as u64;
    }

    pub fn remove(&mut self, id: u32) {
        if id != WHITE_IMAGE {
            self.images.remove(&id);
        }
    }

    /// The image with a repeating sampler.
    pub fn group(&self, id: u32, linear: bool) -> Option<&BindGroup> {
        self.group_with(id, linear, true)
    }

    pub fn group_with(&self, id: u32, linear: bool, repeat: bool) -> Option<&BindGroup> {
        let image = self.images.get(&id)?;
        Some(&image.groups[usize::from(linear) + if repeat { 0 } else { 2 }])
    }
}

/// A buffer that is replaced by a larger one when the data outgrows it.
pub(super) struct Growing {
    pub buffer: Option<Buffer>,
    capacity: u64,
    usage: BufferUsages,
    label: &'static str,
}

impl Growing {
    pub fn new(label: &'static str, usage: BufferUsages) -> Self {
        Growing { buffer: None, capacity: 0, usage, label }
    }

    /// Writes from the start of the buffer. The length must be a multiple of four. Says
    /// whether a new buffer had to be made: what was bound to the old one is then stale.
    pub fn write(&mut self, data: &[u8], device: &RenderDevice, queue: &RenderQueue) -> bool {
        if data.is_empty() {
            return false;
        }
        let mut made = false;
        if self.buffer.is_none() || self.capacity < data.len() as u64 {
            self.capacity = (data.len() as u64).next_power_of_two().max(4096);
            self.buffer = Some(device.create_buffer(&BufferDescriptor {
                label: Some(self.label),
                size: self.capacity,
                usage: self.usage | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            made = true;
        }
        if let Some(buffer) = &self.buffer {
            queue.write_buffer(buffer, 0, data);
        }
        made
    }
}

pub struct UiRenderer {
    shader: Handle<Shader>,
    target_layout: BindGroupLayoutDescriptor,
    target_buffer: Buffer,
    target_group: Option<BindGroup>,
    pipeline: Option<CachedRenderPipelineId>,
    vertices: Growing,
    indices: Growing,
    frame: UiFrame,
}

impl UiRenderer {
    pub fn new(device: &RenderDevice, shader: Handle<Shader>) -> Self {
        let target_layout = BindGroupLayoutDescriptor::new(
            "2d target",
            &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        );
        let target_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("2d target"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        UiRenderer {
            shader,
            target_layout,
            target_buffer,
            target_group: None,
            pipeline: None,
            vertices: Growing::new("2d", BufferUsages::VERTEX),
            indices: Growing::new("2d", BufferUsages::INDEX),
            frame: UiFrame::default(),
        }
    }

    /// Takes the 2D layer to show from now on.
    pub fn set_frame(
        &mut self,
        frame: UiFrame,
        device: &RenderDevice,
        queue: &RenderQueue,
        stats: &mut RenderStats,
    ) {
        // Buffer writes need a length that is a multiple of four; a vertex has 20 bytes.
        self.vertices.write(&frame.vertices, device, queue);
        self.indices.write(bytemuck::cast_slice(&frame.indices), device, queue);
        stats.uploaded_bytes += (frame.vertices.len() + frame.indices.len() * 4) as u64;
        self.frame = frame;
    }

    pub fn prepare(
        &mut self,
        size: UVec2,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        images: &Images,
    ) {
        let scale = [2.0 / size.x.max(1) as f32, 2.0 / size.y.max(1) as f32, 0.0, 0.0];
        queue.write_buffer(&self.target_buffer, 0, bytemuck::cast_slice(&scale));
        if self.target_group.is_none() {
            let layout = cache.get_bind_group_layout(&self.target_layout);
            self.target_group = Some(device.create_bind_group(
                "2d target",
                &layout,
                &[BindGroupEntry { binding: 0, resource: self.target_buffer.as_entire_binding() }],
            ));
        }
        if self.pipeline.is_none() {
            let attribute = |format, offset, shader_location| VertexAttribute {
                format,
                offset,
                shader_location,
            };
            self.pipeline = Some(cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("2d".into()),
                layout: vec![self.target_layout.clone(), images.layout.clone()],
                vertex: VertexState {
                    shader: self.shader.clone(),
                    buffers: vec![VertexBufferLayout {
                        array_stride: 20,
                        step_mode: VertexStepMode::Vertex,
                        attributes: vec![
                            attribute(VertexFormat::Float32x2, 0, 0),
                            attribute(VertexFormat::Float32x2, 8, 1),
                            attribute(VertexFormat::Unorm8x4, 16, 2),
                        ],
                    }],
                    ..default()
                },
                fragment: Some(FragmentState {
                    shader: self.shader.clone(),
                    targets: vec![Some(ColorTargetState {
                        format: PICTURE_FORMAT,
                        blend: Some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                // The layer shares its pass with the hand, which needs depth; the layer
                // itself neither asks nor leaves any.
                depth_stencil: Some(DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(CompareFunction::Always),
                    stencil: default(),
                    bias: default(),
                }),
                ..default()
            }));
        }
    }

    pub fn draw<'a>(
        &'a self,
        size: UVec2,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
        images: &'a Images,
        stats: &mut RenderStats,
    ) {
        let (Some(vertices), Some(indices), Some(target), Some(pipeline)) = (
            &self.vertices.buffer,
            &self.indices.buffer,
            &self.target_group,
            self.pipeline.and_then(|id| cache.get_render_pipeline(id)),
        ) else {
            return;
        };
        if self.frame.batches.is_empty() {
            return;
        }
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, target, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        let index_count = self.frame.indices.len() as u32;
        for batch in &self.frame.batches {
            let Some(group) = images.group(batch.image, batch.linear) else {
                continue;
            };
            if batch.indices.end > index_count || batch.indices.is_empty() {
                continue;
            }
            // The clip was made for the size the game knew; the picture may have changed
            // since, and a scissor outside it is an error.
            let [x, y, w, h] = batch.clip.unwrap_or([0, 0, size.x, size.y]);
            let (x, y) = (x.min(size.x), y.min(size.y));
            let (w, h) = (w.min(size.x - x), h.min(size.y - y));
            if w == 0 || h == 0 {
                continue;
            }
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(1, group, &[]);
            pass.draw_indexed(batch.indices.clone(), 0, 0..1);
            stats.ui_draw_calls += 1;
        }
    }
}
