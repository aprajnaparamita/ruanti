//! Objects, items and the hand on the GPU: the draw calls of a `ModelFrame`.
use super::fx::blend_state;
use super::meshes::Meshes;
use super::tiles::Tiles;
use super::ui::{Growing, Images};
use super::{DEPTH_FORMAT, PICTURE_FORMAT};
use crate::gpu::{
    Blend, MAX_BONES, MeshLayout, ModelDraw, ModelFrame, ModelTexture, RenderStats, Stage,
};
use bevy::asset::Handle;
use bevy::mesh::VertexBufferLayout;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::shader::{Shader, ShaderDefVal};
use std::num::NonZeroU64;
use std::ops::Range;

/// Bytes of the `Frame` struct in the shader: the one of the map's shader.
const FRAME_SIZE: u64 = 176;
/// Bytes of the `Draw` struct in the shader.
const DRAW_SIZE: u64 = 176;
/// Bytes of the `Bones` struct in the shader.
const BONES_SIZE: u64 = MAX_BONES as u64 * 64;

/// Everything that needs its own pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PipeKey {
    /// Vertices in the map's layout with a texture array, not an object's with one image.
    tiles: bool,
    blend: Blend,
    cull: bool,
    bias: bool,
}

impl PipeKey {
    fn of(draw: &ModelDraw) -> Self {
        PipeKey {
            tiles: matches!(draw.texture, ModelTexture::Tiles { .. }),
            // Objects know these three; anything else is drawn like the nearest of them.
            blend: match draw.blend {
                Blend::Opaque => Blend::Opaque,
                Blend::Clip => Blend::Clip,
                _ => Blend::Alpha,
            },
            cull: draw.cull_back,
            bias: draw.depth_bias,
        }
    }
}

/// One pipeline for each program the model shader can become; see the same list of the map.
const WARM: [PipeKey; 6] = {
    const fn key(tiles: bool, blend: Blend) -> PipeKey {
        PipeKey { tiles, blend, cull: true, bias: false }
    }
    [
        key(false, Blend::Opaque),
        key(false, Blend::Clip),
        key(false, Blend::Alpha),
        key(true, Blend::Opaque),
        key(true, Blend::Clip),
        key(true, Blend::Alpha),
    ]
};

pub struct ModelRenderer {
    shader: Handle<Shader>,
    frame_layout: BindGroupLayoutDescriptor,
    bones_layout: BindGroupLayoutDescriptor,
    pipelines: HashMap<PipeKey, CachedRenderPipelineId>,
    draws: Growing,
    bones: Growing,
    frame_group: Option<BindGroup>,
    bones_group: Option<BindGroup>,
    /// Bytes from one draw's uniforms to the next, and what offsets must be a multiple of.
    stride: u32,
    align: u32,
    frame: ModelFrame,
    /// Draws by stage: solid ones as given, blended ones farthest first, the hand as given.
    solid: Vec<u32>,
    blended: Vec<u32>,
    hand: Vec<u32>,
    /// Per draw: where its bones begin in the bones buffer, in bytes.
    bone_offsets: Vec<u32>,
    scratch: Vec<u8>,
}

