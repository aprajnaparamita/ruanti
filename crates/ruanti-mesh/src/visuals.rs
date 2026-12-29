//! How each node type looks: resolved tiles, materials, palettes and meshes
//! (`node_visuals.cpp` in Luanti).
use glam::{UVec2, Vec2, Vec3};
use ruanti_types::{
    AlignStyle, AlphaMode, BS, CONTENT_IGNORE, CONTENT_UNKNOWN, Color, DrawType, LIGHT_SUN,
    MaterialKind, NodeDef, NodeDefs, ParamType, ParamType2, TextureRef, Tile, TileAnimation,
    TileDef, TileLayer,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LeavesStyle {
    #[default]
    Fancy,
    Simple,
    Opaque,
}

/// `world_aligned_mode`, from least to most forced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorldAlignMode {
    Disable,
    #[default]
    Enable,
    ForceSolid,
    ForceNodebox,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoscaleMode {
    #[default]
    Disable,
    Enable,
    Force,
}

/// The settings that change how node definitions are turned into visuals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureSettings {
    pub leaves_style: LeavesStyle,
    pub world_aligned_mode: WorldAlignMode,
    pub autoscale_mode: AutoscaleMode,
    /// `texture_min_size`, the size autoscaling compares against.
    pub node_texture_size: u16,
    pub translucent_liquids: bool,
    pub connected_glass: bool,
    pub enable_minimap: bool,
}

impl Default for TextureSettings {
    fn default() -> Self {
        TextureSettings {
            leaves_style: LeavesStyle::Fancy,
            world_aligned_mode: WorldAlignMode::Enable,
            autoscale_mode: AutoscaleMode::Disable,
            node_texture_size: 192,
            translucent_liquids: true,
            connected_glass: false,
            enable_minimap: true,
        }
    }
}

/// An image in memory, row by row from the top left.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub size: UVec2,
    pub pixels: Vec<Color>,
}

/// Where textures come from. All names are Luanti texture strings.
pub trait TextureProvider {
    /// Size of the whole image, `None` if it cannot be made.
    fn size(&mut self, name: &str) -> Option<UVec2>;
    /// Puts each image into its own layer of one array texture, on consecutive layers, and returns
    /// the first. All have the same size. Asked again for the same list, it should return the
    /// same place. An image that cannot be made should become a dummy: tiles without a texture
    /// are not drawn at all.
    fn load(&mut self, frames: &[String]) -> Option<TextureRef>;
    /// The image itself: used for palettes and for the outlines of item images.
    fn image(&mut self, name: &str) -> Option<Image>;
    fn average_color(&mut self, name: &str) -> Option<Color>;
}

/// One material of a static mesh. The three vertex arrays should have equal lengths; missing
/// normals and uvs count as zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshPart {
    /// Which tile (0..6, higher ones use the last) or texture of the object it shows.
    pub texture_slot: u32,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
}

/// A model in its rest pose, bone transforms applied, in Irrlicht's coordinates and winding.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeMesh {
    pub parts: Vec<MeshPart>,
    /// The model is in nodes, not in BS units. True for obj and for b3d and x files without
    /// animation; false for animated models and for all glTF ones.
    pub scale_by_bs: bool,
}

pub trait MeshProvider {
    fn mesh(&self, name: &str) -> Option<NodeMesh>;
}

/// No meshes at all.
impl MeshProvider for () {
    fn mesh(&self, _: &str) -> Option<NodeMesh> {
        None
    }
}

/// Colours by param2.
pub type Palette = Arc<[Color; 256]>;

/// Stretches a palette image to 256 entries.
pub fn palette_from_image(image: &Image) -> Option<Palette> {
    let area = image.pixels.len().min(256);
    if area == 0 {
        return None;
    }
    let step = 256 / area;
    Some(Arc::new(std::array::from_fn(|i| {
        image.pixels[..area]
            .get(i / step)
            .copied()
            .unwrap_or(Color::WHITE)
    })))
}

/// The looks of one node type.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeVisual {
    /// Never one of the `*Optional` types: those are resolved by the settings.
    pub drawtype: DrawType,
    pub alpha: AlphaMode,
    /// Order: +Y, -Y, +X, -X, +Z, -Z.
    pub tiles: [Tile; 6],
    pub special_tiles: [Tile; 6],
    /// 2 hides the faces of neighbours, 1 hides those of liquids.
    pub solidness: u8,
    /// Used in place of `solidness` where that is 0 but the node looks solid.
    pub visual_solidness: u8,
    /// The node's colour when it has no palette.
    pub color: Color,
    pub palette: Option<Palette>,
    pub minimap_color: Color,
    /// Scaled to BS, with valid normals.
    pub mesh: Option<Arc<Vec<MeshPart>>>,
    pub(crate) rail_group: i32,
}

