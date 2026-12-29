//! Effects on the GPU: the draw calls of an `FxFrame`.
use super::meshes::Meshes;
use super::ui::{Growing, Images};
use super::{DEPTH_FORMAT, GL_ALPHA, PICTURE_FORMAT};
use crate::gpu::{Blend, Depth, FrameParams, FxFog, FxFrame, MeshLayout, RenderStats, Stage};
use bevy::asset::Handle;
use bevy::mesh::VertexBufferLayout;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::shader::{Shader, ShaderDefVal};
use std::num::NonZeroU64;

/// Bytes of the `Draw` struct in the shader.
const DRAW_SIZE: u64 = 192;
/// Bytes of an effect vertex.
const VERTEX_SIZE: u64 = 24;

/// Everything that needs its own pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PipeKey {
    blend: Blend,
    depth: Depth,
    cull: bool,
}

/// One pipeline for each program the effect shader can become; see the same list of the map.
/// Blending, depth and culling are settings of a pipeline and need no program of their own.
const WARM: [PipeKey; 2] = [
    PipeKey { blend: Blend::Alpha, depth: Depth::Test, cull: false },
    PipeKey { blend: Blend::Clip, depth: Depth::TestAndWrite, cull: false },
];

/// How a blend mode combines a pixel with what is there. Luanti hands the same factors to
/// colour and alpha, and so does this: some modes read the alpha that earlier draws left.
pub fn blend_state(blend: Blend) -> Option<BlendState> {
    let both = |src_factor, dst_factor, operation| {
        let component = BlendComponent { src_factor, dst_factor, operation };
        Some(BlendState { color: component, alpha: component })
    };
    match blend {
        Blend::Opaque | Blend::Clip => None,
        Blend::Alpha => Some(GL_ALPHA),
        Blend::Add => both(BlendFactor::SrcAlpha, BlendFactor::DstAlpha, BlendOperation::Add),
        Blend::Subtract => {
            both(BlendFactor::SrcAlpha, BlendFactor::DstAlpha, BlendOperation::ReverseSubtract)
        }
        Blend::Screen => both(BlendFactor::One, BlendFactor::OneMinusSrc, BlendOperation::Add),
    }
}

pub struct FxRenderer {
    shader: Handle<Shader>,
    layout: BindGroupLayoutDescriptor,
    pipelines: HashMap<PipeKey, CachedRenderPipelineId>,
    vertices: Growing,
    indices: Growing,
    uniforms: Growing,
    group: Option<BindGroup>,
    /// Bytes from one draw's uniforms to the next.
    stride: u32,
    frame: FxFrame,
    /// The frame's draws in the order of their stages.
    order: Vec<u32>,
    scratch: Vec<u8>,
}

