//! Map blocks on the GPU: the pages of [`crate::pages`], and the draw calls for them.
use super::tiles::Tiles;
use super::ui::Images;
use super::{DEPTH_FORMAT, GL_ALPHA, PICTURE_FORMAT};
use crate::gpu::{FrameParams, IndexWrite, PartWrite, RenderStats};
use crate::pages::{DrawPlan, DrawRun, PageOp};
use bevy::asset::Handle;
use bevy::mesh::VertexBufferLayout;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::shader::{Shader, ShaderDefVal};
use glam::{I16Vec3, IVec3, Vec3, Vec4};
use ruanti_types::BS;
use ruanti_worker::pack::{PartKey, Pass, VERTEX_SIZE, region_origin_nodes};
use std::num::NonZeroU64;

/// Bytes of the `Frame` struct in the shader.
const FRAME_SIZE: u64 = 176;
/// Bytes of the `Region` struct in the shader.
const REGION_SIZE: u64 = 16;

struct Page {
    vertices: Buffer,
    indices: Buffer,
    /// In vertices and indices.
    vertex_capacity: u32,
    index_capacity: u32,
    region: I16Vec3,
    key: PartKey,
}

/// Everything that needs its own pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PipeKey {
    pass: Pass,
    cull: bool,
    offset: bool,
    crack: bool,
}

impl PipeKey {
    fn of(key: &PartKey) -> Self {
        PipeKey {
            pass: key.pass,
            cull: key.backface_culling,
            offset: key.polygon_offset,
            crack: key.crack > 0,
        }
    }
}

/// One pipeline for each program the map's shader can become. The driver links a program
/// when its first pipeline is made, and the page stands still for that long, so these are
/// asked for while the loading screen is up. Pipelines that differ from one of them only in
/// culling or depth offset use the same program and cost nothing later.
const WARM: [PipeKey; 6] = {
    const fn key(pass: Pass, crack: bool) -> PipeKey {
        PipeKey { pass, cull: true, offset: false, crack }
    }
    [
        key(Pass::Opaque, false),
        key(Pass::Clip, false),
        key(Pass::Blend, false),
        key(Pass::Opaque, true),
        key(Pass::Clip, true),
        key(Pass::Blend, true),
    ]
};

/// The six planes of the view, pointing inwards.
struct ViewPlanes([Vec4; 6]);

impl ViewPlanes {
    fn new(view_proj: &Mat4) -> Self {
        let (r0, r1, r2, r3) = (view_proj.row(0), view_proj.row(1), view_proj.row(2), view_proj.row(3));
        // Depth runs from 0 to 1, so the near plane is the third row alone.
        let planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2];
        ViewPlanes(planes.map(|p| {
            let len = p.truncate().length();
            if len > 0.0 { p / len } else { p }
        }))
    }

    fn culls(&self, center: Vec3, radius: f32) -> bool {
        self.0.iter().any(|p| p.truncate().dot(center) + p.w < -radius)
    }
}

pub struct NodeRenderer {
    pages: Vec<Option<Page>>,
    pub plan: DrawPlan,
    shader: Handle<Shader>,
    frame_layout: BindGroupLayoutDescriptor,
    pipelines: HashMap<PipeKey, CachedRenderPipelineId>,
    frame_buffer: Buffer,
    /// One `Region` per page id, spaced as dynamic offsets must be.
    region_buffer: Buffer,
    region_capacity: u32,
    region_stride: u32,
    frame_group: Option<BindGroup>,
    /// The camera offset the region buffer was written for.
    region_offset: Option<IVec3>,
    buffer_bytes: u64,
}

fn vertex_bytes(vertices: u32) -> u64 {
    vertices as u64 * VERTEX_SIZE as u64
}

fn index_bytes(indices: u32) -> u64 {
    indices as u64 * 2
}