impl NodeVisual {
    /// Colour for tiles without one of their own.
    pub fn node_color(&self, param2: u8) -> Color {
        self.palette
            .as_ref()
            .map_or(self.color, |p| p[param2 as usize])
    }
    /// The special tile has a base layer.
    pub(crate) fn has_special(&self, i: usize) -> bool {
        self.special_tiles[i].layers[0].is_some()
    }
}

/// What the mesher looks up for every single node, in one place for speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct NodeInfo {
    pub cell: u32,
    pub light_source: u8,
    pub has_light: bool,
    /// Airlike: nothing to draw.
    pub invisible: bool,
    /// An opaque cube and nothing else, so nothing to draw between other solid nodes.
    pub cube: bool,
}

/// Bits of a light cell. The low 16 bits are day and night brightness.
pub(crate) mod cell {
    pub const LIT: u32 = 1 << 16;
    pub const PROPAGATES: u32 = 1 << 17;
    pub const SUN: u32 = 1 << 18;
    pub const IGNORE: u32 = 1 << 19;
    pub const OPAQUE: u32 = 1 << 20;
    pub const SOURCE_SHIFT: u32 = 24;
}

/// Visuals for all node types, by content id.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeVisuals {
    pub(crate) nodes: Vec<Option<Box<NodeVisual>>>,
    /// Never shorter than the id of the unknown node.
    pub(crate) infos: Vec<NodeInfo>,
}

/// Texture strings that visuals ask a [`TextureProvider`] for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequiredTextures {
    /// Images to draw. Animated ones are cut with [`animation_frames`] once their size is known.
    pub tiles: Vec<(String, TileAnimation)>,
    pub palettes: Vec<String>,
    /// Only their average colour is needed, for the minimap.
    pub averages: Vec<String>,
}

pub(crate) const NO_TEXTURE: &str = "no_texture.png";
pub(crate) const NO_TEXTURE_AIRLIKE: &str = "no_texture_airlike.png";

/// A texture strip can hold more frames, but a vertex has 8 bits for their number.
const MAX_FRAMES: u32 = 255;

/// Cuts an animated image: one texture string per frame, and the frame length in milliseconds.
/// Returns fewer than two frames when the image does not move.
pub fn animation_frames(name: &str, anim: &TileAnimation, size: UVec2) -> (Vec<String>, u16) {
    match *anim {
        TileAnimation::None => (vec![name.to_string()], 0),
        TileAnimation::VerticalFrames {
            aspect_w,
            aspect_h,
            length,
        } => {
            let height = (size.x as f32 / aspect_w as f32 * aspect_h as f32) as u32;
            let count = size.y.checked_div(height).unwrap_or(0);
            let ms = (1000.0 * length / count.max(1) as f32) as u16;
            let frames = (0..count.min(MAX_FRAMES))
                .map(|i| format!("{name}^[verticalframe:{count}:{i}"))
                .collect();
            (frames, ms)
        }
        TileAnimation::Sheet2d {
            frames_w,
            frames_h,
            frame_length,
        } => {
            let (w, h) = (frames_w as u32, frames_h as u32);
            let frames = (0..(w * h).min(MAX_FRAMES))
                .map(|i| format!("{name}^[sheet:{w}x{h}:{},{}", i % w, i / w))
                .collect();
            (frames, (1000.0 * frame_length) as u16)
        }
    }
}

/// Place, number of frames, milliseconds per frame.
pub(crate) type Loaded = (TextureRef, u16, u16);

/// Loads an image or its animation frames.
pub(crate) fn load_animated(
    textures: &mut dyn TextureProvider,
    name: &str,
    anim: &TileAnimation,
) -> Option<Loaded> {
    if name.is_empty() {
        return None;
    }
    if *anim != TileAnimation::None
        && let Some(size) = textures.size(name)
    {
        let (frames, ms) = animation_frames(name, anim, size);
        if frames.len() > 1
            && let Some(t) = textures.load(&frames)
        {
            return Some((t, frames.len() as u16, ms));
        }
    }
    textures.load(&[name.to_string()]).map(|t| (t, 1, 0))
}

