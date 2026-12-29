//! Changes the colours of the finished world before the hand and the 2D layer are drawn.
use super::PICTURE_FORMAT;
use bevy::asset::Handle;
use bevy::prelude::*;
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::shader::Shader;

pub struct Grade {
    shader: Handle<Shader>,
    picture_layout: BindGroupLayoutDescriptor,
    grade_layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    buffer: Buffer,
    pipeline: Option<CachedRenderPipelineId>,
    /// The bind group for the picture to read, and the view it was made for.
    picture_group: Option<(TextureViewId, BindGroup)>,
    grade_group: Option<BindGroup>,
}

impl Grade {
    pub fn new(device: &RenderDevice, shader: Handle<Shader>) -> Self {
        let picture_layout = BindGroupLayoutDescriptor::new(
            "grade picture",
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
        let grade_layout = BindGroupLayoutDescriptor::new(
            "grade",
            &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        );
        Grade {
            shader,
            picture_layout,
            grade_layout,
            sampler: device.create_sampler(&SamplerDescriptor::default()),
            buffer: device.create_buffer(&BufferDescriptor {
                label: Some("grade"),
                size: 16,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            pipeline: None,
            picture_group: None,
            grade_group: None,
        }
    }

    fn pipeline(&mut self, cache: &PipelineCache) -> CachedRenderPipelineId {
        *self.pipeline.get_or_insert_with(|| {
            cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("grade".into()),
                layout: vec![self.picture_layout.clone(), self.grade_layout.clone()],
                vertex: VertexState { shader: self.shader.clone(), ..default() },
                fragment: Some(FragmentState {
                    shader: self.shader.clone(),
                    targets: vec![Some(ColorTargetState {
                        format: PICTURE_FORMAT,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            })
        })
    }

    /// Asks for the pipeline before a server changes the colours, so that the page does not
    /// stand still at that moment. Says whether that was news.
    pub fn warm(&mut self, cache: &PipelineCache) -> bool {
        let news = self.pipeline.is_none();
        self.pipeline(cache);
        news
    }

    /// One while the pipeline is not asked for or still being compiled.
    pub fn waiting_pipelines(&self, cache: &PipelineCache) -> u32 {
        self.pipeline.is_none_or(|id| super::is_waiting(cache, id)) as u32
    }

    /// Gets ready to read `picture`. Says whether the step can be drawn in this frame.
    pub fn prepare(
        &mut self,
        saturation: f32,
        picture: &TextureView,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
    ) -> bool {
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&[saturation, 0.0, 0.0, 0.0]));
        let pipeline = self.pipeline(cache);
        if self.picture_group.as_ref().is_none_or(|(id, _)| *id != picture.id()) {
            let layout = cache.get_bind_group_layout(&self.picture_layout);
            let group = device.create_bind_group(
                "grade picture",
                &layout,
                &[
                    BindGroupEntry { binding: 0, resource: BindingResource::TextureView(picture) },
                    BindGroupEntry { binding: 1, resource: BindingResource::Sampler(&self.sampler) },
                ],
            );
            self.picture_group = Some((picture.id(), group));
        }
        if self.grade_group.is_none() {
            let layout = cache.get_bind_group_layout(&self.grade_layout);
            self.grade_group = Some(device.create_bind_group(
                "grade",
                &layout,
                &[BindGroupEntry { binding: 0, resource: self.buffer.as_entire_binding() }],
            ));
        }
        cache.get_render_pipeline(pipeline).is_some()
    }

    pub fn draw<'a>(&'a self, pass: &mut TrackedRenderPass<'a>, cache: &'a PipelineCache) {
        let (Some(pipeline), Some((_, picture)), Some(grade)) = (
            self.pipeline.and_then(|id| cache.get_render_pipeline(id)),
            &self.picture_group,
            &self.grade_group,
        ) else {
            return;
        };
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, picture, &[]);
        pass.set_bind_group(1, grade, &[]);
        pass.draw(0..3, 0..1);
    }
}