impl ModelRenderer {
    pub fn new(device: &RenderDevice, shader: Handle<Shader>) -> Self {
        let uniform = |binding, visibility, dynamic, size| BindGroupLayoutEntry {
            binding,
            visibility,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: NonZeroU64::new(size),
            },
            count: None,
        };
        let both = ShaderStages::VERTEX | ShaderStages::FRAGMENT;
        let frame_layout = BindGroupLayoutDescriptor::new(
            "model frame",
            &[uniform(0, both, false, FRAME_SIZE), uniform(1, both, true, DRAW_SIZE)],
        );
        let bones_layout = BindGroupLayoutDescriptor::new(
            "model bones",
            &[uniform(0, ShaderStages::VERTEX, true, BONES_SIZE)],
        );
        let align = device.limits().min_uniform_buffer_offset_alignment.max(1);
        ModelRenderer {
            shader,
            frame_layout,
            bones_layout,
            pipelines: HashMap::default(),
            draws: Growing::new("model draws", BufferUsages::UNIFORM),
            bones: Growing::new("model bones", BufferUsages::UNIFORM),
            frame_group: None,
            bones_group: None,
            stride: (DRAW_SIZE as u32).next_multiple_of(align),
            align,
            frame: ModelFrame::default(),
            solid: Vec::new(),
            blended: Vec::new(),
            hand: Vec::new(),
            bone_offsets: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Takes the objects to show from now on.
    pub fn set_frame(&mut self, frame: ModelFrame) {
        self.solid.clear();
        self.blended.clear();
        self.hand.clear();
        for (i, draw) in frame.draws.iter().enumerate() {
            match draw.stage {
                Stage::Solid => self.solid.push(i as u32),
                Stage::Blended => self.blended.push(i as u32),
                Stage::Hand => self.hand.push(i as u32),
                _ => {}
            }
        }
        // Blended things do not hide each other, so the nearest must come last.
        self.blended.sort_by(|a, b| {
            let distance = |i: &u32| frame.draws[*i as usize].distance;
            distance(b).total_cmp(&distance(a))
        });
        self.frame = frame;
    }

    fn descriptor(&self, key: PipeKey, tiles: &Tiles, images: &Images) -> RenderPipelineDescriptor {
        let mut defs: Vec<ShaderDefVal> = Vec::new();
        match key.blend {
            Blend::Clip => defs.push("DISCARD_HALF".into()),
            Blend::Alpha => defs.push("DISCARD_ZERO".into()),
            _ => {}
        }
        let attribute = |format, offset, shader_location| VertexAttribute {
            format,
            offset,
            shader_location,
        };
        let (layout, buffer) = if key.tiles {
            defs.push("TILES".into());
            (
                vec![self.frame_layout.clone(), tiles.layout.clone()],
                VertexBufferLayout {
                    array_stride: 32,
                    step_mode: VertexStepMode::Vertex,
                    attributes: vec![
                        attribute(VertexFormat::Float32x3, 0, 0),
                        attribute(VertexFormat::Float32x2, 12, 1),
                        attribute(VertexFormat::Unorm8x4, 20, 2),
                        attribute(VertexFormat::Uint32, 24, 3),
                        attribute(VertexFormat::Sint8x4, 28, 4),
                    ],
                },
            )
        } else {
            (
                vec![self.frame_layout.clone(), images.layout.clone(), self.bones_layout.clone()],
                VertexBufferLayout {
                    array_stride: 44,
                    step_mode: VertexStepMode::Vertex,
                    attributes: vec![
                        attribute(VertexFormat::Float32x3, 0, 0),
                        attribute(VertexFormat::Float32x3, 12, 1),
                        attribute(VertexFormat::Float32x2, 24, 2),
                        attribute(VertexFormat::Unorm8x4, 32, 3),
                        attribute(VertexFormat::Uint8x4, 36, 4),
                        attribute(VertexFormat::Unorm8x4, 40, 5),
                    ],
                },
            )
        };
        RenderPipelineDescriptor {
            label: Some("model".into()),
            layout,
            vertex: VertexState {
                shader: self.shader.clone(),
                shader_defs: defs.clone(),
                buffers: vec![buffer],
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
                // Also for what is blended: Luanti lets see-through materials write depth
                // (its scene manager turns that on for the whole driver), so a blended
                // object hides what is drawn behind it later. Texels without any alpha
                // are left out by the shader and write nothing.
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: default(),
                bias: DepthBiasState {
                    constant: if key.bias { -1 } else { 0 },
                    slope_scale: if key.bias { -1.0 } else { 0.0 },
                    clamp: 0.0,
                },
            }),
            ..default()
        }
    }

