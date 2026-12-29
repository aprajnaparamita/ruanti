//! The game's objects: players, mobs, dropped items and everything else the server shows.
//!
//! The simulation knows where every object is, how far its animations are and what light falls
//! on it. [`ObjectView`] adds the looks: it turns properties into meshes and textures when they
//! change, poses the models that can be seen, and tells the renderer what to draw.
mod models;
mod poses;
mod shapes;
mod surfaces;
#[cfg(test)]
mod tests;

use super::FrameInfo;
use super::assets::Assets;
use super::items::{ItemModel, ItemModels};
use super::sky::color_factors;
use crate::gpu::{Blend, ModelDraw, ModelFrame, ModelTexture, Stage};
use crate::texarray::TextureFilter;
use glam::{Mat4, Vec2, Vec3};
use models::{DrawModel, Models, stretch};
use poses::{Poses, SharedPoses};
use ruanti_fx::{CameraFrame, CameraMode};
use ruanti_game::{Game, GameEvent, MediaKind};
use ruanti_mesh::item::ItemLook;
use ruanti_sim::animation::Bones;
use ruanti_sim::collision::ObjectId;
use ruanti_sim::objects::{Object, Objects};
use ruanti_types::{BS, ItemDefs, ItemStack, ObjectVisual};
use shapes::{Shape, Shapes};
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use surfaces::{NOTHING, Surface, cover, set_materials};

/// Longest chain of attached objects that is followed, as in the simulation.
const MAX_CHAIN: usize = 64;
/// How far the mesh of a node may reach from its middle, in lengths of a node. A cube has 0.87,
/// and some models are larger. The meshes do not tell their size.
const NODE_REACH: f32 = 2.0;
/// The length of a node that is held or lies around, at a wield scale of 1, in BS units. Item
/// images are 40 wide, which [`NODE_REACH`] covers.
const HELD_NODE: f32 = 30.0;
/// Texture coordinates as the mesh has them.
const WHOLE_TEXTURE: [f32; 4] = [1.0, 1.0, 0.0, 0.0];

/// The item of an object with the visual `item` or `wielditem`.
struct Item {
    stack: ItemStack,
    /// No vertex is farther from the middle, before the scale of the object.
    radius: f32,
    /// Belongs to [`ItemModels`], which may throw it away.
    model: Weak<ItemModel>,
}

/// What an object looks like, as far as it stays from frame to frame.
#[derive(Default)]
struct Look {
    /// The frame in which the object was last there.
    seen: u32,
    /// The model of the visual `mesh`, and its mesh on the GPU.
    model: Option<(Arc<DrawModel>, u32)>,
    /// Texture strings by material.
    materials: Vec<String>,
    /// What the materials cover, if the mesh is textured by the object.
    surfaces: Vec<Surface>,
    item: Option<Item>,
    /// How far the mesh of the visual `node` reaches from the object's origin before the
    /// object's scale, in BS units; known once it was drawn. A node that takes the place of
    /// another keeps the reach of the larger one, which only costs a draw at the screen's edge.
    node_reach: Option<f32>,
}

/// Draws the objects of the game.
#[derive(Default)]
pub struct ObjectView {
    looks: HashMap<ObjectId, Look>,
    models: Models,
    shapes: Shapes,
    poses: SharedPoses,
    /// Counts frames.
    frame: u32,
    filter: TextureFilter,
    /// An image has arrived.
    has_new_images: bool,
}

/// The shape of a visual that has no file.
fn shape(object: &Object) -> Option<Shape> {
    match object.properties.visual {
        ObjectVisual::Cube => Some(Shape::Cube),
        ObjectVisual::UprightSprite if object.is_player => Some(Shape::Standing),
        ObjectVisual::UprightSprite => Some(Shape::Upright),
        ObjectVisual::Sprite | ObjectVisual::Unknown => Some(Shape::Sprite),
        ObjectVisual::Mesh | ObjectVisual::Item | ObjectVisual::WieldItem | ObjectVisual::Node => {
            None
        }
    }
}

