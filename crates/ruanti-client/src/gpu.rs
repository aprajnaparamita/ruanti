//! What the game hands to the renderer.
//!
//! Bevy keeps rendering in a world of its own. Everything that crosses over goes through one
//! queue of commands, plus the values that describe the current frame. The renderer only
//! carries out what it is told: all decisions (where a block's mesh goes, what is visible) are
//! made on the game's side, in plain code that has tests.
use crate::pages::{DrawPlan, PageOp};
use crate::texarray::TextureFilter;
use glam::{IVec3, Mat4, UVec2, Vec3};
use ruanti_types::TextureRef;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};

/// Where one part of a packed block mesh goes. Byte ranges are in the block's packed data.
#[derive(Clone, Debug)]
pub struct PartWrite {
    pub page: u32,
    pub vertex_start: u32,
    pub index_start: u32,
    pub vertices: Range<usize>,
    pub indices: Range<usize>,
}

/// Where new indices go for a part that is on the GPU already. The byte range is in the
/// command's data and holds 16 bit indices counted from the start of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexWrite {
    pub page: u32,
    pub index_start: u32,
    pub indices: Range<usize>,
}

/// One layer of a node texture array, with its smaller versions if mipmaps are on.
pub struct TileLayer {
    pub at: TextureRef,
    pub size: UVec2,
    /// RGBA; the first is the image itself.
    pub mips: Vec<Vec<u8>>,
}

/// Image ids at and above this are pages of the glyph atlas.
pub const GLYPH_IMAGES: u32 = 0x8000_0000;
/// Image ids from here up to [`GLYPH_IMAGES`] are given out by the game's view, for the sky,
/// objects and particles. The 2D layer counts up from 1.
pub const VIEW_IMAGES: u32 = 0x4000_0000;
/// Image ids from here up to [`VIEW_IMAGES`] are the 2D layer's pages with pictures of items.
pub const ITEM_IMAGES: u32 = 0x2000_0000;
/// The image that is one white texel.
pub const WHITE_IMAGE: u32 = 0;

/// How the vertices of a mesh that stays on the GPU are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeshLayout {
    /// `ruanti_fx::FxVertex`, 24 bytes.
    Fx,
    /// [`ModelVertex`], 44 bytes.
    Model,
    /// The map's vertices, 32 bytes (`ruanti_worker::pack`): they name their texture layer.
    Node,
}

/// A vertex of an object's mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct ModelVertex {
    /// BS units, in the mesh's own space.
    pub position: [f32; 3],
    /// Need not have length one; all zero means "not shaded by direction".
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// RGBA, display values.
    pub color: [u8; 4],
    /// Bones that move the vertex, counted from [`ModelDraw::bones`].
    pub joints: [u8; 4],
    /// Their shares, 255 in all. All zero: the vertex does not follow bones.
    pub weights: [u8; 4],
}

/// The most bones one draw call can have.
pub const MAX_BONES: usize = 128;

/// When in the frame something is drawn; the order here is the order of drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// Before the world: the sky.
    Sky,
    /// With the solid faces of the map, after them.
    Solid,
    /// Clouds: after everything solid and before the blended faces of the map, so that
    /// glass and water colour the clouds behind them. Luanti puts the clouds and the map
    /// in the order of how far their origins are from the camera, which is this order
    /// everywhere but near the origin of the world.
    Clouds,
    /// After the blended faces of the map: objects one can see through, farthest first,
    /// then effects such as particles.
    Blended,
    /// Over the world: marks on the pointed thing.
    Overlay,
    /// The hand. Depth starts anew here, so that the hand is never inside a wall. The
    /// server's `saturation` changes what was drawn before this, and nothing from here on.
    Hand,
    /// Over the hand, under the 2D layer: the colour of what the camera is in.
    Screen,
    /// Over the 2D layer: the flash when the player is hurt.
    Top,
}

