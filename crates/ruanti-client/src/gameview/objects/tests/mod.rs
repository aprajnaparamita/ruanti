//! Objects made by hand, in a game without a server. What is drawn goes through the same steps
//! as in the renderer's vertex shader, so that the tests can look at where things end up.
mod b3d;
mod looks;
mod media;
mod motion;

use super::*;
use crate::gameview::assets::{Images, MeshIds};
use crate::gameview::clip_matrix;
use crate::gpu::{GpuCmd, MAX_BONES, MeshLayout, ModelVertex};
use crate::textures::NodeTextures;
use glam::{I16Vec3, UVec2, Vec4, Vec4Swizzles};
use ruanti_fx::Fog;
use ruanti_game::{Display, Login, MediaItem, Settings};
use ruanti_mesh::{NodeVisuals, TextureSettings};
use ruanti_sim::objects::{Attachment, ObjectContext, ObjectInit};
use ruanti_tex::TextureSource;
use ruanti_types::{CONTENT_AIR, Color, MapBlock, MapNode, NODES_PER_BLOCK, ObjectProperties};

/// The name of the player whose client this is.
const ME: &str = "singleplayer";

/// Texture strings that need no files.
const RED: &str = "[fill:1x1:#ff0000";
const GREEN: &str = "[fill:1x1:#00ff00";
const BLUE: &str = "[fill:1x1:#0000ff";

struct GpuMesh {
    layout: MeshLayout,
    /// Only of meshes in the layout for models.
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
}

struct World {
    game: Game,
    view: ObjectView,
    camera: CameraFrame,
    time: f64,
    visuals: NodeVisuals,
    source: TextureSource,
    node_textures: NodeTextures,
    files: HashMap<String, Vec<u8>>,
    images: Images,
    meshes: MeshIds,
    items: ItemModels,
    cmds: Vec<GpuCmd>,
    /// The meshes that the renderer has now, and how many it was sent.
    gpu: HashMap<u32, GpuMesh>,
    sent: usize,
}

/// From the world to a space with X to the right of the camera, Y up and Z ahead.
fn look_to(eye: Vec3, direction: Vec3, up: Vec3) -> Mat4 {
    let right = up.cross(direction).normalize();
    let up = direction.cross(right);
    let axes = Mat4::from_cols(right.extend(0.0), up.extend(0.0), direction.extend(0.0), Vec4::W);
    axes.transpose() * Mat4::from_translation(-eye)
}

/// A camera at a place in the world, in nodes.
fn camera(eye: Vec3, direction: Vec3) -> CameraFrame {
    let position = eye * BS;
    let offset = (eye / 200.0).floor().as_i16vec3() * 200;
    let relative_position = position - offset.as_vec3() * BS;
    let direction = direction.normalize();
    let up = if direction.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    let (aspect, near, far) = (1.5, 1.0, 2000.0);
    let fov_y = 72.0f32.to_radians();
    let high = 1.0 / (fov_y / 2.0).tan();
    // Left-handed, with depth from -1 to 1.
    let projection = Mat4::from_cols(
        Vec4::new(high / aspect, 0.0, 0.0, 0.0),
        Vec4::new(0.0, high, 0.0, 0.0),
        Vec4::new(0.0, 0.0, (far + near) / (far - near), 1.0),
        Vec4::new(0.0, 0.0, -2.0 * near * far / (far - near), 0.0),
    );
    CameraFrame {
        offset,
        position,
        relative_position,
        direction,
        up,
        fov_x: 2.0 * (aspect * (fov_y / 2.0).tan()).atan(),
        fov_y,
        aspect,
        near,
        far,
        view_range: 200.0,
        view: look_to(relative_position, direction, up),
        projection,
    }
}

impl World {
    /// An empty world, seen from the origin towards +Z.
    fn new() -> Self {
        let login = Login { protocol_version: 51, serialization_version: 29, send_interval: 0.09 };
        let mut source = TextureSource::default();
        let mut node_textures = NodeTextures::new(256, TextureFilter::default());
        let game = Game::new(ME, login, Settings::default(), Display::default());
        let visuals = NodeVisuals::build(
            &game.nodes,
            &TextureSettings::default(),
            &mut node_textures.provider(&mut source),
            &(),
        );
        World {
            game,
            view: ObjectView::new(),
            camera: camera(Vec3::ZERO, Vec3::Z),
            time: 0.0,
            visuals,
            source,
            node_textures,
            files: HashMap::new(),
            images: Images::default(),
            meshes: MeshIds::default(),
            items: ItemModels::default(),
            cmds: Vec::new(),
            gpu: HashMap::new(),
            sent: 0,
        }
    }

    /// A world with one object ten nodes in front of the camera.
    fn with(properties: ObjectProperties) -> Self {
        let mut world = World::new();
        world.add(1, Vec3::new(0.0, 0.0, 10.0), properties);
        world
    }