fn alpha_material(mode: AlphaMode) -> MaterialKind {
    match mode {
        AlphaMode::Blend => MaterialKind::Alpha,
        AlphaMode::Clip => MaterialKind::Basic,
        // Old servers send LegacyCompat, which means opaque.
        AlphaMode::Opaque | AlphaMode::LegacyCompat => MaterialKind::Opaque,
    }
}

/// Overlays need at least on/off transparency.
fn with_alpha(m: MaterialKind) -> MaterialKind {
    match m {
        MaterialKind::Opaque => MaterialKind::Basic,
        MaterialKind::WavingLiquidOpaque => MaterialKind::WavingLiquidBasic,
        m => m,
    }
}

/// Material of an item or object that shows this node, which does not wave.
pub(crate) fn still_material(alpha: AlphaMode, overlay: bool) -> MaterialKind {
    let m = alpha_material(alpha);
    if overlay { with_alpha(m) } else { m }
}

fn waving_liquid(alpha: AlphaMode) -> MaterialKind {
    match alpha {
        AlphaMode::Blend => MaterialKind::WavingLiquidTransparent,
        AlphaMode::Clip => MaterialKind::WavingLiquidBasic,
        AlphaMode::Opaque | AlphaMode::LegacyCompat => MaterialKind::WavingLiquidOpaque,
    }
}

/// Everything about a node type that follows from its definition and the settings alone.
struct Plan {
    drawtype: DrawType,
    alpha: AlphaMode,
    solidness: u8,
    visual_solidness: u8,
    material: MaterialKind,
    special_material: MaterialKind,
    tiles: [TileDef; 6],
    overlays: [TileDef; 6],
    specials: [TileDef; 6],
    average: Option<String>,
    palette: bool,
}

impl Plan {
    fn new(f: &NodeDef, set: &TextureSettings) -> Self {
        let mut drawtype = f.drawtype;
        let mut alpha = f.alpha;
        if alpha == AlphaMode::LegacyCompat {
            alpha = AlphaMode::Opaque;
        }
        let mut material = alpha_material(alpha);
        let mut tiles = f.tiles.clone();
        for t in &mut tiles {
            if t.name.is_empty() {
                t.name = NO_TEXTURE.into();
                t.backface_culling = false;
            }
        }
        let mut specials = f.special_tiles.clone();
        let (solidness, visual_solidness);
        match drawtype {
            DrawType::Normal | DrawType::PlantlikeRooted => (solidness, visual_solidness) = (2, 0),
            DrawType::Liquid | DrawType::FlowingLiquid => {
                if !set.translucent_liquids {
                    alpha = AlphaMode::Opaque;
                }
                (solidness, visual_solidness) = ((drawtype == DrawType::Liquid) as u8, 0);
                material = if f.waving == 3 {
                    waving_liquid(alpha)
                } else if alpha == AlphaMode::Opaque {
                    MaterialKind::LiquidOpaque
                } else {
                    MaterialKind::LiquidTransparent
                };
            }
            DrawType::Glasslike | DrawType::GlasslikeFramed | DrawType::AllFaces => {
                (solidness, visual_solidness) = (0, 1);
            }
            DrawType::GlasslikeFramedOptional => {
                (solidness, visual_solidness) = (0, 1);
                drawtype = if set.connected_glass {
                    DrawType::GlasslikeFramed
                } else {
                    DrawType::Glasslike
                };
            }
            DrawType::AllFacesOptional => {
                match set.leaves_style {
                    LeavesStyle::Fancy => {
                        drawtype = DrawType::AllFaces;
                        (solidness, visual_solidness) = (0, 1);
                    }
                    LeavesStyle::Simple => {
                        for (t, s) in tiles.iter_mut().zip(&specials) {
                            if !s.name.is_empty() {
                                t.name.clone_from(&s.name);
                            }
                        }
                        drawtype = DrawType::Glasslike;
                        (solidness, visual_solidness) = (0, 1);
                    }
                    LeavesStyle::Opaque => {
                        if f.waving >= 1 {
                            // Waving nodes must keep all faces, or gaps would open.
                            drawtype = DrawType::AllFaces;
                            (solidness, visual_solidness) = (0, 1);
                        } else {
                            drawtype = DrawType::Normal;
                            (solidness, visual_solidness) = (2, 0);
                        }
                        for t in &mut tiles {
                            t.name.push_str("^[noalpha");
                        }
                    }
                }
                if f.waving >= 1 {
                    material = MaterialKind::WavingLeaves;
                }
                // Those are only ever an alternative for the normal tiles.
                specials = Default::default();
            }
            DrawType::Plantlike => {
                (solidness, visual_solidness) = (0, 0);
                if f.waving >= 1 {
                    material = MaterialKind::WavingPlants;
                }
            }
            DrawType::Mesh | DrawType::NodeBox => {
                (solidness, visual_solidness) = (0, 0);
                match f.waving {
                    1 => material = MaterialKind::WavingPlants,
                    2 => material = MaterialKind::WavingLeaves,
                    3 => material = waving_liquid(alpha),
                    _ => {}
                }
            }
            DrawType::Airlike
            | DrawType::Firelike
            | DrawType::Torchlike
            | DrawType::Signlike
            | DrawType::Fencelike
            | DrawType::Raillike => (solidness, visual_solidness) = (0, 0),
        }

        let mut overlays = f.overlay_tiles.clone();
        for (o, t) in overlays.iter_mut().zip(&tiles) {
            o.backface_culling = t.backface_culling;
        }
        let special_material = match (drawtype, f.waving) {
            (DrawType::PlantlikeRooted, 1) => MaterialKind::WavingPlants,
            (DrawType::PlantlikeRooted, 2) => MaterialKind::WavingLeaves,
            _ => material,
        };
        let average = (set.enable_minimap && drawtype != DrawType::Airlike).then(|| {
            if overlays[0].name.is_empty() {
                tiles[0].name.clone()
            } else {
                format!("{}^({})", tiles[0].name, overlays[0].name)
            }
        });
        let palette = !f.palette_name.is_empty()
            && matches!(
                f.param_type_2,
                ParamType2::Color
                    | ParamType2::ColoredFaceDir
                    | ParamType2::ColoredFourDir
                    | ParamType2::ColoredWallMounted
                    | ParamType2::ColoredDegRotate
            );
        Plan {
            drawtype,
            alpha,
            solidness,
            visual_solidness,
            material,
            special_material,
            tiles,
            overlays,
            specials,
            average,
            palette,
        }
    }
}