    /// Gets everything ready that the draw calls of this frame borrow. `frame_buffer` is the
    /// map shader's `Frame`, which this shader reads too.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        frame_buffer: &Buffer,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        tiles: &mut Tiles,
        images: &Images,
    ) {
        let stride = self.stride as usize;
        self.scratch.clear();
        self.scratch.resize(self.frame.draws.len() * stride, 0);
        let mut wanted_tiles = Vec::new();
        for (i, draw) in self.frame.draws.iter().enumerate() {
            let mut data = [0.0f32; 44];
            data[..16].copy_from_slice(&draw.clip.to_cols_array());
            data[16..32].copy_from_slice(&draw.world.to_cols_array());
            data[32..36].copy_from_slice(&draw.color);
            data[36..40].copy_from_slice(&draw.uv);
            let on = |b: bool| if b { 1.0 } else { 0.0 };
            data[40..44].copy_from_slice(&[on(draw.shaded), on(draw.fog), 0.0, 0.0]);
            self.scratch[i * stride..i * stride + DRAW_SIZE as usize]
                .copy_from_slice(bytemuck::cast_slice(&data));
            let key = PipeKey::of(draw);
            if !self.pipelines.contains_key(&key) {
                let id = cache.queue_render_pipeline(self.descriptor(key, tiles, images));
                self.pipelines.insert(key, id);
            }
            if let ModelTexture::Tiles { array, clamp_u, clamp_v } = draw.texture {
                wanted_tiles.push((array, clamp_u, clamp_v));
            }
        }
        if self.draws.write(&self.scratch, device, queue) {
            self.frame_group = None;
        }
        tiles.prepare(wanted_tiles.into_iter(), device, cache);

        // Bones: each set once, at an offset the GPU accepts. Draws of one object name the
        // same matrices one after the other.
        self.scratch.clear();
        self.bone_offsets.clear();
        let mut last: Option<(Range<u32>, u32)> = None;
        for draw in &self.frame.draws {
            let offset = match &draw.bones {
                None => 0,
                Some(range) => match &last {
                    Some((known, offset)) if known == range => *offset,
                    _ => {
                        let offset = self.scratch.len().next_multiple_of(self.align as usize);
                        self.scratch.resize(offset, 0);
                        let end = (range.end as usize).min(self.frame.bones.len());
                        let start = (range.start as usize).min(end);
                        let matrices = &self.frame.bones[start..end.min(start + MAX_BONES)];
                        self.scratch.extend_from_slice(bytemuck::cast_slice(matrices));
                        last = Some((range.clone(), offset as u32));
                        offset as u32
                    }
                },
            };
            self.bone_offsets.push(offset);
        }
        // The shader may read a whole set from the last offset on.
        let padded = self.scratch.len().next_multiple_of(self.align as usize) + BONES_SIZE as usize;
        self.scratch.resize(padded, 0);
        if self.bones.write(&self.scratch, device, queue) {
            self.bones_group = None;
        }

        if self.frame_group.is_none()
            && let Some(draws) = &self.draws.buffer
        {
            let layout = cache.get_bind_group_layout(&self.frame_layout);
            self.frame_group = Some(device.create_bind_group(
                "model frame",
                &layout,
                &[
                    BindGroupEntry { binding: 0, resource: frame_buffer.as_entire_binding() },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::Buffer(BufferBinding {
                            buffer: draws,
                            offset: 0,
                            size: NonZeroU64::new(DRAW_SIZE),
                        }),
                    },
                ],
            ));
        }
        if self.bones_group.is_none()
            && let Some(bones) = &self.bones.buffer
        {
            let layout = cache.get_bind_group_layout(&self.bones_layout);
            self.bones_group = Some(device.create_bind_group(
                "model bones",
                &layout,
                &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::Buffer(BufferBinding {
                        buffer: bones,
                        offset: 0,
                        size: NonZeroU64::new(BONES_SIZE),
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
    pub fn warm(&mut self, cache: &PipelineCache, tiles: &Tiles, images: &Images) -> bool {
        let Some(key) = WARM.into_iter().find(|key| !self.pipelines.contains_key(key)) else {
            return false;
        };
        let id = cache.queue_render_pipeline(self.descriptor(key, tiles, images));
        self.pipelines.insert(key, id);
        true
    }

    /// Draws what belongs to one stage of the frame.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_stage<'a>(
        &'a self,
        stage: Stage,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
        tiles: &'a Tiles,
        images: &'a Images,
        meshes: &'a Meshes,
        stats: &mut RenderStats,
    ) {
        let order = match stage {
            Stage::Solid => &self.solid,
            Stage::Blended => &self.blended,
            Stage::Hand => &self.hand,
            _ => return,
        };
        let (Some(frame_group), Some(bones_group)) = (&self.frame_group, &self.bones_group) else {
            return;
        };
        for &i in order {
            let draw = &self.frame.draws[i as usize];
            let Some(mesh) = meshes.get(draw.mesh) else {
                continue;
            };
            // Never draw past the end of a buffer: that is an error for the whole frame.
            if draw.indices.is_empty() || draw.indices.end > mesh.index_count {
                continue;
            }
            let key = PipeKey::of(draw);
            let Some(pipeline) =
                self.pipelines.get(&key).and_then(|id| cache.get_render_pipeline(*id))
            else {
                continue;
            };
            let texture = match draw.texture {
                ModelTexture::Image { id, linear, repeat } => {
                    if mesh.layout != MeshLayout::Model {
                        continue;
                    }
                    images.group_with(id, linear, repeat)
                }
                ModelTexture::Tiles { array, clamp_u, clamp_v } => {
                    if mesh.layout != MeshLayout::Node {
                        continue;
                    }
                    tiles.group((array, clamp_u, clamp_v))
                }
            };
            let Some(texture) = texture else {
                continue;
            };
            pass.set_render_pipeline(pipeline);
            pass.set_bind_group(0, frame_group, &[i * self.stride]);
            pass.set_bind_group(1, texture, &[]);
            if !key.tiles {
                pass.set_bind_group(2, bones_group, &[self.bone_offsets[i as usize]]);
            }
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_index_buffer(mesh.indices.slice(..), IndexFormat::Uint32);
            pass.draw_indexed(draw.indices.clone(), 0, 0..1);
            stats.draw_calls += 1;
            stats.model_draw_calls += 1;
            stats.triangles += draw.indices.len() as u32 / 3;
        }
    }
}
