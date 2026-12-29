//! Meshes for items: in inventory slots, in the hand, and lying around as objects.
//!
//! An image is drawn as a flat body one tenth as thick as it is wide. Nodes without an image are
//! drawn as they stand in the world. The wear of a tool does not change its mesh.
use crate::collector::{buffer_key, texture_word};
use crate::dirs::{MeshRot, Plane};
use crate::generate::single_node;
use crate::visuals::{
    Image, Loaded, NO_TEXTURE, NO_TEXTURE_AIRLIKE, NodeVisual, NodeVisuals, TextureProvider,
    animation_frames, normalize, palette_from_image, still_material,
};
use glam::{UVec2, Vec2, Vec3};
use ruanti_types::{
    AlphaMode, BS, BufferKey, CONTENT_UNKNOWN, Color, DrawType, ItemDef, ItemDefs, ItemImage,
    ItemStack, ItemType, MapNode, MaterialKind, MeshBuffer, NodeDef, NodeDefs, ParamType2,
    TileAnimation, TileDef, TileLayer, Vertex, parse_color,
};

/// The parts of a stack that decide its looks: the item's definition with the overrides from
/// the stack's metadata. Stacks that look the same can share a mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemLook<'a> {
    pub def: &'a ItemDef,
    pub inventory_image: ItemImage,
    pub inventory_overlay: ItemImage,
    pub wield_image: ItemImage,
    pub wield_overlay: ItemImage,
    pub wield_scale: Vec3,
    pub color: Color,
}

impl<'a> ItemLook<'a> {
    /// `None` until the item definitions have arrived.
    pub fn new(
        stack: &ItemStack,
        items: &'a ItemDefs,
        textures: &mut dyn TextureProvider,
    ) -> Option<Self> {
        let def = items.get(&stack.name)?;
        // Metadata replaces the name only: the animation stays that of the definition.
        let image = |key: &str, default: &ItemImage| match meta(stack, key) {
            "" => default.clone(),
            name => ItemImage {
                name: name.to_string(),
                animation: default.animation,
            },
        };
        let palette_color = |textures: &mut dyn TextureProvider| {
            let index = meta(stack, "palette_index");
            if index.is_empty() || def.palette_image.is_empty() {
                return None;
            }
            let palette = palette_from_image(&textures.image(&def.palette_image)?)?;
            Some(palette[leading_int(index).clamp(0, 255) as usize])
        };
        Some(ItemLook {
            def,
            inventory_image: image("inventory_image", &def.inventory_image),
            inventory_overlay: image("inventory_overlay", &def.inventory_overlay),
            wield_image: image("wield_image", &def.wield_image),
            wield_overlay: image("wield_overlay", &def.wield_overlay),
            wield_scale: parse_vec3(meta(stack, "wield_scale")).unwrap_or(def.wield_scale),
            color: parse_color(meta(stack, "color"), 255)
                .or_else(|| palette_color(textures))
                .unwrap_or(def.color),
        })
    }
}

/// A metadata value. `${key}` stands for the value of another key, up to two levels deep.
fn meta<'a>(stack: &'a ItemStack, key: &str) -> &'a str {
    let mut value = stack.meta_str(key).unwrap_or("");
    for _ in 0..2 {
        match value.strip_prefix("${").and_then(|v| v.strip_suffix('}')) {
            Some(key) => value = stack.meta_str(key).unwrap_or(""),
            None => break,
        }
    }
    value
}

/// C's `atoi`.
fn leading_int(s: &str) -> i64 {
    let s = s.trim_start();
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let value = digits
        .bytes()
        .map_while(|b| (b as char).to_digit(10))
        .fold(0i64, |v, d| v.saturating_mul(10).saturating_add(d as i64));
    if negative { -value } else { value }
}