fn is_world_aligned(style: AlignStyle, mode: WorldAlignMode, drawtype: DrawType) -> bool {
    match (style, mode) {
        (AlignStyle::World, _) => true,
        (_, WorldAlignMode::Disable) => false,
        (AlignStyle::UserDefined, _) => true,
        _ => match drawtype {
            DrawType::Normal => mode >= WorldAlignMode::ForceSolid,
            DrawType::NodeBox => mode >= WorldAlignMode::ForceNodebox,
            _ => false,
        },
    }
}

struct Builder<'a> {
    set: &'a TextureSettings,
    textures: &'a mut dyn TextureProvider,
    loaded: HashMap<String, Vec<(TileAnimation, Option<Loaded>)>>,
    palettes: HashMap<String, Option<Palette>>,
}

impl Builder<'_> {
    fn load(&mut self, def: &TileDef) -> Option<Loaded> {
        let known = self.loaded.get(&def.name);
        if let Some((_, t)) = known.and_then(|v| v.iter().find(|(a, _)| *a == def.animation)) {
            return *t;
        }
        let t = load_animated(self.textures, &def.name, &def.animation);
        self.loaded
            .entry(def.name.clone())
            .or_default()
            .push((def.animation, t));
        t
    }

    fn scale(&mut self, def: &TileDef) -> u8 {
        let auto = match self.set.autoscale_mode {
            AutoscaleMode::Force => true,
            AutoscaleMode::Enable => def.scale == 0,
            AutoscaleMode::Disable => false,
        };
        if !auto {
            return def.scale.max(1);
        }
        let base = self.set.node_texture_size.max(1) as f32;
        let size = self
            .textures
            .size(&def.name)
            .filter(|s| s.min_element() > 0);
        let size = size.map_or(1, |s| s.min_element()) as f32;
        (base.max(size) / base) as u8
    }

    fn layer(
        &mut self,
        def: &TileDef,
        world_aligned: bool,
        material: MaterialKind,
        base_color: Color,
    ) -> Option<TileLayer> {
        if def.name.is_empty() {
            return None;
        }
        let (texture, frame_count, frame_length_ms) = self.load(def)?;
        Some(TileLayer {
            texture,
            material,
            frame_count,
            frame_length_ms,
            scale: if world_aligned { self.scale(def) } else { 1 },
            backface_culling: def.backface_culling,
            tileable_horizontal: def.tileable_horizontal,
            tileable_vertical: def.tileable_vertical,
            polygon_offset: false,
            color: def.color.unwrap_or(base_color),
            has_color: def.color.is_some(),
        })
    }

    fn palette(&mut self, name: &str) -> Option<Palette> {
        if let Some(p) = self.palettes.get(name) {
            return p.clone();
        }
        let p = self
            .textures
            .image(name)
            .as_ref()
            .and_then(palette_from_image);
        if p.is_none() {
            log::warn!("palette {name:?} could not be loaded");
        }
        self.palettes.insert(name.to_string(), p.clone());
        p
    }

    fn node(&mut self, f: &NodeDef, meshes: &dyn MeshProvider) -> NodeVisual {
        let plan = Plan::new(f, self.set);
        let mut tiles = [Tile::default(); 6];
        let mut special_tiles = [Tile::default(); 6];
        if plan.drawtype != DrawType::Airlike {
            for (i, tile) in tiles.iter_mut().enumerate() {
                let world = is_world_aligned(
                    plan.tiles[i].align_style,
                    self.set.world_aligned_mode,
                    plan.drawtype,
                );
                let base = self.layer(&plan.tiles[i], world, plan.material, f.color);
                let over = self.layer(&plan.overlays[i], world, with_alpha(plan.material), f.color);
                *tile = Tile {
                    layers: [
                        base,
                        over.map(|l| TileLayer {
                            polygon_offset: true,
                            ..l
                        }),
                    ],
                    world_aligned: world,
                    rotation: 0,
                    emissive_light: f.light_source,
                };
            }
            for (tile, def) in special_tiles.iter_mut().zip(&plan.specials) {
                tile.layers[0] = self.layer(def, false, plan.special_material, f.color);
                tile.emissive_light = f.light_source;
            }
        }
        let mesh = (plan.drawtype == DrawType::Mesh && !f.mesh.is_empty())
            .then(|| match meshes.mesh(&f.mesh) {
                Some(m) => Some(Arc::new(prepare_mesh(m, f.visual_scale))),
                None => {
                    log::error!("could not load mesh {:?} of node {:?}", f.mesh, f.name);
                    None
                }
            })
            .flatten();
        NodeVisual {
            drawtype: plan.drawtype,
            alpha: plan.alpha,
            tiles,
            special_tiles,
            solidness: plan.solidness,
            visual_solidness: plan.visual_solidness,
            color: f.color,
            palette: if plan.palette {
                self.palette(&f.palette_name)
            } else {
                None
            },
            minimap_color: plan
                .average
                .and_then(|name| self.textures.average_color(&name))
                .unwrap_or(Color::TRANSPARENT),
            mesh,
            rail_group: f.group("connect_to_raillike"),
        }
    }
}