/// How a pixel is combined with what is there. Colours are display values and are mixed as
/// they are, like in Luanti.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    Opaque,
    /// Opaque where alpha is at least one half, nothing elsewhere.
    Clip,
    /// Mixed by alpha.
    Alpha,
    /// Colour times alpha is added.
    Add,
    /// Colour times alpha is taken away.
    Subtract,
    /// Brightens: colour plus what is there times one minus colour.
    Screen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Depth {
    /// Drawn over everything, leaves no depth.
    None,
    /// Hidden behind nearer things, leaves no depth.
    Test,
    /// Hidden behind nearer things and hides farther ones.
    TestAndWrite,
}

/// What fog does to a pixel of an effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FxFog {
    None,
    /// The pixel goes over to the frame's fog colour between two distances from the camera,
    /// in BS units.
    Linear { start: f32, end: f32 },
}

/// One draw call of textured, coloured triangles: sky, clouds, particles, lines.
#[derive(Clone, Debug)]
pub struct FxDraw {
    pub stage: Stage,
    /// A mesh sent with [`GpuCmd::Mesh`] in the layout [`MeshLayout::Fx`]; `None` for the
    /// vertices and indices of the [`FxFrame`] itself.
    pub mesh: Option<u32>,
    /// Into the indices of the mesh or the frame. An index counts from the first vertex of
    /// the mesh or the frame: WebGL2 cannot add a base to it.
    pub indices: Range<u32>,
    /// [`WHITE_IMAGE`] for none.
    pub image: u32,
    pub linear: bool,
    pub repeat: bool,
    pub blend: Blend,
    pub depth: Depth,
    /// Leave out triangles seen from behind; clockwise is the front.
    pub cull_back: bool,
    /// From the vertices' space to clip space, depth 0 to 1.
    pub clip: Mat4,
    /// From the vertices' space to BS units relative to the camera offset. Only fog asks.
    pub world: Mat4,
    /// Multiplies the vertex colours.
    pub color: [f32; 4],
    pub fog: FxFog,
}

impl FxDraw {
    /// Alpha blended, untextured, without depth, in clip space as it is: a base to change.
    pub fn new(stage: Stage, indices: Range<u32>) -> Self {
        FxDraw {
            stage,
            mesh: None,
            indices,
            image: WHITE_IMAGE,
            linear: false,
            repeat: false,
            blend: Blend::Alpha,
            depth: Depth::None,
            cull_back: false,
            clip: Mat4::IDENTITY,
            world: Mat4::IDENTITY,
            color: [1.0; 4],
            fog: FxFog::None,
        }
    }
}

/// The effects of one frame.
#[derive(Clone, Debug, Default)]
pub struct FxFrame {
    /// `ruanti_fx::FxVertex`, as bytes: what changes every frame.
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    /// In any order; the renderer sorts by stage and keeps the order within one.
    pub draws: Vec<FxDraw>,
}

impl FxFrame {
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.draws.clear();
    }

    /// Adds vertices with their indices, which count from the first of these vertices, and
    /// gives the index range for a draw.
    pub fn push(&mut self, vertices: &[u8], indices: impl IntoIterator<Item = u32>) -> Range<u32> {
        let base = (self.vertices.len() / 24) as u32;
        self.vertices.extend_from_slice(vertices);
        let start = self.indices.len() as u32;
        self.indices.extend(indices.into_iter().map(|index| index.saturating_add(base)));
        start..self.indices.len() as u32
    }
}

/// What a mesh of an object is textured with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelTexture {
    /// A 2D image; the vertices are [`ModelVertex`].
    Image { id: u32, linear: bool, repeat: bool },
    /// Layers of a node texture array, named by the vertices: [`MeshLayout::Node`].
    Tiles { array: u16, clamp_u: bool, clamp_v: bool },
}