/// `(x,y,z)`; the brackets are optional and a space can stand for a comma.
fn parse_vec3(s: &str) -> Option<Vec3> {
    let s = s.trim();
    let mut rest = s
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .map_or(s, str::trim);
    let mut out = [0f32; 3];
    for (i, v) in out.iter_mut().enumerate() {
        if i > 0 {
            rest = rest.strip_prefix([' ', ','])?;
        }
        rest = rest.trim_start();
        let end = rest.find(|c| !matches!(c, '0'..='9' | '+' | '-' | '.' | 'e' | 'E'));
        let (number, tail) = rest.split_at(end.unwrap_or(rest.len()));
        *v = number.parse().ok().filter(|v: &f32| v.is_finite())?;
        rest = tail;
    }
    rest.is_empty().then(|| Vec3::from_array(out))
}

/// What item meshes are made from.
pub struct ItemContext<'a> {
    pub nodes: &'a NodeDefs,
    pub visuals: &'a NodeVisuals,
    pub textures: &'a mut dyn TextureProvider,
}

#[derive(Clone, Debug)]
pub struct ItemBuffer {
    pub mesh: MeshBuffer,
    /// Replaces the colour of the stack.
    pub own_color: Option<Color>,
}

#[derive(Clone, Debug)]
pub struct ItemMesh {
    pub buffers: Vec<ItemBuffer>,
    /// To apply when drawing. Always 1 for inventory meshes.
    pub scale: Vec3,
    /// The vertex colours contain shading by direction.
    pub shaded: bool,
}

/// Light in inventory slots: ambient, and the direction scaled by its strength.
const AMBIENT: f32 = 0.5;
const LIGHT_DIR: Vec3 = Vec3::new(-0.6, -1.2, 0.4);
const LIGHT_STRENGTH: f32 = 0.7;

impl ItemMesh {
    fn new(buffers: Vec<ItemBuffer>) -> Self {
        ItemMesh {
            buffers,
            scale: Vec3::ONE,
            shaded: false,
        }
    }

    /// Sets all vertex colours from the colour of a stack.
    pub fn recolor(&mut self, color: Color) {
        let light = normalize(LIGHT_DIR) * LIGHT_STRENGTH;
        for b in &mut self.buffers {
            let c = b.own_color.unwrap_or(color).rgba();
            for v in &mut b.mesh.vertices {
                v.color = c;
                if self.shaded && v.normal != Vec3::ZERO {
                    let factor = (AMBIENT + v.normal.dot(-light).abs()).min(1.0);
                    for channel in &mut v.color[..3] {
                        *channel = (*channel as f32 * factor + 0.5).floor().min(255.0) as u8;
                    }
                }
            }
        }
    }

    fn transform(&mut self, f: impl Fn(&mut Vertex)) {
        self.buffers
            .iter_mut()
            .flat_map(|b| &mut b.mesh.vertices)
            .for_each(f);
    }
}

/// The mesh for an inventory slot, to be drawn without perspective: the slot spans -1..=1 in X
/// and Y, and Z points away from the viewer.
///
/// Luanti draws items that have an inventory image as a plain image instead, unless the slot is
/// animated.
pub fn inventory_mesh(look: &ItemLook, ctx: &mut ItemContext) -> ItemMesh {
    let mut mesh = inventory_shape(look, ctx);
    mesh.recolor(look.color);
    mesh
}