/// Scales a mesh to BS, makes its arrays consistent and fixes missing normals.
fn prepare_mesh(mesh: NodeMesh, visual_scale: f32) -> Vec<MeshPart> {
    let scale = if mesh.scale_by_bs { BS } else { 1.0 } * visual_scale;
    let mut parts = mesh.parts;
    for p in &mut parts {
        let n = p.positions.len();
        p.normals.resize(n, Vec3::ZERO);
        p.uvs.resize(n, Vec2::ZERO);
        p.indices.truncate(p.indices.len() / 3 * 3);
        if p.indices.iter().any(|&i| i as usize >= n) {
            log::warn!("mesh with vertex indices out of range");
            p.indices.clear();
        }
        for v in &mut p.positions {
            *v *= scale;
        }
    }
    // Only the first normal of each part is looked at, as in Luanti.
    let bad = |p: &MeshPart| {
        p.normals
            .first()
            .is_some_and(|n| !n.length().is_finite() || n.length() < 1e-10)
    };
    if parts.iter().any(bad) {
        parts.iter_mut().for_each(smooth_normals);
    }
    parts
}

/// Averages the normals of the triangles around each vertex, all with the same weight.
fn smooth_normals(p: &mut MeshPart) {
    p.normals.fill(Vec3::ZERO);
    for t in p.indices.as_chunks::<3>().0 {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| p.positions[i as usize]);
        let n = normalize((b - a).cross(c - a));
        for &i in t {
            p.normals[i as usize] += n;
        }
    }
    for n in &mut p.normals {
        *n = normalize(*n);
    }
}