/// One draw call of an object, an item or the hand.
#[derive(Clone, Debug)]
pub struct ModelDraw {
    /// [`Stage::Solid`], [`Stage::Blended`] or [`Stage::Hand`]; others are not drawn.
    pub stage: Stage,
    /// A mesh sent with [`GpuCmd::Mesh`], in the layout that `texture` asks for.
    pub mesh: u32,
    pub indices: Range<u32>,
    pub texture: ModelTexture,
    /// [`Blend::Opaque`], [`Blend::Clip`] or [`Blend::Alpha`].
    pub blend: Blend,
    /// Leave out triangles seen from behind; clockwise is the front.
    pub cull_back: bool,
    /// From the mesh's space to clip space, depth 0 to 1.
    pub clip: Mat4,
    /// From the mesh's space to BS units relative to the camera offset: for fog, and for
    /// the normals of shaded meshes.
    pub world: Mat4,
    /// Luanti's material colour: multiplies the vertex colours. Alpha is the share of
    /// daylight in the light (`encode_light`); the shader mixes day and night with it.
    pub color: [f32; 4],
    /// Scale (x, y) and offset (z, w) of the texture coordinates, for sprite sheets.
    pub uv: [f32; 4],
    /// Darken faces by their direction, as Luanti's object shader does.
    pub shaded: bool,
    pub fog: bool,
    /// Comes a little nearer in depth: a layer that lies on another face of the same mesh.
    pub depth_bias: bool,
    /// This draw's bone matrices in [`ModelFrame::bones`], if the mesh follows bones. At most
    /// [`MAX_BONES`] are used.
    pub bones: Option<Range<u32>>,
    /// Distance from the camera, BS units: blended draws are drawn farthest first.
    pub distance: f32,
}

/// The objects of one frame.
#[derive(Clone, Debug, Default)]
pub struct ModelFrame {
    pub draws: Vec<ModelDraw>,
    /// Matrices that take a vertex of the mesh at rest to where its bone is now, in the
    /// mesh's space.
    pub bones: Vec<Mat4>,
}

impl ModelFrame {
    pub fn clear(&mut self) {
        self.draws.clear();
        self.bones.clear();
    }
}

pub enum GpuCmd {
    Page(PageOp),
    /// The packed mesh of one block; indices are already counted from the page's start.
    Block { data: Vec<u8>, writes: Vec<PartWrite> },
    /// Another order for triangles that are on the GPU: blended faces near the camera.
    Indices { data: Vec<u8>, writes: Vec<IndexWrite> },
    /// New layers. `totals` says how many layers each array that is named has by now, so
    /// that the texture can be made large enough at once.
    Tiles { layers: Vec<TileLayer>, totals: Vec<(u16, u32)> },
    /// Forget all node textures; they are sent again (the filter settings changed).
    ResetTiles,
    /// A whole 2D image, RGBA.
    Image { id: u32, size: UVec2, rgba: Vec<u8> },
    /// A rectangle of an image that exists; used for the glyph atlas.
    ImagePart { id: u32, origin: UVec2, size: UVec2, rgba: Vec<u8> },
    DropImage { id: u32 },
    /// A mesh that stays until it is dropped or sent again. `vertices` are in `layout`.
    Mesh { id: u32, layout: MeshLayout, vertices: Vec<u8>, indices: Vec<u32> },
    DropMesh { id: u32 },
}

/// One draw call of the 2D layer.
#[derive(Clone, Debug)]
pub struct UiBatch {
    pub image: u32,
    pub linear: bool,
    /// x, y, width, height in pixels.
    pub clip: Option<[u32; 4]>,
    pub indices: Range<u32>,
}

/// The 2D layer of one frame.
#[derive(Default)]
pub struct UiFrame {
    /// `draw2d::Vertex2d`, as bytes.
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    pub batches: Vec<UiBatch>,
}

/// Everything about the current frame that is not a mesh or a texture.
#[derive(Clone, Debug)]
pub struct FrameParams {
    /// From BS units relative to the camera offset to clip space.
    pub view_proj: Mat4,
    /// Camera position relative to the camera offset, BS units.
    pub eye: Vec3,
    /// In nodes.
    pub camera_offset: IVec3,
    /// What the picture is cleared to: the sky. Display values.
    pub clear_color: [f32; 4],
    pub fog_color: [f32; 4],
    /// Distance at which fog is complete, BS units.
    pub fog_distance: f32,
    pub fog_shading: f32,
    /// Colour of daylight, display values.
    pub day_light: Vec3,
    /// Luanti's `animationTimer`: 0..10, once round every 1000 seconds.
    pub animation_timer: f32,
    /// Seconds, for animated tiles; wraps like Luanti's.
    pub animation_time: f32,
    /// Negative: nothing is being dug.
    pub crack_level: f32,
    /// Frames in the crack image, and the image.
    pub crack_frames: f32,
    pub crack_image: u32,
    /// Water, leaves, plants.
    pub waving: [bool; 3],
    /// Water wave height, length, speed.
    pub wave: [f32; 3],
    pub filter: TextureFilter,
    /// How strong colours are: 1 leaves them, 0 makes the picture grey (the server's
    /// `saturation`).
    pub saturation: f32,
}