fn inventory_shape(look: &ItemLook, ctx: &mut ItemContext) -> ItemMesh {
    let double = |mut m: ItemMesh| {
        m.transform(|v| v.pos *= 2.0);
        m
    };
    let overlay = || Skin::named(&look.inventory_overlay).white();
    if !look.inventory_image.name.is_empty() {
        let skins = [Skin::named(&look.inventory_image), overlay()];
        return double(extruded(ctx.textures, skins, None));
    }
    if look.def.kind != ItemType::Node {
        return ItemMesh::new(Vec::new());
    }
    let id = ctx.nodes.id(&look.def.name).unwrap_or(CONTENT_UNKNOWN);
    let (f, v) = (ctx.nodes.get(id), ctx.visuals.get(id));
    let mut mesh = match v.drawtype {
        DrawType::Airlike => {
            return double(extruded(
                ctx.textures,
                [Skin::plain(NO_TEXTURE_AIRLIKE), overlay()],
                None,
            ));
        }
        DrawType::Plantlike => {
            // Luanti lays the second tile over the first here, not the overlay tile.
            let [base, over] = v.tiles[0].layers;
            let first = Skin::tile(&f.tiles[0], base, &f.tiles[0]).or_dummy();
            let second = Skin::tile(&f.tiles[1], over, &f.overlay_tiles[0]);
            double(extruded(ctx.textures, [first, second], Some(v.alpha)))
        }
        DrawType::PlantlikeRooted => {
            let plant = rooted_plant(f, v);
            double(extruded(
                ctx.textures,
                [plant, Skin::default()],
                Some(v.alpha),
            ))
        }
        _ => {
            let mut mesh = node_shape(look.def, id, ctx);
            mesh.transform(|v| v.pos *= 0.12);
            mesh.shaded = true;
            mesh
        }
    };
    let turn = MeshRot::default()
        .then(Plane::Xz, -45.0)
        .then(Plane::Yz, -30.0);
    let shaded = mesh.shaded;
    mesh.transform(|v| {
        v.pos = turn.apply(v.pos);
        v.normal = turn.apply(v.normal);
        if shaded {
            v.normal = normalize(v.normal);
        }
    });
    mesh
}

/// The mesh of an item in the hand or as an object, in BS units once scaled by
/// [`ItemMesh::scale`]. Vertex colours hold the colour only, light is up to the shader.
///
/// Objects with the visual `wielditem` use the wield image, those with the visual `item` do not.
/// Both are scaled by half of the object's visual size on top.
pub fn wield_mesh(look: &ItemLook, use_wield_image: bool, ctx: &mut ItemContext) -> ItemMesh {
    let mut mesh = wield_shape(look, use_wield_image, ctx);
    mesh.recolor(look.color);
    // Transparent colours have no meaning here.
    mesh.transform(|v| v.color[3] = 255);
    mesh
}

fn wield_shape(look: &ItemLook, use_wield_image: bool, ctx: &mut ItemContext) -> ItemMesh {
    let image = |mut m: ItemMesh, scale: Vec3| {
        m.scale = scale * 40.0;
        m
    };
    if use_wield_image && !look.wield_image.name.is_empty() {
        let skins = [
            Skin::named(&look.wield_image),
            Skin::named(&look.wield_overlay).white(),
        ];
        return image(extruded(ctx.textures, skins, None), look.wield_scale);
    }
    if look.def.kind != ItemType::Node {
        let skins = if look.inventory_image.name.is_empty() {
            [Skin::plain(NO_TEXTURE), Skin::default()]
        } else {
            [
                Skin::named(&look.inventory_image),
                Skin::named(&look.inventory_overlay).white(),
            ]
        };
        return image(extruded(ctx.textures, skins, None), look.wield_scale);
    }
    let id = ctx.nodes.id(&look.def.name).unwrap_or(CONTENT_UNKNOWN);
    let (f, v) = (ctx.nodes.get(id), ctx.visuals.get(id));
    match v.drawtype {
        DrawType::Airlike => {
            let skins = [Skin::plain(NO_TEXTURE_AIRLIKE), Skin::default()];
            image(extruded(ctx.textures, skins, None), Vec3::ONE)
        }
        DrawType::Signlike
        | DrawType::Torchlike
        | DrawType::Raillike
        | DrawType::Plantlike
        | DrawType::FlowingLiquid => {
            let mut scale = look.wield_scale;
            if v.drawtype == DrawType::FlowingLiquid {
                scale.z *= 0.1;
            }
            let skins = [
                Skin::tile(&f.tiles[0], v.tiles[0].layers[0], &f.tiles[0]).or_dummy(),
                Skin::tile(
                    &f.overlay_tiles[0],
                    v.tiles[0].layers[1],
                    &f.overlay_tiles[0],
                ),
            ];
            image(extruded(ctx.textures, skins, Some(v.alpha)), scale)
        }
        DrawType::PlantlikeRooted => {
            let plant = rooted_plant(f, v);
            let skins = [plant, Skin::default()];
            image(
                extruded(ctx.textures, skins, Some(v.alpha)),
                look.wield_scale,
            )
        }
        _ => {
            let mut mesh = node_shape(look.def, id, ctx);
            mesh.scale = look.wield_scale * 30.0 / (BS * f.visual_scale);
            mesh
        }
    }
}