/// Whether nothing hides the object itself. What is attached to an object that Luanti switched
/// off is off as well; one that only has `is_visible` unset does not take its children along.
fn is_shown(objects: &Objects, object: &Object) -> bool {
    if !object.is_visible() {
        return false;
    }
    let mut at = object;
    for _ in 0..MAX_CHAIN {
        let parent = at.attachment.as_ref().and_then(|a| objects.get(a.parent));
        let Some(parent) = parent else { break };
        if parent.properties.is_visible && !parent.is_visible() {
            return false;
        }
        at = parent;
    }
    true
}

/// Width and height of a sprite that faces the camera, in nodes.
fn billboard_size(object: &Object) -> Vec2 {
    // Irrlicht takes a size of zero for one unit.
    let side = |size: f32| if (size * BS).abs() <= 1e-6 { 1.0 / BS } else { size };
    let size = object.properties.visual_size;
    Vec2::new(side(size.x), side(size.y))
}

/// Turns [`Shape::Sprite`] the way the camera looks. All sprites are parallel to the screen,
/// they do not turn towards the camera's place.
fn billboard(camera: &CameraFrame, size: Vec2, position: Vec3) -> Mat4 {
    let (up, forward) = (camera.up, camera.direction);
    let across = up.cross(forward);
    let across = if across == Vec3::ZERO { Vec3::new(up.y, up.x, up.z) } else { across };
    let right = across.normalize_or_zero();
    let down = right.cross(forward).normalize_or_zero();
    Mat4::from_cols(
        (right * size.x).extend(0.0),
        (-down * size.y).extend(0.0),
        forward.extend(0.0),
        position.extend(1.0),
    )
}

/// Scale and offset that show the current picture of a sprite sheet.
fn sheet_cell(object: &Object, camera: &CameraFrame) -> [f32; 4] {
    let share = |parts: i16| if parts == 0 { 1.0 } else { 1.0 / f32::from(parts) };
    let parts = object.properties.spritediv;
    let (width, height) = (share(parts.x), share(parts.y));
    let (column, row) = object.sprite_cell(camera.position);
    [width, height, column as f32 * width, row as f32 * height]
}

impl Item {
    /// `None` if the object is no item, or one that does not exist.
    fn of(object: &Object, items: &ItemDefs, assets: &mut Assets) -> Option<Self> {
        let p = &object.properties;
        if !matches!(p.visual, ObjectVisual::Item | ObjectVisual::WieldItem) {
            return None;
        }
        let stack = if p.wield_item.is_empty() {
            // How it was done before there was a property for it.
            let name = p.textures.first().map_or("", |name| items.resolve(name)).to_owned();
            let count = u16::from(!name.is_empty());
            ItemStack { name, count, ..Default::default() }
        } else {
            ruanti_gui::item::parse(&p.wield_item, items)
        };
        let mut textures = assets.node_textures.provider(assets.source);
        let scale = ItemLook::new(&stack, items, &mut textures)?.wield_scale;
        let radius = NODE_REACH * HELD_NODE * scale.abs().max_element();
        Some(Item { stack, radius, model: Weak::new() })
    }
}

