//! Drawing. One system does a whole frame: it carries out the commands the game queued,
//! draws the map into a picture, the 2D layer on top, and copies the picture to the window.
//!
//! Bevy's own render passes are not used. They are built for lit scenes with a tone curve at
//! the end; Luanti's colours are final as they leave the node shader, and the map has its own
//! way of batching. What Bevy does give us: the window's surface, the pipeline cache with its
//! WESL preprocessor, and the schedule that runs this system at the right moment.
//!
//! The picture holds display values in a plain 8 bit format, so blending works on the same
//! numbers as in Luanti. The window's texture is an sRGB one, which would re-encode what is
//! written to it; the last step undoes that in advance.
//!
//! The picture is a texture of our own. The one that Bevy keeps for each camera cannot have
//! this format on WebGL 2: Bevy asks for a second way to read it, which WebGL 2 lacks.
mod fx;
mod grade;
mod meshes;
mod models;
mod nodes;
mod present;
mod tiles;
mod ui;

use crate::gpu::{Gpu, GpuCmd, GpuLimits, RenderStats, Stage, WHITE_IMAGE};
use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::render::camera::{CameraRenderGraph, ExtractedCamera};
use bevy::render::render_phase::TrackedRenderPass;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue};
use bevy::render::view::{Msaa, ViewTarget};
use bevy::render::{RenderApp, RenderStartup};
use glam::UVec2;

/// The format of the picture that everything is drawn into.
pub const PICTURE_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
pub const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth24Plus;

/// Mixing by alpha as OpenGL's `glBlendFunc(SRC_ALPHA, ONE_MINUS_SRC_ALPHA)` does it, with
/// the same factors for the alpha that is left behind. Luanti blends so, and some of its
/// particle modes read that alpha back.
pub const GL_ALPHA: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::SrcAlpha,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    },
    alpha: BlendComponent {
        src_factor: BlendFactor::SrcAlpha,
        dst_factor: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOperation::Add,
    },
};

/// Names the camera's render schedule. Nothing runs it: [`draw_frame`] does the work for the
/// one camera there is. Bevy wants every camera to name one.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct RuantiView;

/// Marks the camera entity. It exists so that Bevy gets a texture from the window each frame
/// and presents it; where the game's camera looks is in `FrameParams`.
#[derive(Component)]
pub struct WindowCamera;

pub struct RenderPlugin;

impl Plugin for RenderPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "nodes.wesl");
        embedded_asset!(app, "ui.wesl");
        embedded_asset!(app, "present.wesl");
        embedded_asset!(app, "fx.wesl");
        embedded_asset!(app, "models.wesl");
        embedded_asset!(app, "grade.wesl");
        app.init_resource::<Gpu>().add_systems(Startup, spawn_camera);
        let gpu = app.world().resource::<Gpu>().clone();
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(gpu)
            .add_systems(RenderStartup, init_renderer)
            .add_systems(RenderGraph, draw_frame.in_set(RenderGraphSystems::Render));
    }
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn((
        WindowCamera,
        Camera::default(),
        Projection::default(),
        CameraRenderGraph::new(RuantiView),
        Msaa::Off,
    ));
}

/// What a frame is drawn into, in the size of the window.
struct Targets {
    picture: TextureView,
    /// A second picture, for when the colours of the world are changed on the way: that
    /// step reads the first and writes this one. Made when it is first needed.
    graded: Option<TextureView>,
    depth: TextureView,
    size: UVec2,
}

impl Targets {
    fn texture(
        device: &RenderDevice,
        size: UVec2,
        label: &'static str,
        format: TextureFormat,
        usage: TextureUsages,
    ) -> TextureView {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        texture.create_view(&TextureViewDescriptor::default())
    }

    fn picture(device: &RenderDevice, size: UVec2, label: &'static str) -> TextureView {
        let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        Self::texture(device, size, label, PICTURE_FORMAT, usage)
    }

    fn new(device: &RenderDevice, size: UVec2) -> Self {
        Targets {
            picture: Self::picture(device, size, "picture"),
            graded: None,
            depth: Self::texture(device, size, "depth", DEPTH_FORMAT, TextureUsages::RENDER_ATTACHMENT),
            size,
        }
    }
}

#[derive(Resource)]
struct Renderer {
    nodes: nodes::NodeRenderer,
    tiles: tiles::Tiles,
    images: ui::Images,
    meshes: meshes::Meshes,
    fx: fx::FxRenderer,
    models: models::ModelRenderer,
    grade: grade::Grade,
    ui: ui::UiRenderer,
    present: present::Present,
    targets: Option<Targets>,
    /// The white image exists; made on the first frame because it needs the pipeline cache.
    white: bool,
}