fn rooted_plant(f: &NodeDef, v: &NodeVisual) -> Skin {
    let tile = &f.special_tiles[0];
    Skin::tile(tile, v.special_tiles[0].layers[0], tile).or_dummy()
}

/// The node as it stands in the world.
fn node_shape(def: &ItemDef, id: u16, ctx: &ItemContext) -> ItemMesh {
    let f = ctx.nodes.get(id);
    let drawtype = ctx.visuals.get(id).drawtype;
    let torch_or_sign = matches!(drawtype, DrawType::Torchlike | DrawType::Signlike);
    let param2 = match def.place_param2 {
        Some(p) if p != 0 => p,
        _ if matches!(
            f.param_type_2,
            ParamType2::WallMounted | ParamType2::ColoredWallMounted
        ) =>
        {
            let boxy = matches!(drawtype, DrawType::NodeBox | DrawType::Mesh);
            if torch_or_sign || boxy { 4 } else { 0 }
        }
        _ => torch_or_sign as u8,
    };
    let node = MapNode {
        content: id,
        param1: 0,
        param2,
    };
    let alpha = ctx.visuals.get(id).alpha;
    let collected = single_node(node, ctx.nodes, ctx.visuals, false);
    let mut buffers = Vec::new();
    for (layer, list) in collected.layers.into_iter().enumerate() {
        for mut b in list {
            b.mesh.key.material = still_material(alpha, layer == 1);
            buffers.push(ItemBuffer {
                mesh: b.mesh,
                own_color: b.own_color,
            });
        }
    }
    ItemMesh::new(buffers)
}

/// An image to extrude; nothing if the name is empty.
#[derive(Clone, Debug, Default)]
struct Skin {
    name: String,
    animation: TileAnimation,
    /// Animated tiles show the frames that the node's visuals have loaded.
    tile: Option<TileLayer>,
    own_color: Option<Color>,
}

impl Skin {
    fn plain(name: &str) -> Self {
        Skin {
            name: name.to_string(),
            ..Default::default()
        }
    }
    fn named(image: &ItemImage) -> Self {
        Skin {
            name: image.name.clone(),
            animation: image.animation,
            ..Default::default()
        }
    }
    /// The frames of the layer if it is animated, or else the tile's whole image.
    fn tile(tile: &TileDef, layer: Option<TileLayer>, animated: &TileDef) -> Self {
        let own_color = layer.filter(|l| l.has_color).map(|l| l.color);
        match layer.filter(|l| l.frame_count > 1) {
            Some(l) => Skin {
                name: animated.name.clone(),
                animation: animated.animation,
                tile: Some(l),
                own_color,
            },
            None => Skin {
                own_color,
                ..Skin::plain(&tile.name)
            },
        }
    }
    fn white(self) -> Self {
        Skin {
            own_color: Some(Color::WHITE),
            ..self
        }
    }
    fn or_dummy(self) -> Self {
        if self.name.is_empty() {
            return Skin {
                name: NO_TEXTURE.to_string(),
                ..self
            };
        }
        self
    }

    /// Place, and the texture string of the first frame.
    fn load(&self, textures: &mut dyn TextureProvider) -> Option<(Loaded, String)> {
        let size = textures.size(&self.name).unwrap_or(UVec2::ONE);
        let (mut frames, mut ms) = animation_frames(&self.name, &self.animation, size);
        if frames.is_empty() {
            (frames, ms) = (vec![self.name.clone()], 0);
        }
        let loaded = match &self.tile {
            Some(l) => (l.texture, l.frame_count, l.frame_length_ms),
            None => (textures.load(&frames)?, frames.len() as u16, ms),
        };
        Some((loaded, frames.swap_remove(0)))
    }
}