impl ObjectView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the bones of drawn models are, for `Game::set_bones`: objects that are attached
    /// to a bone follow it. The answer changes as [`ObjectView::frame`] animates the models.
    pub fn bones(&self) -> Box<dyn Bones + Send + Sync> {
        Box::new(self.poses.clone())
    }

    /// Call for every event of the game.
    pub fn event(&mut self, event: &GameEvent, _game: &Game) {
        match event {
            GameEvent::ObjectRemoved(id) => {
                self.looks.remove(id);
                self.poses.lock().set_model(*id, None);
            }
            GameEvent::Media(item) => match item.kind {
                MediaKind::Model => self.models.file_arrived(&item.name),
                MediaKind::Image => self.has_new_images = true,
                _ => {}
            },
            _ => {}
        }
    }

    /// Adds this frame's draw calls of all objects that can be seen.
    pub fn frame(
        &mut self,
        info: &FrameInfo,
        game: &mut Game,
        assets: &mut Assets,
        items: &mut ItemModels,
        out: &mut ModelFrame,
    ) {
        self.frame = self.frame.wrapping_add(1);
        let poses = self.poses.clone();
        let mut poses = poses.lock();
        self.update_looks(info.time, game, assets, &mut poses);
        if self.pose_parents(&game.objects, &mut poses) {
            // The simulation placed what hangs on bones by the last frame's pose.
            game.objects.update_poses(&*poses);
        }
        self.draw(info, game, assets, items, &mut poses, out);
        self.models.drop_unused(info.time, assets);
    }

    /// The GPU has forgotten everything (a new graphics context): send meshes again.
    pub fn forget_gpu(&mut self) {
        self.models.forget_gpu();
        self.shapes.forget_gpu();
    }

    /// Follows changes of objects: which model they have, which item, and which textures.
    fn update_looks(&mut self, now: f64, game: &mut Game, assets: &mut Assets, poses: &mut Poses) {
        let filter = assets.node_textures.filter();
        let is_filter_new = std::mem::replace(&mut self.filter, filter) != filter;
        let repaint = std::mem::take(&mut self.has_new_images) || is_filter_new;
        for object in game.objects.iter_mut() {
            let changes = object.take_changes();
            let look = self.looks.entry(object.id).or_default();
            look.seen = self.frame;

            let model = match object.properties.visual {
                ObjectVisual::Mesh => self.models.get(&object.properties.mesh, now, assets),
                _ => None,
            };
            let is_model_new = match (&look.model, &model) {
                (Some((old, _)), Some((new, _))) => !Arc::ptr_eq(old, new),
                (old, new) => old.is_some() != new.is_some(),
            };
            if is_model_new {
                let model = model.as_ref().map(|(model, _)| model);
                poses.set_model(object.id, model.map(|m| &m.model));
                object.set_model(model.map(|m| m.tracks()));
            }
            look.model = model.map(|(model, mesh)| (model.clone(), mesh));

            if changes.visual {
                look.item = Item::of(object, &game.items, assets);
            }
            let is_new = changes.visual || is_model_new;
            if is_new || changes.textures || repaint {
                look.paint(object, is_new, assets);
            }
        }
        if self.looks.len() > game.objects.len() {
            let frame = self.frame;
            self.looks.retain(|_, look| look.seen == frame);
            poses.retain(|id| self.looks.contains_key(&id));
        }
    }

    /// Poses the models that something is attached to, seen or not: what hangs on the bone of
    /// an object behind the camera can still be in view. Says whether any bone moved.
    fn pose_parents(&self, objects: &Objects, poses: &mut Poses) -> bool {
        let mut moved = false;
        for child in objects.iter() {
            let on_bone = child.attachment.as_ref().filter(|a| !a.bone.is_empty());
            if let Some(parent) = on_bone.and_then(|a| objects.get(a.parent)) {
                moved |= poses.update(parent, self.frame);
            }
        }
        moved
    }

    fn draw(
        &mut self,
        info: &FrameInfo,
        game: &Game,
        assets: &mut Assets,
        items: &mut ItemModels,
        poses: &mut Poses,
        out: &mut ModelFrame,
    ) {
        let origin = info.camera.offset.as_vec3() * BS;
        let culler = info.camera.culler();
        let is_linear = self.filter.bilinear || self.filter.trilinear;
        for object in game.objects.iter() {
            // In first person one looks out of one's own head. Its bones still carry what is
            // meant to be seen from there.
            let is_own_head = object.is_local && game.camera_mode == CameraMode::First;
            if is_own_head || !is_shown(&game.objects, object) {
                continue;
            }
            let Some(look) = self.looks.get_mut(&object.id) else { continue };
            let visual = object.visual_pose();
            let Some(radius) = look.radius(object, stretch(visual.matrix3)) else { continue };
            let center = Vec3::from(visual.translation);
            if culler.is_culled(center, radius) {
                continue;
            }

            let p = &object.properties;
            let position = center - origin;
            let mut world = Mat4::from(visual);
            world.w_axis = position.extend(1.0);
            let mut uv = WHOLE_TEXTURE;
            match p.visual {
                ObjectVisual::Sprite | ObjectVisual::Unknown => {
                    world = billboard(&info.camera, billboard_size(object), position);
                    uv = sheet_cell(object, &info.camera);
                }
                ObjectVisual::UprightSprite => {
                    world *= Mat4::from_scale(p.visual_size.with_z(1.0));
                    uv = sheet_cell(object, &info.camera);
                }
                _ => {}
            }
            // The base of all draw calls of this object.
            let base = ModelDraw {
                stage: Stage::Solid,
                mesh: 0,
                indices: 0..0,
                texture: ModelTexture::Tiles { array: 0, clamp_u: false, clamp_v: false },
                blend: Blend::Clip,
                cull_back: match p.visual {
                    ObjectVisual::Cube | ObjectVisual::Mesh => p.backface_culling,
                    _ => true,
                },
                clip: info.clip * world,
                world,
                color: color_factors(object.light()),
                uv,
                shaded: p.shaded && p.glow == 0,
                fog: true,
                depth_bias: false,
                bones: None,
                distance: position.distance(info.camera.relative_position),
            };

            if let Some(shape) = shape(object) {
                let mesh = self.shapes.get(shape, assets);
                let base = ModelDraw { mesh, ..base };
                draw_surfaces(&look.surfaces, &base, None, is_linear, assets, out);
            } else if let Some((model, mesh)) = &look.model {
                poses.update(object, self.frame);
                let base = ModelDraw { mesh: *mesh, ..base };
                let posed = Posing::new(model, poses, object.id, out);
                draw_surfaces(&look.surfaces, &base, posed.as_ref(), is_linear, assets, out);
            } else if let Some(item) = &mut look.item {
                let model = item.model.upgrade().or_else(|| {
                    let use_wield_image = p.visual == ObjectVisual::WieldItem;
                    let (defs, nodes) = (&game.items, &game.nodes);
                    items.wielded(&item.stack, use_wield_image, defs, nodes, assets)
                });
                if let Some(model) = model {
                    draw_item(&model, &base, info, out);
                    item.model = Arc::downgrade(&model);
                    // From now on the mesh says how far it reaches.
                    item.radius = model.radius;
                }
            } else if p.visual == ObjectVisual::Node {
                let model = items.node(p.node, &game.nodes, assets);
                draw_item(&model, &base, info, out);
                let known = look.node_reach.unwrap_or(0.0);
                look.node_reach = Some(known.max(model.radius));
            }
        }
    }
}