fn init_renderer(
    mut commands: Commands,
    device: Res<RenderDevice>,
    asset_server: Res<AssetServer>,
    gpu: Res<Gpu>,
) {
    let tiles = tiles::Tiles::new(&device);
    let images = ui::Images::new(&device);
    {
        let mut inbox = gpu.lock();
        inbox.limits = Some(GpuLimits {
            array_layers: tiles.max_layers(),
            texture_size: images.max_size(),
        });
        // Buffers and textures of an earlier device are gone; the game sends everything again
        // when it sees a new epoch.
        inbox.epoch += 1;
        inbox.cmds.clear();
        inbox.plan = None;
        inbox.ui = None;
        inbox.fx = None;
        inbox.models = None;
    }
    let server = asset_server.as_ref();
    commands.insert_resource(Renderer {
        nodes: nodes::NodeRenderer::new(&device, load_embedded_asset!(server, "nodes.wesl")),
        tiles,
        images,
        meshes: meshes::Meshes::default(),
        fx: fx::FxRenderer::new(&device, load_embedded_asset!(server, "fx.wesl")),
        models: models::ModelRenderer::new(&device, load_embedded_asset!(server, "models.wesl")),
        grade: grade::Grade::new(&device, load_embedded_asset!(server, "grade.wesl")),
        ui: ui::UiRenderer::new(&device, load_embedded_asset!(server, "ui.wesl")),
        present: present::Present::new(&device, load_embedded_asset!(server, "present.wesl")),
        targets: None,
        white: false,
    });
}

/// Whether a pipeline is still on its way. One that failed is not: waiting for it would never
/// end, and what it draws stays away in any case.
fn is_waiting(cache: &PipelineCache, id: CachedRenderPipelineId) -> bool {
    matches!(
        cache.get_render_pipeline_state(id),
        CachedPipelineState::Queued | CachedPipelineState::Creating(_)
    )
}