/// Image and overlay as a flat body. `alpha` is the node's, or `None` for a plain item image.
fn extruded(
    textures: &mut dyn TextureProvider,
    skins: [Skin; 2],
    alpha: Option<AlphaMode>,
) -> ItemMesh {
    let mut out = ItemMesh::new(Vec::new());
    let mut size = None;
    for (layer, skin) in skins.into_iter().enumerate() {
        if skin.name.is_empty() {
            continue;
        }
        let Some((loaded, first)) = skin.load(textures) else {
            continue;
        };
        let (texture, frame_count, frame_length_ms) = loaded;
        // Both layers get the shape of the first, or they would not match.
        let size = *size.get_or_insert_with(|| textures.size(&first).unwrap_or(UVec2::splat(16)));
        let material = alpha.map_or(MaterialKind::Basic, |a| still_material(a, layer == 1));
        // The outline is only good for images that do not move and have no half-transparent parts.
        let outline = if frame_count == 1 && material == MaterialKind::Basic {
            textures.image(&first).filter(|i| i.size == size)
        } else {
            None
        };
        let layer_info = TileLayer {
            texture,
            material,
            frame_count,
            frame_length_ms,
            scale: 1,
            backface_culling: true,
            tileable_horizontal: false,
            tileable_vertical: false,
            polygon_offset: layer == 1,
            color: Color::WHITE,
            has_color: false,
        };
        let word = texture_word(&layer_info);
        let (mut vertices, indices) = extrude(size, outline.as_ref());
        vertices.iter_mut().for_each(|v| v.layer = word);
        let key: BufferKey = buffer_key(&layer_info);
        out.buffers.push(ItemBuffer {
            mesh: MeshBuffer {
                key,
                vertices,
                indices,
            },
            own_color: skin.own_color,
        });
    }
    out
}

/// Pixels with less alpha than this are not drawn.
const ALPHA_THRESHOLD: u8 = 128;

/// An image of `size` pixels as a body of 1 x 1 x 0.1.
///
/// Luanti puts two strips along every row and column of pixels and leaves it to the alpha test
/// to make the outline. With `outline` given, faces that would be hidden are left out; it looks
/// the same if the material is alpha-tested.
pub fn extrude(size: UVec2, outline: Option<&Image>) -> (Vec<Vertex>, Vec<u32>) {
    let size = size.max(UVec2::ONE);
    let mut body = Body::default();
    let flat = |(u, v): (f32, f32), z| (u - 0.5, v - 0.5, u, v, z);
    body.quad(
        Vec3::NEG_Z,
        [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|uv| flat(uv, 0.)),
    );
    body.quad(
        Vec3::Z,
        [(0., 0.), (0., 1.), (1., 1.), (1., 0.)].map(|uv| flat(uv, 1.)),
    );

    let runs = outline
        .filter(|i| i.pixels.len() as u64 == size.x as u64 * size.y as u64)
        .and_then(|i| outline_runs(size, i));
    match runs {
        Some(runs) => {
            for r in runs {
                body.strip(
                    r,
                    if r.vertical {
                        size
                    } else {
                        UVec2::new(size.y, size.x)
                    },
                );
            }
        }
        None => {
            // Powers of two share a few resolutions, so small images get finer strips.
            let n = if size.x.is_power_of_two() && size.y.is_power_of_two() {
                UVec2::splat(size.max_element().clamp(16, 512))
            } else {
                size
            };
            for (vertical, n) in [(true, n), (false, UVec2::new(n.y, n.x))] {
                for at in 0..n.x {
                    for high in [false, true] {
                        body.strip(
                            Run {
                                vertical,
                                high,
                                at,
                                from: 0,
                                to: n.y,
                            },
                            n,
                        );
                    }
                }
            }
        }
    }
    (body.vertices, body.indices)
}