impl Default for FrameParams {
    fn default() -> Self {
        FrameParams {
            view_proj: Mat4::IDENTITY,
            eye: Vec3::ZERO,
            camera_offset: IVec3::ZERO,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            fog_color: [0.0, 0.0, 0.0, 1.0],
            fog_distance: 1.0e6,
            fog_shading: 0.0,
            day_light: Vec3::ONE,
            animation_timer: 0.0,
            animation_time: 0.0,
            crack_level: -1.0,
            crack_frames: 1.0,
            crack_image: WHITE_IMAGE,
            waving: [false; 3],
            wave: [1.0, 20.0, 5.0],
            filter: TextureFilter::default(),
            saturation: 1.0,
        }
    }
}

/// What the renderer did in the last frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    pub draw_calls: u32,
    pub triangles: u32,
    /// Runs of the plan that were outside the view.
    pub culled_runs: u32,
    pub pages: u32,
    /// Bytes of vertex and index buffers.
    pub buffer_bytes: u64,
    /// Bytes written to buffers and textures in the last frame.
    pub uploaded_bytes: u64,
    pub ui_draw_calls: u32,
    /// Draw calls of effects and of objects; both are part of `draw_calls`.
    pub fx_draw_calls: u32,
    pub model_draw_calls: u32,
    /// Meshes of objects and effects that stay on the GPU.
    pub meshes: u32,
    /// Size of the picture in pixels.
    pub width: u32,
    pub height: u32,
    /// Render pipelines that are not ready yet.
    pub waiting_pipelines: u32,
}

/// What the GPU can do; known once the renderer has started.
#[derive(Clone, Copy, Debug)]
pub struct GpuLimits {
    /// Layers one array texture can have. Give this to `TextureArrays::new`.
    pub array_layers: u32,
    /// Largest side of a 2D texture.
    pub texture_size: u32,
}

#[derive(Default)]
pub struct GpuInbox {
    /// `None` until the renderer has started.
    pub limits: Option<GpuLimits>,
    /// Counts the times the renderer started. It starts again when the browser takes the
    /// graphics context away and gives a new one; nothing that was sent before exists then.
    pub epoch: u32,
    pub cmds: Vec<GpuCmd>,
    pub frame: FrameParams,
    /// Replaces the previous plan when set.
    pub plan: Option<DrawPlan>,
    /// Replaces the previous 2D layer when set.
    pub ui: Option<UiFrame>,
    /// Replace the previous effects and objects when set.
    pub fx: Option<FxFrame>,
    pub models: Option<ModelFrame>,
    pub stats: RenderStats,
}

/// The queue between the game and the renderer. Both worlds hold a clone. The browser has one
/// thread, so the lock is never contended; it is there because Bevy's resources must be `Sync`.
#[cfg_attr(feature = "app", derive(bevy::prelude::Resource))]
#[derive(Clone, Default)]
pub struct Gpu(Arc<Mutex<GpuInbox>>);

impl Gpu {
    pub fn lock(&self) -> MutexGuard<'_, GpuInbox> {
        // A panic while holding the lock ends the program on wasm; elsewhere the data is
        // still good enough to go on with.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&self, cmd: GpuCmd) {
        self.lock().cmds.push(cmd);
    }

    pub fn stats(&self) -> RenderStats {
        self.lock().stats
    }

    pub fn limits(&self) -> Option<GpuLimits> {
        self.lock().limits
    }
}