impl NodeRenderer {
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
            "nodes frame",
            &[uniform(0, both, false, FRAME_SIZE), uniform(1, both, true, REGION_SIZE)],
        );
        let frame_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("nodes frame"),
            size: FRAME_SIZE,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let region_stride = device.limits().min_uniform_buffer_offset_alignment.max(REGION_SIZE as u32);
        let region_capacity = 64;
        NodeRenderer {
            pages: Vec::new(),
            plan: DrawPlan::default(),
            shader,
            frame_layout,
            pipelines: HashMap::default(),
            frame_buffer,
            region_buffer: Self::make_region_buffer(device, region_capacity, region_stride),
            region_capacity,
            region_stride,
            frame_group: None,
            region_offset: None,
            buffer_bytes: 0,
        }
    }

    fn make_region_buffer(device: &RenderDevice, capacity: u32, stride: u32) -> Buffer {
        device.create_buffer(&BufferDescriptor {
            label: Some("nodes regions"),
            size: capacity as u64 * stride as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn make_page_buffers(device: &RenderDevice, vertices: u32, indices: u32) -> (Buffer, Buffer) {
        // Both are copied from when the page grows.
        let vertex = device.create_buffer(&BufferDescriptor {
            label: Some("page vertices"),
            size: vertex_bytes(vertices),
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let index = device.create_buffer(&BufferDescriptor {
            label: Some("page indices"),
            size: index_bytes(indices).next_multiple_of(4),
            usage: BufferUsages::INDEX | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        (vertex, index)
    }

    fn region_entry(page: &Page, offset: IVec3) -> [f32; 4] {
        let origin = (region_origin_nodes(page.region) - offset).as_vec3() * BS;
        [origin.x, origin.y, origin.z, page.key.crack as f32]
    }

    pub fn apply_page(&mut self, op: PageOp, device: &RenderDevice, queue: &RenderQueue) {
        match op {
            PageOp::Create { page, region, key, vertices, indices } => {
                let (vertex, index) = Self::make_page_buffers(device, vertices, indices);
                self.buffer_bytes += vertex_bytes(vertices) + index_bytes(indices);
                let id = page as usize;
                if self.pages.len() <= id {
                    self.pages.resize_with(id + 1, || None);
                }
                let new = Page {
                    vertices: vertex,
                    indices: index,
                    vertex_capacity: vertices,
                    index_capacity: indices,
                    region,
                    key,
                };
                if page >= self.region_capacity {
                    // The table of regions is too short: a longer one is written in full
                    // before the next draw.
                    self.region_capacity = (page + 1).next_power_of_two();
                    self.region_buffer =
                        Self::make_region_buffer(device, self.region_capacity, self.region_stride);
                    self.frame_group = None;
                    self.region_offset = None;
                } else if let Some(offset) = self.region_offset {
                    let entry = Self::region_entry(&new, offset);
                    queue.write_buffer(
                        &self.region_buffer,
                        page as u64 * self.region_stride as u64,
                        bytemuck::cast_slice(&entry),
                    );
                }
                self.pages[id] = Some(new);
            }
            PageOp::Grow { page, vertices, indices, vertex_ranges, index_ranges } => {
                let Some(Some(old)) = self.pages.get_mut(page as usize) else {
                    return;
                };
                let (vertex, index) = Self::make_page_buffers(device, vertices, indices);
                let mut encoder = device
                    .create_command_encoder(&CommandEncoderDescriptor { label: Some("page grows") });
                for (start, len) in vertex_ranges {
                    let (at, size) = (vertex_bytes(start), vertex_bytes(len));
                    encoder.copy_buffer_to_buffer(&old.vertices, at, &vertex, at, size);
                }
                for (start, len) in index_ranges {
                    let (at, size) = (index_bytes(start), index_bytes(len).next_multiple_of(4));
                    encoder.copy_buffer_to_buffer(&old.indices, at, &index, at, size);
                }
                // The copy has to happen now, in the order of the commands. Writes wait for
                // the next submit and are carried out before the commands of that submit: at
                // the end of the frame the copy would come after every write of the frame,
                // and would put old bytes over a part that was written anew after the page
                // grew (a block meshed again, or triangles in a new order).
                queue.submit([encoder.finish()]);
                self.buffer_bytes += vertex_bytes(vertices) + index_bytes(indices);
                self.buffer_bytes -=
                    vertex_bytes(old.vertex_capacity) + index_bytes(old.index_capacity);
                old.vertices = vertex;
                old.indices = index;
                old.vertex_capacity = vertices;
                old.index_capacity = indices;
            }
            PageOp::Clear { page, index_start, index_count } => {
                const ZEROS: [u8; 4096] = [0; 4096];
                let Some(Some(old)) = self.pages.get(page as usize) else {
                    return;
                };
                let end = index_bytes(index_start + index_count).next_multiple_of(4);
                if end > index_bytes(old.index_capacity).next_multiple_of(4) {
                    return;
                }
                let mut at = index_bytes(index_start);
                while at < end {
                    let len = (end - at).min(ZEROS.len() as u64);
                    queue.write_buffer(&old.indices, at, &ZEROS[..len as usize]);
                    at += len;
                }
            }
            PageOp::Destroy { page } => {
                if let Some(Some(old)) = self.pages.get_mut(page as usize).map(Option::take) {
                    self.buffer_bytes -=
                        vertex_bytes(old.vertex_capacity) + index_bytes(old.index_capacity);
                }
            }
        }
    }

    /// Another order for triangles that are on the GPU.
    pub fn apply_indices(
        &mut self,
        data: &[u8],
        writes: &[IndexWrite],
        queue: &RenderQueue,
        stats: &mut RenderStats,
    ) {
        for w in writes {
            let Some(Some(page)) = self.pages.get(w.page as usize) else {
                continue;
            };
            let Some(indices) = data.get(w.indices.clone()) else {
                continue;
            };
            let at = index_bytes(w.index_start);
            // As for a block: a write past the end, or one that is not whole words, would
            // take the frame with it.
            if !indices.len().is_multiple_of(4)
                || at + indices.len() as u64 > index_bytes(page.index_capacity).next_multiple_of(4)
            {
                continue;
            }
            queue.write_buffer(&page.indices, at, indices);
            stats.uploaded_bytes += indices.len() as u64;
        }
    }

    pub fn apply_block(
        &mut self,
        data: &[u8],
        writes: &[PartWrite],
        queue: &RenderQueue,
        stats: &mut RenderStats,
    ) {
        for w in writes {
            let Some(Some(page)) = self.pages.get(w.page as usize) else {
                continue;
            };
            let (Some(vertices), Some(indices)) =
                (data.get(w.vertices.clone()), data.get(w.indices.clone()))
            else {
                continue;
            };
            let (v_at, i_at) = (vertex_bytes(w.vertex_start), index_bytes(w.index_start));
            // A write past the end would be a validation error that takes the frame with it.
            if v_at + vertices.len() as u64 > vertex_bytes(page.vertex_capacity)
                || i_at + indices.len() as u64 > index_bytes(page.index_capacity).next_multiple_of(4)
            {
                continue;
            }
            queue.write_buffer(&page.vertices, v_at, vertices);
            queue.write_buffer(&page.indices, i_at, indices);
            stats.uploaded_bytes += (vertices.len() + indices.len()) as u64;
        }
    }

    fn descriptor(&self, key: PipeKey, tiles: &Tiles, images: &Images) -> RenderPipelineDescriptor {
        let mut defs: Vec<ShaderDefVal> = Vec::new();
        match key.pass {
            Pass::Opaque => {}
            Pass::Clip => defs.push("DISCARD_HALF".into()),
            Pass::Blend => defs.push("DISCARD_ZERO".into()),
        }
        let mut layout = vec![self.frame_layout.clone(), tiles.layout.clone()];
        if key.crack {
            defs.push("CRACK".into());
            layout.push(images.layout.clone());
        }
        let attribute = |format, offset, shader_location| VertexAttribute {
            format,
            offset,
            shader_location,
        };
        RenderPipelineDescriptor {
            label: Some("nodes".into()),
            layout,
            vertex: VertexState {
                shader: self.shader.clone(),
                shader_defs: defs.clone(),
                buffers: vec![VertexBufferLayout {
                    array_stride: VERTEX_SIZE as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: vec![
                        attribute(VertexFormat::Float32x3, 0, 0),
                        attribute(VertexFormat::Float32x2, 12, 1),
                        attribute(VertexFormat::Unorm8x4, 20, 2),
                        attribute(VertexFormat::Uint32, 24, 3),
                        attribute(VertexFormat::Sint8x4, 28, 4),
                    ],
                }],
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs: defs,
                targets: vec![Some(ColorTargetState {
                    format: PICTURE_FORMAT,
                    blend: (key.pass == Pass::Blend).then_some(GL_ALPHA),
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            primitive: PrimitiveState {
                // Luanti's meshes are clockwise, see `coords`.
                front_face: FrontFace::Cw,
                cull_mode: key.cull.then_some(Face::Back),
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH_FORMAT,
                // Blended things are drawn back to front and must not hide each other.
                depth_write_enabled: Some(key.pass != Pass::Blend),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: default(),
                // An overlay lies on the same face as its base layer and must win. Luanti
                // moves the base away by (1, 1); the meshes here flag the overlay instead, so
                // that one comes nearer by the same amount. The picture is the same.
                bias: DepthBiasState {
                    constant: if key.offset { -1 } else { 0 },
                    slope_scale: if key.offset { -1.0 } else { 0.0 },
                    clamp: 0.0,
                },
            }),
            ..default()
        }
    }

    /// Gets everything ready that the draw calls of this frame borrow.
    pub fn prepare(
        &mut self,
        frame: &FrameParams,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
        tiles: &mut Tiles,
        images: &Images,
    ) {
        let mut data = [0.0f32; 44];
        data[..16].copy_from_slice(&frame.view_proj.to_cols_array());
        data[16..20].copy_from_slice(&[frame.eye.x, frame.eye.y, frame.eye.z, frame.animation_timer]);
        let offset = frame.camera_offset.as_vec3() * BS;
        data[20..24].copy_from_slice(&[offset.x, offset.y, offset.z, frame.animation_time]);
        let day = frame.day_light;
        data[24..28].copy_from_slice(&[day.x, day.y, day.z, frame.fog_distance]);
        data[28..32].copy_from_slice(&frame.fog_color);
        data[32..36].copy_from_slice(&[frame.fog_shading, frame.crack_level, frame.crack_frames, 0.0]);
        let on = |b: bool| if b { 1.0 } else { 0.0 };
        data[36..40].copy_from_slice(&[on(frame.waving[0]), on(frame.waving[1]), on(frame.waving[2]), 0.0]);
        data[40..44].copy_from_slice(&[frame.wave[0], frame.wave[1], frame.wave[2], 0.0]);
        queue.write_buffer(&self.frame_buffer, 0, bytemuck::cast_slice(&data));

        // Regions are stored relative to the camera offset, which moves in rare, large steps.
        if self.region_offset != Some(frame.camera_offset) {
            let stride = self.region_stride as usize;
            let mut table = vec![0u8; self.region_capacity as usize * stride];
            for (id, page) in self.pages.iter().enumerate() {
                if let Some(page) = page {
                    let entry = Self::region_entry(page, frame.camera_offset);
                    table[id * stride..id * stride + 16].copy_from_slice(bytemuck::cast_slice(&entry));
                }
            }
            queue.write_buffer(&self.region_buffer, 0, &table);
            self.region_offset = Some(frame.camera_offset);
        }
        if self.frame_group.is_none() {
            let layout = cache.get_bind_group_layout(&self.frame_layout);
            self.frame_group = Some(device.create_bind_group(
                "nodes frame",
                &layout,
                &[
                    BindGroupEntry { binding: 0, resource: self.frame_buffer.as_entire_binding() },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::Buffer(BufferBinding {
                            buffer: &self.region_buffer,
                            offset: 0,
                            size: NonZeroU64::new(REGION_SIZE),
                        }),
                    },
                ],
            ));
        }

        let mut wanted: HashSet<(u16, bool, bool)> = HashSet::default();
        for page in self.pages.iter().flatten() {
            let key = PipeKey::of(&page.key);
            if !self.pipelines.contains_key(&key) {
                let id = cache.queue_render_pipeline(self.descriptor(key, tiles, images));
                self.pipelines.insert(key, id);
            }
            wanted.insert((page.key.array, page.key.clamp_u, page.key.clamp_v));
        }
        tiles.prepare(wanted.into_iter(), device, cache);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_runs<'a>(
        &'a self,
        runs: impl Iterator<Item = &'a DrawRun>,
        planes: &ViewPlanes,
        frame: &FrameParams,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
        tiles: &'a Tiles,
        images: &'a Images,
        stats: &mut RenderStats,
    ) {
        let Some(frame_group) = &self.frame_group else {
            return;
        };
        let offset = frame.camera_offset;
        let mut bound_page = u32::MAX;
        let mut usable = false;
        for run in runs {
            let Some(Some(page)) = self.pages.get(run.page as usize) else {
                continue;
            };
            // A plan can be a frame older than the pages; never draw past a buffer's end.
            if run.index_start + run.index_count > page.index_capacity {
                continue;
            }
            let origin = (region_origin_nodes(page.region) - offset).as_vec3() * BS;
            if planes.culls(origin + run.center, run.radius) {
                stats.culled_runs += 1;
                continue;
            }
            if bound_page != run.page {
                bound_page = run.page;
                usable = false;
                let key = PipeKey::of(&page.key);
                let Some(pipeline) =
                    self.pipelines.get(&key).and_then(|id| cache.get_render_pipeline(*id))
                else {
                    continue;
                };
                let Some(tile_group) =
                    tiles.group((page.key.array, page.key.clamp_u, page.key.clamp_v))
                else {
                    continue;
                };
                pass.set_render_pipeline(pipeline);
                pass.set_bind_group(0, frame_group, &[run.page * self.region_stride]);
                pass.set_bind_group(1, tile_group, &[]);
                if key.crack {
                    let Some(crack) = images.group(frame.crack_image, false) else {
                        continue;
                    };
                    pass.set_bind_group(2, crack, &[]);
                }
                pass.set_vertex_buffer(0, page.vertices.slice(..));
                pass.set_index_buffer(page.indices.slice(..), IndexFormat::Uint16);
                usable = true;
            }
            if usable {
                pass.draw_indexed(run.index_start..run.index_start + run.index_count, 0, 0..1);
                stats.draw_calls += 1;
                stats.triangles += run.index_count / 3;
            }
        }
    }

    /// Pipelines that are still being compiled; what uses them is not drawn yet. Those of
    /// `WARM` that nobody asked for yet count too.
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

    /// The map shader's `Frame`, which the shader for objects reads too.
    pub fn frame_buffer(&self) -> &Buffer {
        &self.frame_buffer
    }

    /// The solid faces of the map, front to back as far as the plan's order goes.
    pub fn draw_solid<'a>(
        &'a self,
        frame: &FrameParams,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
        tiles: &'a Tiles,
        images: &'a Images,
        stats: &mut RenderStats,
    ) {
        let planes = ViewPlanes::new(&frame.view_proj);
        self.draw_runs(self.plan.solid.iter(), &planes, frame, pass, cache, tiles, images, stats);
        stats.pages = self.pages.iter().flatten().count() as u32;
        stats.buffer_bytes = self.buffer_bytes;
    }

    /// The faces one can see through, back to front. They come after everything solid.
    pub fn draw_blend<'a>(
        &'a self,
        frame: &FrameParams,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
        tiles: &'a Tiles,
        images: &'a Images,
        stats: &mut RenderStats,
    ) {
        let planes = ViewPlanes::new(&frame.view_proj);
        self.draw_runs(self.plan.blend.iter(), &planes, frame, pass, cache, tiles, images, stats);
    }
}