/// A strip along the side of consecutive pixels in one row or column.
#[derive(Clone, Copy)]
struct Run {
    /// Along a column of pixels, so facing in X direction.
    vertical: bool,
    /// On the side with the higher pixel coordinate: +X or -Y.
    high: bool,
    at: u32,
    from: u32,
    to: u32,
}

/// The outline, unless it takes more faces than the strips along all rows and columns.
fn outline_runs(size: UVec2, image: &Image) -> Option<Vec<Run>> {
    let limit = 2 * (size.x as usize + size.y as usize);
    let solid = |x: u32, y: u32| {
        x < size.x
            && y < size.y
            && image.pixels[y as usize * size.x as usize + x as usize].a() >= ALPHA_THRESHOLD
    };
    let mut runs = Vec::new();
    for (vertical, n) in [(true, size), (false, UVec2::new(size.y, size.x))] {
        let solid = |at: u32, along: u32| {
            if vertical {
                solid(at, along)
            } else {
                solid(along, at)
            }
        };
        for at in 0..n.x {
            for high in [false, true] {
                // Wraps around to a pixel outside the image.
                let beside = if high { at + 1 } else { at.wrapping_sub(1) };
                let mut from = None;
                for along in 0..=n.y {
                    let edge = along < n.y && solid(at, along) && !solid(beside, along);
                    if edge {
                        from.get_or_insert(along);
                    } else if let Some(from) = from.take() {
                        if runs.len() == limit {
                            return None;
                        }
                        runs.push(Run {
                            vertical,
                            high,
                            at,
                            from,
                            to: along,
                        });
                    }
                }
            }
        }
    }
    Some(runs)
}

#[derive(Default)]
struct Body {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
}

impl Body {
    /// Corners as position in the image from its centre (right, down), uv, and depth 0 or 1.
    fn quad(&mut self, normal: Vec3, corners: [(f32, f32, f32, f32, f32); 4]) {
        let first = self.vertices.len() as u32;
        self.vertices.extend(corners.map(|(x, y, u, v, z)| Vertex {
            pos: Vec3::new(x, -y, (z - 0.5) * 0.1),
            normal,
            uv: Vec2::new(u, v),
            color: [255; 4],
            layer: 0,
        }));
        self.indices.extend([0, 1, 2, 2, 3, 0].map(|i| first + i));
    }

    /// `n.x` is the number of strips side by side, `n.y` the pixels along each.
    fn strip(&mut self, r: Run, n: UVec2) {
        let pixel = 1.0 / n.x as f32;
        let side = r.at as f32 * pixel - 0.5 + if r.high { pixel } else { 0.0 };
        // Stays inside the pixel from front to back.
        let near = ((r.at as f64 + 0.1) * pixel as f64) as f32;
        let far = ((r.at as f64 + 0.9) * pixel as f64) as f32;
        let (from, to) = (r.from as f32 / n.y as f32, r.to as f32 / n.y as f32);
        if r.vertical {
            let c = |y, z| (side, y - 0.5, if z > 0.0 { far } else { near }, y, z);
            if r.high {
                self.quad(Vec3::X, [c(to, 0.), c(from, 0.), c(from, 1.), c(to, 1.)]);
            } else {
                self.quad(
                    Vec3::NEG_X,
                    [c(to, 0.), c(to, 1.), c(from, 1.), c(from, 0.)],
                );
            }
        } else {
            let c = |x, z| (x - 0.5, side, x, if z > 0.0 { far } else { near }, z);
            if r.high {
                self.quad(
                    Vec3::NEG_Y,
                    [c(from, 0.), c(to, 0.), c(to, 1.), c(from, 1.)],
                );
            } else {
                self.quad(Vec3::Y, [c(from, 0.), c(from, 1.), c(to, 1.), c(to, 0.)]);
            }
        }
    }
}