    /// Adds an object at a place in nodes.
    fn add(&mut self, id: ObjectId, place: Vec3, properties: ObjectProperties) {
        self.add_named(id, "", place, properties);
    }

    /// Adds a player if there is a name.
    fn add_named(&mut self, id: ObjectId, name: &str, place: Vec3, properties: ObjectProperties) {
        let init = ObjectInit {
            id,
            name: name.into(),
            is_player: !name.is_empty(),
            position: place * BS,
            ..Default::default()
        };
        self.game.objects.add(init).unwrap().set_properties(properties, true);
        self.attach(id, 0, "", false);
        self.pose();
    }

    fn attach(&mut self, id: ObjectId, parent: ObjectId, bone: &str, force_visible: bool) {
        let (position, rotation) = (Vec3::ZERO, Vec3::ZERO);
        let attachment = Attachment { parent, bone: bone.into(), position, rotation };
        self.game.objects.attach(id, attachment, force_visible);
    }

    fn object(&mut self, id: ObjectId) -> &mut Object {
        self.game.objects.get_mut(id).unwrap()
    }

    fn change(&mut self, id: ObjectId, change: impl FnOnce(&mut ObjectProperties)) {
        let mut properties = self.object(id).properties.clone();
        change(&mut properties);
        self.object(id).set_properties(properties, true);
        self.pose();
    }