impl Look {
    /// Works out the textures again. `is_new` if the mesh is new as well.
    fn paint(&mut self, object: &Object, is_new: bool, assets: &mut Assets) {
        let faces = shape(object).map_or(Vec::new(), Shape::parts);
        let (slots, parts) = match &self.model {
            Some((model, _)) => (&model.slots[..], &model.parts[..]),
            None => (&[][..], &faces[..]),
        };
        set_materials(&mut self.materials, object, slots, is_new);
        self.surfaces = cover(parts, &self.materials, object.properties.use_texture_alpha, assets);
    }

    /// A distance from the object's origin that nothing of it exceeds, in BS units. `scale` is
    /// the largest scale of the visual's pose. `None` if there is nothing to draw.
    fn radius(&self, object: &Object, scale: f32) -> Option<f32> {
        let size = object.properties.visual_size;
        Some(match object.properties.visual {
            ObjectVisual::Mesh => self.model.as_ref()?.0.radius(object.bones.values()) * scale,
            ObjectVisual::Item | ObjectVisual::WieldItem => self.item.as_ref()?.radius * scale,
            ObjectVisual::Node => self.node_reach.unwrap_or(NODE_REACH * BS) * scale,
            ObjectVisual::Cube => Vec3::splat(BS / 2.0).length() * scale,
            // Players stand on their origin.
            ObjectVisual::UprightSprite => Vec2::new(size.x / 2.0, size.y).length() * BS * scale,
            // Faces the camera whatever it is attached to, and is not scaled by it either.
            ObjectVisual::Sprite | ObjectVisual::Unknown => {
                billboard_size(object).length() * BS / 2.0
            }
        })
    }
}