impl FxRenderer {
    pub fn new(device: &RenderDevice, shader: Handle<Shader>) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "effect",
            &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(DRAW_SIZE),
                },
                count: None,
            }],
        );
        let align = device.limits().min_uniform_buffer_offset_alignment.max(1);
        FxRenderer {
            shader,
            layout,
            pipelines: HashMap::default(),
            vertices: Growing::new("effect vertices", BufferUsages::VERTEX),
            indices: Growing::new("effect indices", BufferUsages::INDEX),
            uniforms: Growing::new("effect draws", BufferUsages::UNIFORM),
            group: None,
            stride: (DRAW_SIZE as u32).next_multiple_of(align),
            frame: FxFrame::default(),
            order: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Takes the effects to show from now on.
    pub fn set_frame(
        &mut self,
        frame: FxFrame,
        device: &RenderDevice,
        queue: &RenderQueue,
        stats: &mut RenderStats,
    ) {
        self.vertices.write(&frame.vertices, device, queue);
        self.indices.write(bytemuck::cast_slice(&frame.indices), device, queue);
        stats.uploaded_bytes += (frame.vertices.len() + frame.indices.len() * 4) as u64;
        self.order.clear();
        self.order.extend(0..frame.draws.len() as u32);
        // Stable: within a stage the game's order stays.
        self.order.sort_by_key(|i| frame.draws[*i as usize].stage);
        self.frame = frame;
    }

    fn descriptor(&self, key: PipeKey, images: &Images) -> RenderPipelineDescriptor {
        let mut defs: Vec<ShaderDefVal> = Vec::new();
        if key.blend == Blend::Clip {
            defs.push("CLIP".into());
        }
        let attribute = |format, offset, shader_location| VertexAttribute {
            format,
            offset,
            shader_location,
        };
        RenderPipelineDescriptor {
            label: Some("effect".into()),
            layout: vec![self.layout.clone(), images.layout.clone()],
            vertex: VertexState {
                shader: self.shader.clone(),
                shader_defs: defs.clone(),
                buffers: vec![VertexBufferLayout {
                    array_stride: VERTEX_SIZE,
                    step_mode: VertexStepMode::Vertex,
                    attributes: vec![
                        attribute(VertexFormat::Float32x3, 0, 0),
                        attribute(VertexFormat::Float32x2, 12, 1),
                        attribute(VertexFormat::Unorm8x4, 20, 2),
                    ],
                }],
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs: defs,
                targets: vec![Some(ColorTargetState {
                    format: PICTURE_FORMAT,
                    blend: blend_state(key.blend),
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            primitive: PrimitiveState {
                front_face: FrontFace::Cw,
                cull_mode: key.cull.then_some(Face::Back),
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(key.depth == Depth::TestAndWrite),
                depth_compare: Some(if key.depth == Depth::None {
                    CompareFunction::Always
                } else {
                    CompareFunction::LessEqual
                }),
                stencil: default(),
                bias: default(),
            }),
            ..default()
        }
    }

    /// Gets everything ready that the draw calls of this frame borrow.
    pub fn prepare(
        &mut self,
        params: &FrameParams,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        images: &Images,
    ) {
        let stride = self.stride as usize;
        self.scratch.clear();
        self.scratch.resize(self.frame.draws.len() * stride, 0);
        for (i, draw) in self.frame.draws.iter().enumerate() {
            let mut data = [0.0f32; 48];
            data[..16].copy_from_slice(&draw.clip.to_cols_array());
            data[16..32].copy_from_slice(&draw.world.to_cols_array());
            data[32..36].copy_from_slice(&draw.color);
            if let FxFog::Linear { start, end } = draw.fog {
                // A range without length would divide by zero in the shader.
                data[36..40].copy_from_slice(&[1.0, start, end.max(start + 1.0), 0.0]);
            }
            data[40..44].copy_from_slice(&params.fog_color);
            data[44..48].copy_from_slice(&[params.eye.x, params.eye.y, params.eye.z, 0.0]);
            self.scratch[i * stride..i * stride + DRAW_SIZE as usize]
                .copy_from_slice(bytemuck::cast_slice(&data));
            let key = PipeKey { blend: draw.blend, depth: draw.depth, cull: draw.cull_back };
            if !self.pipelines.contains_key(&key) {
                let id = cache.queue_render_pipeline(self.descriptor(key, images));
                self.pipelines.insert(key, id);
            }
        }
        if self.uniforms.write(&self.scratch, device, queue) {
            self.group = None;
        }
        if self.group.is_none()
            && let Some(buffer) = &self.uniforms.buffer
        {
            let layout = cache.get_bind_group_layout(&self.layout);
            self.group = Some(device.create_bind_group(
                "effect",
                &layout,
                &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer,
                        offset: 0,
                        size: NonZeroU64::new(DRAW_SIZE),
                    }),
                }],
            ));
        }
    }

    /// Pipelines that are still being compiled; what uses them is not drawn yet.
    pub fn waiting_pipelines(&self, cache: &PipelineCache) -> u32 {
        let asked = self.pipelines.values().filter(|id| super::is_waiting(cache, **id)).count();
        let ahead = WARM.iter().filter(|key| !self.pipelines.contains_key(*key)).count();
        (asked + ahead) as u32
    }

    /// Asks for the next pipeline of `WARM` that is not there yet. Says whether there was one.
    pub fn warm(&mut self, cache: &PipelineCache, images: &Images) -> bool {
        let Some(key) = WARM.into_iter().find(|key| !self.pipelines.contains_key(key)) else {
            return false;
        };
        let id = cache.queue_render_pipeline(self.descriptor(key, images));
        self.pipelines.insert(key, id);
        true
    }

    /// Draws what belongs to one stage of the frame.
    pub fn draw_stage<'a>(
        &'a self,
        stage: Stage,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
        images: &'a Images,
        meshes: &'a Meshes,
        stats: &mut RenderStats,
    ) {
        let Some(group) = &self.group else {
            return;
        };
        let own_indices = self.frame.indices.len() as u32;
        let first = self.order.partition_point(|i| self.frame.draws[*i as usize].stage < stage);
        for &i in &self.order[first..] {
            let draw = &self.frame.draws[i as usize];
            if draw.stage != stage {
                break;
            }
            if draw.indices.is_empty() {
                continue;
            }
            let key = PipeKey { blend: draw.blend, depth: draw.depth, cull: draw.cull_back };
            let Some(pipeline) =
                self.pipelines.get(&key).and_then(|id| cache.get_render_pipeline(*id))
            else {
                continue;
            };
            let Some(image) = images.group_with(draw.image, draw.linear, draw.repeat) else {
                continue;
            };
            // Never draw past the end of a buffer: that is an error for the whole frame.
            let (vertices, indices) = match draw.mesh {
                Some(id) => {
                    let Some(mesh) = meshes.get(id) else { continue };
                    if mesh.layout != MeshLayout::Fx || draw.indices.end > mesh.index_count {
                        continue;
                    }
                    (&mesh.vertices, &mesh.indices)
                }
                None => {
                    let (Some(vertices), Some(indices)) =
                        (&self.vertices.buffer, &self.indices.buffer)
                    else {
                        continue;
                    };
                    if draw.indices.end > own_indices {
                        continue;
                    }
                    (vertices, indices)
                }
            };
            pass.set_render_pipeline(pipeline);
            pass.set_bind_group(0, group, &[i * self.stride]);
            pass.set_bind_group(1, image, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
            // The base vertex stays 0: WebGL2 has no way to add one.
            pass.draw_indexed(draw.indices.clone(), 0, 0..1);
            stats.draw_calls += 1;
            stats.fx_draw_calls += 1;
            stats.triangles += draw.indices.len() as u32 / 3;
        }
    }
}