fn draw_frame(
    gpu: Res<Gpu>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    renderer: Option<ResMut<Renderer>>,
    views: Query<(&ExtractedCamera, &ViewTarget)>,
) {
    let Some(mut renderer) = renderer else {
        return;
    };
    let Renderer { nodes, tiles, images, meshes, fx, models, grade, ui, present, targets, white } =
        &mut *renderer;
    let (cmds, frame, plan, ui_frame, fx_frame, model_frame) = {
        let mut inbox = gpu.lock();
        (
            std::mem::take(&mut inbox.cmds),
            inbox.frame.clone(),
            inbox.plan.take(),
            inbox.ui.take(),
            inbox.fx.take(),
            inbox.models.take(),
        )
    };
    let mut stats = RenderStats::default();
    let mut encoder =
        device.create_command_encoder(&CommandEncoderDescriptor { label: Some("frame") });

    if !*white {
        images.set(WHITE_IMAGE, UVec2::ONE, &[255; 4], &device, &queue, &cache, &mut stats);
        *white = true;
    }
    tiles.set_filter(frame.filter);
    for cmd in cmds {
        match cmd {
            GpuCmd::Page(op) => nodes.apply_page(op, &device, &queue),
            GpuCmd::Block { data, writes } => nodes.apply_block(&data, &writes, &queue, &mut stats),
            GpuCmd::Indices { data, writes } => {
                nodes.apply_indices(&data, &writes, &queue, &mut stats);
            }
            GpuCmd::Tiles { layers, totals } => {
                tiles.apply(layers, &totals, &device, &queue, &mut encoder, &mut stats);
            }
            GpuCmd::ResetTiles => tiles.reset(),
            GpuCmd::Image { id, size, rgba } => {
                images.set(id, size, &rgba, &device, &queue, &cache, &mut stats);
            }
            GpuCmd::ImagePart { id, origin, size, rgba } => {
                images.write(id, origin, size, &rgba, &queue, &mut stats);
            }
            GpuCmd::DropImage { id } => images.remove(id),
            GpuCmd::Mesh { id, layout, vertices, indices } => {
                meshes.set(id, layout, &vertices, &indices, &device, &mut stats);
            }
            GpuCmd::DropMesh { id } => meshes.remove(id),
        }
    }
    if let Some(plan) = plan {
        nodes.plan = plan;
    }
    if let Some(ui_frame) = ui_frame {
        ui.set_frame(ui_frame, &device, &queue, &mut stats);
    }
    if let Some(fx_frame) = fx_frame {
        fx.set_frame(fx_frame, &device, &queue, &mut stats);
    }
    if let Some(model_frame) = model_frame {
        models.set_frame(model_frame);
    }

    // Without a window to draw to (the tab is hidden, or has no size yet) the commands above
    // must still reach the GPU, or the buffers would fall behind what the game believes.
    let target = views.iter().find_map(|(camera, target)| {
        let size = camera.physical_target_size?;
        (size.x > 0 && size.y > 0).then_some((size, target))
    });
    let Some((size, target)) = target else {
        queue.submit([encoder.finish()]);
        gpu.lock().stats = stats;
        return;
    };
    stats.width = size.x;
    stats.height = size.y;

    if targets.as_ref().is_some_and(|t| t.size != size) {
        *targets = None;
    }
    let targets = targets.get_or_insert_with(|| Targets::new(&device, size));
    // The colours of the world are changed in a step of its own, which needs a second
    // picture to write to. Most servers leave the colours alone.
    let wants_grade = (frame.saturation - 1.0).abs() > 1e-3;
    if wants_grade && targets.graded.is_none() {
        targets.graded = Some(Targets::picture(&device, size, "graded"));
    }
    let Targets { picture, graded, depth, .. } = &*targets;
    // Until the step can be drawn the colours stay as they are.
    let graded = graded.as_ref().filter(|_| {
        wants_grade && grade.prepare(frame.saturation, picture, &device, &queue, &cache)
    });
    // What the hand and the 2D layer are drawn on, and what the window shows.
    let front = graded.unwrap_or(picture);

    // The driver links one program for each of these, and the page stands still meanwhile:
    // so one in a frame, and all of them long before the game needs the first.
    let _ = nodes.warm(&cache, tiles, images)
        || fx.warm(&cache, images)
        || models.warm(&cache, tiles, images)
        || grade.warm(&cache);
    nodes.prepare(&frame, &device, &queue, &cache, tiles, images);
    fx.prepare(&frame, &device, &queue, &cache, images);
    models.prepare(nodes.frame_buffer(), &device, &queue, &cache, tiles, images);
    ui.prepare(size, &device, &queue, &cache, images);
    let out_format = target.out_texture_view_format();
    if let Some(format) = out_format {
        present.prepare(front, format, &device, &cache);
    }
    let (nodes, fx, models, tiles, images, meshes) = (&*nodes, &*fx, &*models, &*tiles, &*images, &*meshes);

    // The picture's format stores the numbers as they are, so this is a display colour.
    let [red, green, blue, alpha] = frame.clear_color;
    let clear = LinearRgba { red, green, blue, alpha };
    let color = |view, load| {
        Some(RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations { load, store: StoreOp::Store },
        })
    };
    // Each pass starts with a depth of its own and leaves none behind.
    let fresh_depth = || {
        Some(RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(Operations { load: LoadOp::Clear(1.0), store: StoreOp::Discard }),
            stencil_ops: None,
        })
    };
    {
        let pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("world"),
            color_attachments: &[color(picture, LoadOp::Clear(clear.into()))],
            depth_stencil_attachment: fresh_depth(),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut pass = TrackedRenderPass::new(&device, pass);
        fx.draw_stage(Stage::Sky, &mut pass, &cache, images, meshes, &mut stats);
        nodes.draw_solid(&frame, &mut pass, &cache, tiles, images, &mut stats);
        models.draw_stage(Stage::Solid, &mut pass, &cache, tiles, images, meshes, &mut stats);
        fx.draw_stage(Stage::Solid, &mut pass, &cache, images, meshes, &mut stats);
        fx.draw_stage(Stage::Clouds, &mut pass, &cache, images, meshes, &mut stats);
        nodes.draw_blend(&frame, &mut pass, &cache, tiles, images, &mut stats);
        models.draw_stage(Stage::Blended, &mut pass, &cache, tiles, images, meshes, &mut stats);
        fx.draw_stage(Stage::Blended, &mut pass, &cache, images, meshes, &mut stats);
        fx.draw_stage(Stage::Overlay, &mut pass, &cache, images, meshes, &mut stats);
    }
    if let Some(graded) = graded {
        let pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("grade"),
            color_attachments: &[color(graded, LoadOp::Clear(LinearRgba::BLACK.into()))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut pass = TrackedRenderPass::new(&device, pass);
        grade.draw(&mut pass, &cache);
    }
    {
        let pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("front"),
            color_attachments: &[color(front, LoadOp::Load)],
            depth_stencil_attachment: fresh_depth(),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut pass = TrackedRenderPass::new(&device, pass);
        models.draw_stage(Stage::Hand, &mut pass, &cache, tiles, images, meshes, &mut stats);
        fx.draw_stage(Stage::Hand, &mut pass, &cache, images, meshes, &mut stats);
        fx.draw_stage(Stage::Screen, &mut pass, &cache, images, meshes, &mut stats);
        ui.draw(size, &mut pass, &cache, images, &mut stats);
        // The 2D layer leaves its last clip behind.
        pass.set_scissor_rect(0, 0, size.x, size.y);
        fx.draw_stage(Stage::Top, &mut pass, &cache, images, meshes, &mut stats);
    }
    // Asking for the window's attachment marks the window as drawn to, and Bevy then shows
    // it. Until the last pipeline is ready the window keeps its previous contents.
    if let Some(format) = out_format
        && present.ready(format, &cache)
        && let Some(attachment) = target.out_texture_color_attachment(Some(LinearRgba::BLACK))
    {
        let pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("present"),
            color_attachments: &[Some(attachment)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut pass = TrackedRenderPass::new(&device, pass);
        present.draw(format, &mut pass, &cache);
    }
    queue.submit([encoder.finish()]);
    stats.waiting_pipelines = nodes.waiting_pipelines(&cache)
        + fx.waiting_pipelines(&cache)
        + models.waiting_pipelines(&cache)
        + grade.waiting_pipelines(&cache);
    stats.meshes = meshes.len();
    stats.buffer_bytes += meshes.bytes();
    gpu.lock().stats = stats;
}