/// The joints of a model that is being drawn.
struct Posing<'a> {
    model: &'a DrawModel,
    /// Where they are in the space of the model.
    joints: &'a [Mat4],
    /// Where the palettes of the model begin in [`ModelFrame::bones`].
    first_bone: u32,
}

impl<'a> Posing<'a> {
    /// Adds the matrices of the bones that vertices follow.
    fn new(
        model: &'a DrawModel,
        poses: &'a Poses,
        object: ObjectId,
        out: &mut ModelFrame,
    ) -> Option<Self> {
        let joints = poses.animator(object)?.joint_transforms();
        let first_bone = out.bones.len() as u32;
        let bones = model.palettes.iter().flatten().map(|joint| usize::from(*joint));
        out.bones.extend(bones.map(|j| joints[j] * model.model.joints[j].inverse_bind));
        Some(Posing { model, joints, first_bone })
    }

    fn bones(&self, palette: usize) -> std::ops::Range<u32> {
        let (before, rest) = self.model.palettes.split_at(palette);
        let start = self.first_bone + before.iter().map(Vec::len).sum::<usize>() as u32;
        start..start + rest.first().map_or(0, Vec::len) as u32
    }
}

/// Adds the draw calls of a mesh that shows the object's own textures.
fn draw_surfaces(
    surfaces: &[Surface],
    base: &ModelDraw,
    posing: Option<&Posing>,
    is_linear: bool,
    assets: &mut Assets,
    out: &mut ModelFrame,
) {
    for Surface { part, image, is_blended } in surfaces {
        let Some(image) = assets.image(image).or_else(|| assets.image(NOTHING)) else { continue };
        let mut draw = ModelDraw {
            indices: part.indices.clone(),
            texture: ModelTexture::Image { id: image.id, linear: is_linear, repeat: part.repeat },
            ..base.clone()
        };
        if *is_blended {
            draw.stage = Stage::Blended;
            draw.blend = Blend::Alpha;
        }
        if let Some(posing) = posing {
            draw.bones = part.palette.map(|palette| posing.bones(palette));
            if let Some(joint) = part.joint {
                let joint = posing.joints[usize::from(joint)];
                draw.world *= joint;
                draw.clip *= joint;
            }
        }
        out.draws.push(draw);
    }
}

/// Adds the draw calls of an item or a node. They are shaded whatever the object's properties
/// say, and do not follow its settings for textures.
fn draw_item(model: &ItemModel, base: &ModelDraw, info: &FrameInfo, out: &mut ModelFrame) {
    let world = base.world * Mat4::from_scale(model.scale);
    let clip = info.clip * world;
    out.draws.extend(model.parts.iter().map(|part| ModelDraw {
        stage: if part.blend == Blend::Alpha { Stage::Blended } else { Stage::Solid },
        mesh: part.mesh,
        indices: part.indices.clone(),
        texture: part.texture,
        blend: part.blend,
        cull_back: part.cull_back,
        depth_bias: part.depth_bias,
        shaded: true,
        world,
        clip,
        ..base.clone()
    }));
}