/// Irrlicht's `normalize`, which leaves zero alone.
pub(crate) fn normalize(v: Vec3) -> Vec3 {
    let len = (v.x * v.x + v.y * v.y + v.z * v.z) as f64;
    if len == 0.0 {
        return v;
    }
    let r = 1.0 / len.sqrt();
    Vec3::new(
        (v.x as f64 * r) as f32,
        (v.y as f64 * r) as f32,
        (v.z as f64 * r) as f32,
    )
}

impl NodeVisuals {
    /// Loads everything the node types need. Do it once the media has arrived.
    pub fn build(
        defs: &NodeDefs,
        settings: &TextureSettings,
        textures: &mut dyn TextureProvider,
        meshes: &dyn MeshProvider,
    ) -> Self {
        let mut b = Builder {
            set: settings,
            textures,
            loaded: HashMap::new(),
            palettes: HashMap::new(),
        };
        let mut nodes = Vec::new();
        nodes.resize_with(defs.len(), || None);
        for (id, def) in defs.iter() {
            nodes[id as usize] = Some(Box::new(b.node(def, meshes)));
        }
        let mut out = NodeVisuals {
            nodes,
            infos: Vec::new(),
        };
        out.infos = (0..defs.len().max(CONTENT_UNKNOWN as usize + 1))
            .map(|id| NodeInfo::new(id as u16, defs.get(id as u16), out.get(id as u16)))
            .collect();
        out
    }

    /// The textures that [`NodeVisuals::build`] will ask for, without duplicates.
    pub fn required_textures(defs: &NodeDefs, settings: &TextureSettings) -> RequiredTextures {
        let mut tiles: BTreeMap<String, Vec<TileAnimation>> = BTreeMap::new();
        let mut palettes = BTreeSet::new();
        let mut averages = BTreeSet::new();
        for name in [NO_TEXTURE, NO_TEXTURE_AIRLIKE] {
            tiles.insert(name.to_string(), vec![TileAnimation::None]);
        }
        for (_, f) in defs.iter() {
            let plan = Plan::new(f, settings);
            if plan.palette {
                palettes.insert(f.palette_name.clone());
            }
            if plan.drawtype == DrawType::Airlike {
                continue;
            }
            averages.extend(plan.average);
            for t in plan
                .tiles
                .into_iter()
                .chain(plan.overlays)
                .chain(plan.specials)
            {
                if t.name.is_empty() {
                    continue;
                }
                let uses = tiles.entry(t.name).or_default();
                if !uses.contains(&t.animation) {
                    uses.push(t.animation);
                }
            }
        }
        RequiredTextures {
            tiles: tiles
                .into_iter()
                .flat_map(|(name, uses)| uses.into_iter().map(move |a| (name.clone(), a)))
                .collect(),
            palettes: palettes.into_iter().collect(),
            averages: averages.into_iter().collect(),
        }
    }

    /// Visuals of a node type; unknown ids look like the unknown node.
    pub fn get(&self, id: u16) -> &NodeVisual {
        let find = |id: u16| self.nodes.get(id as usize)?.as_deref();
        find(id)
            .or_else(|| find(CONTENT_UNKNOWN))
            .expect("the unknown node always has visuals")
    }

    pub(crate) fn info(&self, id: u16) -> NodeInfo {
        *self
            .infos
            .get(id as usize)
            .unwrap_or(&self.infos[CONTENT_UNKNOWN as usize])
    }
}

impl NodeInfo {
    fn new(id: u16, f: &NodeDef, v: &NodeVisual) -> Self {
        let has_light = f.param_type == ParamType::Light;
        let mut c = (f.light_source.min(LIGHT_SUN) as u32) << cell::SOURCE_SHIFT;
        for (on, bit) in [
            (has_light && v.solidness != 2, cell::LIT),
            (f.light_propagates, cell::PROPAGATES),
            (v.solidness == 2, cell::OPAQUE),
            (id == CONTENT_IGNORE, cell::IGNORE),
        ] {
            if on {
                c |= bit;
            }
        }
        NodeInfo {
            cell: c,
            light_source: f.light_source,
            has_light,
            invisible: v.drawtype == DrawType::Airlike,
            cube: v.drawtype == DrawType::Normal,
        }
    }
}
