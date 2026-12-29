//! The last step of a frame: the finished picture goes to the window.
use bevy::asset::Handle;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::RenderDevice;
use bevy::shader::Shader;

pub struct Present {
    shader: Handle<Shader>,
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    /// One pipeline per format of the window's texture; there is only ever one in practice.
    pipelines: HashMap<TextureFormat, CachedRenderPipelineId>,
    /// The bind group for the picture, and the view it was made for.
    group: Option<(TextureViewId, BindGroup)>,
}

impl Present {
    pub fn new(device: &RenderDevice, shader: Handle<Shader>) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "present",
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
        Present {
            shader,
            layout,
            // The picture has the size of the window, so no filtering happens.
            sampler: device.create_sampler(&SamplerDescriptor::default()),
            pipelines: HashMap::default(),
            group: None,
        }
    }

    pub fn prepare(
        &mut self,
        picture: &TextureView,
        format: TextureFormat,
        device: &RenderDevice,
        cache: &PipelineCache,
    ) {
        if !self.pipelines.contains_key(&format) {
            let mut shader_defs = Vec::new();
            if format.is_srgb() {
                shader_defs.push("DECODE_SRGB".into());
            }
            let id = cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("present".into()),
                layout: vec![self.layout.clone()],
                vertex: VertexState { shader: self.shader.clone(), ..default() },
                fragment: Some(FragmentState {
                    shader: self.shader.clone(),
                    shader_defs,
                    targets: vec![Some(ColorTargetState {
                        format,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            });
            self.pipelines.insert(format, id);
        }
        if self.group.as_ref().is_none_or(|(id, _)| *id != picture.id()) {
            let layout = cache.get_bind_group_layout(&self.layout);
            let group = device.create_bind_group(
                "present",
                &layout,
                &[
                    BindGroupEntry { binding: 0, resource: BindingResource::TextureView(picture) },
                    BindGroupEntry { binding: 1, resource: BindingResource::Sampler(&self.sampler) },
                ],
            );
            self.group = Some((picture.id(), group));
        }
    }

    /// False when the pipeline is not ready yet; the window then keeps what it shows.
    pub fn ready(&self, format: TextureFormat, cache: &PipelineCache) -> bool {
        self.pipelines.get(&format).is_some_and(|id| cache.get_render_pipeline(*id).is_some())
            && self.group.is_some()
    }

    pub fn draw<'a>(
        &'a self,
        format: TextureFormat,
        pass: &mut TrackedRenderPass<'a>,
        cache: &'a PipelineCache,
    ) {
        let (Some(pipeline), Some((_, group))) = (
            self.pipelines.get(&format).and_then(|id| cache.get_render_pipeline(*id)),
            &self.group,
        ) else {
            return;
        };
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}