    /// Fills the map around the objects with air in this light: `param1` of the nodes.
    fn light(&mut self, param1: u8) {
        for (x, y) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
            let air = MapNode { content: CONTENT_AIR, param1, param2: 0 };
            let block = MapBlock {
                nodes: Box::new([air; NODES_PER_BLOCK]),
                is_underground: false,
                generated: true,
                lighting_complete: 0xFFFF,
                meta: HashMap::new(),
            };
            self.game.map.insert_block(I16Vec3::new(x, y, 0), block);
        }
    }

    /// A file has arrived, as the game reports it to the whole view.
    fn arrive(&mut self, name: &str, kind: MediaKind, data: Vec<u8>) {
        if kind == MediaKind::Image {
            self.source.insert_media(name, data.clone());
        } else {
            self.files.insert(name.into(), data.clone());
        }
        self.images.invalidate(name, &mut self.cmds);
        let item = MediaItem { name: name.into(), kind, data, pushed: true };
        self.view.event(&GameEvent::Media(item), &self.game);
    }

    /// Places everything, without letting time pass.
    fn pose(&mut self) {
        self.game.objects.update_poses(&*self.view.bones());
    }

    /// The part of a frame that the game does.
    fn step(&mut self, dtime: f32) {
        self.time += f64::from(dtime);
        let bones = self.view.bones();
        let context = ObjectContext {
            map: &self.game.map,
            defs: &self.game.nodes,
            curve: &self.game.light_curve,
            bones: &*bones,
            player: &self.game.player,
            fast: false,
            free_move: false,
        };
        self.game.objects.step(&context, dtime);
    }

    /// Runs `use_assets` with everything that a view gets.
    fn with_assets<T>(&mut self, use_assets: impl FnOnce(&mut Assets) -> T) -> T {
        use_assets(&mut Assets {
            visuals: &self.visuals,
            source: &mut self.source,
            node_textures: &mut self.node_textures,
            models: &self.files,
            images: &mut self.images,
            meshes: &mut self.meshes,
            cmds: &mut self.cmds,
        })
    }

    /// The part of a frame that the view does.
    fn draw(&mut self) -> ModelFrame {
        let mut out = ModelFrame::default();
        self.draw_into(&mut out);
        self.check(&out);
        out
    }

    fn draw_into(&mut self, out: &mut ModelFrame) {
        let info = FrameInfo {
            dtime: 0.0,
            time: self.time,
            camera: self.camera,
            clip: clip_matrix(&self.camera),
            screen: UVec2::new(1200, 800),
            fog: Fog { color: Color::WHITE, start: 0.0, end: 1000.0 },
            daynight_ratio: 1000,
        };
        let mut assets = Assets {
            visuals: &self.visuals,
            source: &mut self.source,
            node_textures: &mut self.node_textures,
            models: &self.files,
            images: &mut self.images,
            meshes: &mut self.meshes,
            cmds: &mut self.cmds,
        };
        self.view.frame(&info, &mut self.game, &mut assets, &mut self.items, out);
        self.receive();
    }

    /// Does what the renderer does with the commands.
    fn receive(&mut self) {
        for cmd in self.cmds.drain(..) {
            match cmd {
                GpuCmd::Mesh { id, layout, vertices, indices } => {
                    let vertices = match layout {
                        MeshLayout::Model => {
                            assert_eq!(vertices.len() % size_of::<ModelVertex>(), 0);
                            let vertices = vertices.chunks(size_of::<ModelVertex>());
                            vertices.map(bytemuck::pod_read_unaligned).collect()
                        }
                        _ => Vec::new(),
                    };
                    self.sent += 1;
                    self.gpu.insert(id, GpuMesh { layout, vertices, indices });
                }
                GpuCmd::DropMesh { id } => {
                    self.gpu.remove(&id).expect("only what was sent can be dropped");
                }
                _ => {}
            }
        }
    }

    /// What the renderer relies on.
    fn check(&self, frame: &ModelFrame) {
        for draw in &frame.draws {
            let mesh = &self.gpu[&draw.mesh];
            assert!(!draw.indices.is_empty() && draw.indices.end as usize <= mesh.indices.len());
            assert!(draw.fog && draw.world.is_finite() && draw.clip.is_finite());
            let blend = if draw.stage == Stage::Blended { Blend::Alpha } else { draw.blend };
            assert_eq!(draw.blend, blend);
            assert!(matches!(draw.stage, Stage::Solid | Stage::Blended));
            let is_image = matches!(draw.texture, ModelTexture::Image { .. });
            let layout = if is_image { MeshLayout::Model } else { MeshLayout::Node };
            assert_eq!(mesh.layout, layout);
            let clip = clip_matrix(&self.camera) * draw.world;
            assert!(clip.abs_diff_eq(draw.clip, 1e-2), "{clip} {}", draw.clip);
            let bones = draw.bones.clone().unwrap_or(0..0);
            assert!(bones.len() <= MAX_BONES && bones.end as usize <= frame.bones.len());
            if !is_image {
                continue;
            }
            for i in &mesh.indices[draw.indices.start as usize..draw.indices.end as usize] {
                let vertex = &mesh.vertices[*i as usize];
                let total: u32 = vertex.weights.iter().map(|w| u32::from(*w)).sum();
                assert!(total == 255 || total == 0);
                assert!(total == 0 || vertex.joints.iter().all(|j| usize::from(*j) < bones.len()));
                assert_eq!(vertex.color, [255; 4]);
            }
        }
    }

    /// The corners of all triangles of a draw call in the world, in BS units: what the vertex
    /// shader makes of them.
    fn corners(&self, frame: &ModelFrame, draw: &ModelDraw) -> Vec<Vec3> {
        let mesh = &self.gpu[&draw.mesh];
        let bones =
            &frame.bones[draw.bones.clone().map_or(0..0, |b| b.start as usize..b.end as usize)];
        let origin = self.camera.offset.as_vec3() * BS;
        let corner = |i: &u32| {
            let vertex = &mesh.vertices[*i as usize];
            let rest = Vec3::from(vertex.position).extend(1.0);
            let mut position = rest;
            if vertex.weights != [0; 4] {
                let shares = vertex.joints.iter().zip(vertex.weights);
                position = shares
                    .map(|(j, w)| bones[usize::from(*j)] * rest * (f32::from(w) / 255.0))
                    .sum::<Vec4>();
            }
            (draw.world * position.xyz().extend(1.0)).xyz() + origin
        };
        mesh.indices[draw.indices.start as usize..draw.indices.end as usize]
            .iter()
            .map(corner)
            .collect()
    }

    /// Whether the first triangle of a draw call faces the camera: clockwise on the screen.
    fn faces_camera(&self, frame: &ModelFrame, draw: &ModelDraw) -> bool {
        let clip = clip_matrix(&self.camera);
        let origin = self.camera.offset.as_vec3() * BS;
        let corners = self.corners(frame, draw);
        let on_screen = |i: usize| clip.project_point3(corners[i] - origin).truncate();
        let (a, b, c) = (on_screen(0), on_screen(1), on_screen(2));
        (b - a).perp_dot(c - a) < 0.0
    }

    /// The number of the image of a texture string.
    fn image(&mut self, name: &str) -> u32 {
        self.with_assets(|assets| assets.image(name)).unwrap().id
    }

    /// The images of all draw calls, in order.
    fn shown(&self, frame: &ModelFrame) -> Vec<u32> {
        let image = |draw: &ModelDraw| match draw.texture {
            ModelTexture::Image { id, .. } => id,
            ModelTexture::Tiles { .. } => panic!("this is an item"),
        };
        frame.draws.iter().map(image).collect()
    }
}

/// Properties with a visual and its textures.
fn looks(visual: ObjectVisual, textures: &[&str]) -> ObjectProperties {
    let textures = textures.iter().map(|t| t.to_string()).collect();
    ObjectProperties { visual, textures, ..Default::default() }
}

#[track_caller]
fn assert_near(a: Vec3, b: Vec3) {
    assert!(a.abs_diff_eq(b, 1e-2), "{a} is not {b}");
}
