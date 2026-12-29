//! What the `model[]` element of a form shows: a model, and a camera that goes round it. In the
//! inventory that is the player. This is Luanti's `GUIScene` without the element itself: the
//! background, turning the model with the mouse, and the clock of the animation belong to the GUI.
//!
//! The picture is drawn without the graphics card, see [`crate::draw2d::soft`], so that the 2D
//! layer can show it like any other image.
use crate::draw2d::soft::{ClipCorner, Mode, Picture, Surface, Texels};
use glam::camera::lh::{proj::directx, view};
use glam::{Mat4, UVec2, Vec2, Vec3};
use ruanti_model::{Animator, Buffer, Model, TrackAnim, TrackId, Wrap};
use ruanti_tex::TextureSource;
use ruanti_types::Aabb;
use std::collections::HashMap;
use std::sync::Arc;

/// What the camera sees from top to bottom, in degrees, and between which distances.
const FOV: f32 = 30.0;
const NEAR: f32 = 1.0;
const FAR: f32 = 3000.0;

/// The longest side a picture can have, in pixels.
const MAX_SIDE: u32 = 1024;

/// Models with more vertices or triangles than this are not shown. The files come from the
/// server, and each triangle costs time in every picture.
const MAX_VERTICES: usize = 1 << 18;
const MAX_TRIANGLES: usize = 1 << 18;

/// How many pixels the triangles of a model may look at: this many times each pixel of the
/// picture, and some more for finely made models in small pictures. After that the picture stays
/// as it is. Otherwise a few thousand triangles as large as the picture would stop the page.
const MAX_LAYERS: u64 = 64;
const SPARE_PIXELS: u64 = 1 << 22;

/// Models that are kept. A form has a handful of them, but each new form can name others.
const MAX_MODELS: usize = 64;

/// What the graphics card reads where a texture does not exist.
const NO_IMAGE: Texels = Texels { size: UVec2::ONE, rgba: &[0, 0, 0, 255] };
/// For materials that only show the colours of their vertices.
const WHITE: Texels = Texels { size: UVec2::ONE, rgba: &[255; 4] };

/// What a `model[]` element of a form shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene<'a> {
    /// Name of the model file.
    pub mesh: &'a str,
    /// Texture strings, one per material of the model.
    pub textures: &'a [String],
    /// Pitch and yaw in degrees, as in `ruanti_types::DrawCmd::Model`.
    pub rotation: Vec2,
    /// Animation frame, already advanced.
    pub frame: f32,
    /// Pixels of the visible part of the element.
    pub size: UVec2,
}

/// The size of the picture that [`Previews::draw`] makes for an element of this size. It is the
/// same, unless one side is longer than 1024 pixels: then the longer one gets 1024, and the
/// picture is to be shown enlarged.
pub fn picture_size(element: UVec2) -> UVec2 {
    let longest = element.max_element();
    if longest <= MAX_SIDE {
        return element;
    }
    let scaled = element.as_dvec2() * (f64::from(MAX_SIDE) / f64::from(longest));
    // However narrow the element is, its picture has at least one pixel.
    scaled.round().as_uvec2().max(element.min(UVec2::ONE))
}

struct Known {
    /// `None` if the file cannot be read, so that this is found out only once.
    model: Option<Arc<Model>>,
    /// Which picture needed it last, see [`Previews::pictures`].
    last_used: u64,
    /// The log already says that this model is too much to be drawn.
    reported: bool,
}

/// Draws scenes. Keeps the models it has read, so that one that turns is not read again in every
/// frame.
#[derive(Default)]
pub struct Previews {
    models: HashMap<String, Known>,
    /// How many pictures were asked for so far.
    pictures: u64,
}

impl Previews {
    /// RGBA pixels, row by row from the top, alpha not multiplied in: solid where the model is,
    /// empty everywhere else. `None` when the model file is missing or cannot be read, or when
    /// the size is zero.
    ///
    /// The picture has the size that [`picture_size`] gives for `scene.size`. That is
    /// `scene.size` itself as long as no side is longer than 1024 pixels.
    pub fn draw(
        &mut self,
        scene: &Scene,
        files: &HashMap<String, Vec<u8>>,
        source: &mut TextureSource,
    ) -> Option<Vec<u8>> {
        if scene.size.min_element() == 0 {
            return None;
        }
        let known = self.known(scene.mesh, files)?;
        let model = known.model.as_ref()?;
        let mut picture = Picture::new(picture_size(scene.size));
        if let Some(camera) = camera(model.bounds, scene.size.as_vec2(), scene.rotation)
            && !paint(&mut picture, model, scene, camera, source)
            && !std::mem::replace(&mut known.reported, true)
        {
            log::warn!("forms show only a part of the model {:?}: it is too much", scene.mesh);
        }
        Some(picture.into_rgba())
    }

    /// The number of the last frame of the animation that [`Previews::draw`] shows, 0 for a
    /// model without any. `None` when the model file is missing or cannot be read.
    pub fn last_frame(&mut self, mesh: &str, files: &HashMap<String, Vec<u8>>) -> Option<f32> {
        let model = self.known(mesh, files)?.model.as_ref()?;
        Some(model.animations.first().map_or(0.0, |animation| animation.end_frame))
    }

    /// A media file arrived or changed: what was made from it is read again.
    pub fn forget(&mut self, file: &str) {
        self.models.remove(file);
    }

    fn known(&mut self, name: &str, files: &HashMap<String, Vec<u8>>) -> Option<&mut Known> {
        let bytes = files.get(name)?;
        self.pictures += 1;
        if !self.models.contains_key(name) {
            if self.models.len() >= MAX_MODELS {
                let oldest = self.models.iter().min_by_key(|(_, known)| known.last_used);
                if let Some(oldest) = oldest.map(|(name, _)| name.clone()) {
                    self.models.remove(&oldest);
                }
            }
            let model = read(name, bytes)
                .inspect_err(|e| log::warn!("forms do not show the model {name:?}: {e}"))
                .ok();
            let known = Known { model: model.map(Arc::new), last_used: 0, reported: false };
            self.models.insert(name.to_owned(), known);
        }
        let known = self.models.get_mut(name)?;
        known.last_used = self.pictures;
        Some(known)
    }
}

fn read(name: &str, bytes: &[u8]) -> Result<Model, String> {
    let model = Model::load(name, bytes).map_err(|e| e.to_string())?;
    let vertices: usize = model.buffers.iter().map(|b| b.positions.len()).sum();
    let triangles: usize = model.buffers.iter().map(|b| b.indices.len() / 3).sum();
    if vertices > MAX_VERTICES || triangles > MAX_TRIANGLES {
        return Err(format!("{vertices} vertices and {triangles} triangles are too many"));
    }
    Ok(model)
}

/// Where the camera is, one unit away from the middle of the model. Without any rotation it sees
/// the side that faces -Z. A yaw of 90 degrees takes it to the side of -X, a positive pitch takes
/// it down.
fn direction(rotation: Vec2) -> Vec3 {
    let at = |pitch: f32, yaw: f32| {
        let (pitch_sin, pitch_cos) = pitch.to_radians().sin_cos();
        let (yaw_sin, yaw_cos) = yaw.to_radians().sin_cos();
        Vec3::new(pitch_cos * yaw_sin, -pitch_sin, pitch_cos * yaw_cos)
    };
    // Not more than 60 degrees up or down. Upwards that is written as 300, so a negative pitch
    // is not held back here.
    let limit = |pitch: f32| if pitch < 90.0 { pitch.min(60.0) } else { pitch.max(300.0) };
    let place = at(limit(rotation.x), 180.0 + rotation.y);
    // But Luanti then works the angles out again from the place of the camera, now from 0 to
    // 360, and limits them once more. That also turns the camera round if it went over the top.
    let pitch = (-place.y).atan2(place.x.hypot(place.z)).to_degrees();
    let pitch = if pitch < 0.0 { pitch + 360.0 } else { pitch };
    let limited = limit(pitch);
    if limited == pitch { place } else { at(limited, place.x.atan2(place.z).to_degrees()) }
}

/// Leads from the space of the model to clip space, for a model that takes up `bounds` at rest
/// and an element of this size. `None` for a model without any extent.
fn camera(bounds: Aabb, element: Vec2, rotation: Vec2) -> Option<Mat4> {
    let (extent, middle) = (bounds.extent(), bounds.center());
    let width = extent.x.max(extent.z);
    let aspect = element.x / element.y;
    // The height that is seen at a distance of one.
    let seen = 2.0 * (FOV.to_radians() * 0.5).tan();
    // Whatever is closer to the edge, the width or the height, just fits in the plane through
    // the middle. Half the width more, and the model fits when it turns.
    let fitting = if element.x / width < element.y / extent.y {
        width / (seen * aspect)
    } else {
        extent.y / seen
    };
    let distance = fitting + 0.5 * width;
    if !(distance > 0.0 && distance.is_finite() && middle.is_finite()) {
        return None;
    }
    let rotation = if rotation.is_finite() { rotation } else { Vec2::ZERO };
    let view = view::look_at_mat4(direction(rotation) * distance, Vec3::ZERO, Vec3::Y);
    let projection = directx::perspective(FOV.to_radians(), aspect, NEAR, FAR);
    Some(projection * view * Mat4::from_translation(-middle))
}

/// The model as its first animation has it at this frame, or at rest if it has none.
fn pose(model: &Arc<Model>, frame: f32) -> Animator {
    let mut animator = Animator::new(Arc::clone(model));
    let frame = if frame.is_finite() { frame } else { 0.0 };
    // A track that loops would begin again at its last frame.
    let still = TrackAnim { frame, looped: false, ..TrackAnim::new(0.0, f32::INFINITY, 0.0) };
    if animator.play(&TrackId::Index(0), still).is_ok() {
        animator.advance(0.0);
    }
    animator
}

/// Draws the model. `false` if that took too long and a part of it is missing.
fn paint(
    picture: &mut Picture,
    model: &Arc<Model>,
    scene: &Scene,
    camera: Mat4,
    source: &mut TextureSource,
) -> bool {
    let animator = pose(model, scene.frame);
    let size = picture.size();
    let mut left = u64::from(size.x) * u64::from(size.y) * MAX_LAYERS + SPARE_PIXELS;
    let texture = |buffer: &Buffer| scene.textures.get(buffer.texture_slot as usize);

    // Materials that the form has no texture for stay as they are in the file: solid, in the
    // colours of their vertices, and without a back. Luanti draws them before the others, with
    // a shader that knows nothing of joints that move single vertices.
    let plain = Surface {
        texels: WHITE,
        mode: Mode::Opaque,
        cull_back: true,
        clamp_u: false,
        clamp_v: false,
    };
    for (i, buffer) in model.buffers.iter().enumerate().filter(|(_, b)| texture(b).is_none()) {
        let place = camera * animator.buffer_transform(i);
        let corner = |(position, color): (&Vec3, &ruanti_types::Color)| ClipCorner {
            pos: place * position.extend(1.0),
            uv: Vec2::ZERO,
            color: color.rgba(),
        };
        let corners: Vec<_> = buffer.positions.iter().zip(&buffer.colors).map(corner).collect();
        if !triangles(picture, &buffer.indices, &corners, &plain, &mut left) {
            return false;
        }
    }

    // The others show their texture without any light, and from behind as well. Whatever is not
    // entirely empty is solid.
    for (buffer, (positions, _)) in model.buffers.iter().zip(animator.skin()) {
        let Some(name) = texture(buffer) else { continue };
        let image = source.get(name);
        let texels = image.as_ref().map_or(NO_IMAGE, |image| Texels {
            size: UVec2::new(image.width, image.height),
            rgba: &image.rgba,
        });
        // Luanti repeats a texture even if the file asks for mirrored ones.
        let [clamp_u, clamp_v] = buffer.wrap.map(|wrap| wrap == Wrap::ClampToEdge);
        let surface = Surface { texels, mode: Mode::ClipEmpty, cull_back: false, clamp_u, clamp_v };
        let corner = |(position, uv): (&Vec3, &Vec2)| ClipCorner {
            pos: camera * position.extend(1.0),
            uv: *uv,
            color: [255; 4],
        };
        let corners: Vec<_> = positions.iter().zip(&buffer.uvs).map(corner).collect();
        if !triangles(picture, &buffer.indices, &corners, &surface, &mut left) {
            return false;
        }
    }
    true
}

/// Draws triangles until they have looked at more than `left` pixels, and tells whether all of
/// them were drawn.
fn triangles(
    picture: &mut Picture,
    indices: &[u16],
    corners: &[ClipCorner],
    surface: &Surface,
    left: &mut u64,
) -> bool {
    for triangle in indices.as_chunks::<3>().0 {
        let [Some(a), Some(b), Some(c)] = triangle.map(|i| corners.get(usize::from(i))) else {
            continue;
        };
        let looked_at = picture.triangle_in_clip_space([*a, *b, *c], surface);
        let Some(rest) = left.checked_sub(looked_at) else { return false };
        *left = rest;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::{Bundle, MediaKind};

    const NONE: [u8; 4] = [0; 4];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255; 4];

    /// A form with one model.
    struct Form {
        previews: Previews,
        files: HashMap<String, Vec<u8>>,
        source: TextureSource,
        textures: Vec<String>,
        frame: f32,
    }

    /// A picture of it.
    #[derive(Debug, PartialEq)]
    struct Shot {
        size: UVec2,
        rgba: Vec<u8>,
    }

    impl Form {
        fn new(model: Vec<u8>, textures: &[&str]) -> Self {
            Form {
                previews: Previews::default(),
                files: HashMap::from([("model.obj".to_owned(), model)]),
                source: TextureSource::default(),
                textures: textures.iter().map(|&t| t.into()).collect(),
                frame: 0.0,
            }
        }

        fn try_draw(&mut self, mesh: &str, rotation: [f32; 2], size: [u32; 2]) -> Option<Shot> {
            let scene = Scene {
                mesh,
                textures: &self.textures,
                rotation: rotation.into(),
                frame: self.frame,
                size: size.into(),
            };
            let rgba = self.previews.draw(&scene, &self.files, &mut self.source)?;
            let size = picture_size(scene.size);
            assert_eq!(rgba.len(), size.x as usize * size.y as usize * 4);
            Some(Shot { size, rgba })
        }

        fn draw(&mut self, rotation: [f32; 2], size: [u32; 2]) -> Shot {
            self.try_draw("model.obj", rotation, size).unwrap()
        }
    }

    impl Shot {
        fn at(&self, x: u32, y: u32) -> [u8; 4] {
            self.rgba.as_chunks::<4>().0[(y * self.size.x + x) as usize]
        }

        fn covered(&self) -> usize {
            self.rgba.as_chunks::<4>().0.iter().filter(|p| **p != NONE).count()
        }

        /// The first and the last column, and the first and the last row, that show something.
        fn extent(&self) -> [[u32; 2]; 2] {
            let ends = |mut used: Vec<u32>| {
                used.sort_unstable();
                [used[0], used[used.len() - 1]]
            };
            let used = (0..self.size.y).flat_map(|y| (0..self.size.x).map(move |x| (x, y)));
            let (x, y) = used.filter(|&(x, y)| self.at(x, y) != NONE).unzip();
            [ends(x), ends(y)]
        }
    }

    /// The side of a cube that faces `out`, two units long, from the top left corner on and
    /// clockwise as seen from outside.
    fn side(out: Vec3, up: Vec3) -> [Vec3; 4] {
        let right = up.cross(-out);
        [up - right, up + right, right - up, -up - right].map(|corner| out + corner)
    }

    /// Two by two units without any depth, facing the camera.
    fn square() -> [Vec3; 4] {
        side(Vec3::NEG_Z, Vec3::Y).map(|corner| corner.with_z(0.0))
    }

    /// An `.obj` file in which every quad is a material of its own and shows its texture upright.
    /// In such files X points the other way, triangles go round the other way, and V goes up.
    fn obj(quads: &[[Vec3; 4]]) -> Vec<u8> {
        let mut text = String::new();
        for (i, quad) in quads.iter().enumerate() {
            text += &format!("g quad{i}\n");
            for (corner, uv) in quad.iter().zip(["0 1", "1 1", "1 0", "0 0"]) {
                text += &format!("v {} {} {}\nvt {uv}\n", -corner.x, corner.y, corner.z);
            }
            text += "f -1/-1 -2/-2 -3/-3 -4/-4\n";
        }
        text.into_bytes()
    }

    #[test]
    fn a_square_lands_where_the_camera_shows_it() {
        let texture = "[combine:2x2:0,0=[fill\\:1x1\\:#ff0000:1,0=[fill\\:1x1\\:#00ff00\
                       :0,1=[fill\\:1x1\\:#0000ff:1,1=[fill\\:1x1\\:#ffffff";
        let mut form = Form::new(obj(&[square()]), &[texture]);
        let shot = form.draw([0.0, 0.0], [100, 100]);
        // The camera is 2 / (2 tan 15) + 1 = 4.73 units away. There it sees 1.27 units to each
        // side of the middle, so the square ends 39.4 pixels away from it.
        for (x, y) in (0..100).flat_map(|y| (0..100).map(move |x| (x, y))) {
            let inside = [x, y].iter().all(|v| (11..89).contains(v));
            let texel = [[RED, GREEN], [BLUE, WHITE]][y as usize / 50][x as usize / 50];
            assert_eq!(shot.at(x, y), if inside { texel } else { NONE }, "at {x}, {y}");
        }
        // Seen from behind it is there as well, the other way round.
        let shot = form.draw([0.0, 180.0], [100, 100]);
        assert_eq!([shot.at(30, 30), shot.at(70, 30)], [GREEN, RED]);
    }

    /// The numbers are from Luanti 5.17: its own `GUIScene` drew this model on a video driver
    /// that prints where the corners go. To get them again, compile `guiScene.cpp` with what
    /// `ruanti-model/tests/reference/build.sh` compiles, and have `drawMeshBuffer` of a
    /// `CNullDriver` multiply the corners with the three transforms it was given.
    #[test]
    fn the_camera_stands_where_luanti_puts_it() {
        let file = b"v -3 1 2\nv 5 2 -1\nv 1 9 0.5\nv 2 3 7\nf 1 2 3\nf 1 3 4\nf 2 4 3\nf 1 4 2\n";
        let model = read("model.obj", file).unwrap();
        // Rotation and size, then x and y of each corner, from -1 to 1 across the picture.
        type Row = ([f32; 2], [f32; 2], [[f32; 2]; 4]);
        let rows: [Row; 8] = [
            (
                [0.0, 0.0],
                [100.0, 100.0],
                [[0.83270, -0.83270], [-1.00005, -0.75003], [0.0, 0.90873], [-0.16278, -0.32555]],
            ),
            (
                [-10.0, 200.0],
                [256.0, 384.0],
                [
                    [-0.86096, -0.56177],
                    [0.41873, -0.24103],
                    [-0.17089, 0.57921],
                    [0.55272, -0.40922],
                ],
            ),
            (
                [45.0, -30.0],
                [300.0, 200.0],
                [
                    [0.52406, -0.21265],
                    [-0.86202, -0.25700],
                    [-0.15377, 0.80442],
                    [0.13887, -0.77470],
                ],
            ),
            (
                [80.0, 10.0],
                [77.0, 501.0],
                [
                    [1.02415, -0.06692],
                    [-0.81891, 0.09748],
                    [0.10199, 0.14920],
                    [-0.40266, -0.15702],
                ],
            ),
            (
                [-80.0, 10.0],
                [256.0, 384.0],
                [
                    [0.77496, -0.28280],
                    [-0.68099, -0.77139],
                    [0.11201, -0.02274],
                    [-0.31332, 0.28123],
                ],
            ),
            (
                [120.0, 50.0],
                [256.0, 384.0],
                [[0.60136, 0.01165], [0.10546, -0.90983], [0.48459, 0.10262], [-0.71494, 0.07242]],
            ),
            (
                [-100.0, 50.0],
                [256.0, 384.0],
                [
                    [-0.65219, -0.53379],
                    [-0.08677, 0.39663],
                    [-0.45178, 0.53340],
                    [0.76235, -0.35143],
                ],
            ),
            (
                [400.0, 725.0],
                [1000.0, 31.0],
                [
                    [0.02970, -0.62308],
                    [-0.03075, 0.13295],
                    [0.00129, 0.88869],
                    [-0.00754, -0.73047],
                ],
            ),
        ];
        for (rotation, size, want) in rows {
            let camera = camera(model.bounds, size.into(), rotation.into()).unwrap();
            for (position, want) in model.buffers[0].positions.iter().zip(want) {
                let seen = camera.project_point3(*position).truncate();
                assert!(seen.distance(want.into()) < 2e-4, "{rotation:?}: {seen} is not {want:?}");
            }
        }
    }

    #[test]
    fn turning_shows_the_sides_in_their_order() {
        let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
        let sides = [side(-z, y), side(-x, y), side(z, y), side(x, y), side(y, z), side(-y, z)];
        let colors = ["ff0000", "0000ff", "00ff00", "ffff00", "ffffff", "ff00ff"];
        let textures = colors.map(|c| format!("[fill:1x1:#{c}"));
        let mut form = Form::new(obj(&sides), &textures.each_ref().map(|t| t.as_str()));
        const YELLOW: [u8; 4] = [255, 255, 0, 255];
        const PINK: [u8; 4] = [255, 0, 255, 255];
        for (yaw, want) in
            [(0.0, RED), (90.0, BLUE), (180.0, GREEN), (270.0, YELLOW), (-90.0, YELLOW)]
        {
            let shot = form.draw([0.0, yaw], [100, 100]);
            // The front of a cube goes from edge to edge.
            assert_eq!([shot.at(0, 0), shot.at(50, 50), shot.at(99, 99)], [want; 3], "{yaw}");
        }
        // Halfway between two sides the edge between them is in the middle.
        let shot = form.draw([0.0, 45.0], [100, 100]);
        assert_eq!([10, 49, 50, 90].map(|x| shot.at(x, 50)), [BLUE, BLUE, RED, RED]);
        // From below, and from above.
        let shot = form.draw([30.0, 0.0], [100, 100]);
        assert_eq!([50, 69, 71, 85].map(|y| shot.at(50, y)), [RED, RED, PINK, PINK]);
        let shot = form.draw([-30.0, 0.0], [100, 100]);
        assert_eq!([15, 28, 30, 50].map(|y| shot.at(50, y)), [WHITE, WHITE, RED, RED]);
    }

    #[test]
    fn the_camera_does_not_go_right_above_or_below() {
        let same = |a: [f32; 2], b: [f32; 2]| {
            let (a, b) = (direction(a.into()), direction(b.into()));
            assert!(a.distance(b) < 1e-5 && (a.length() - 1.0).abs() < 1e-5, "{a} is not {b}");
        };
        for pitch in [60.0, 61.0, 89.0] {
            same([pitch, 20.0], [60.0, 20.0]);
        }
        for pitch in [-60.0, -61.0, -89.0, 90.0, 200.0, 299.0, 300.0] {
            same([pitch, 20.0], [-60.0, 20.0]);
        }
        same([-59.0, 20.0], [301.0, 380.0]);
        same([400.0, 20.0], [40.0, 20.0]);
        // Over the top, which leads to the other side.
        same([-100.0, 20.0], [-60.0, 200.0]);
        let low = direction(Vec2::new(60.0, 0.0));
        assert!(low.distance(Vec3::new(0.0, -0.866_025, -0.5)) < 1e-5, "{low}");
    }

    #[test]
    fn empty_texels_are_holes_and_all_others_are_solid() {
        // The left half has no alpha.
        let half = "[combine:2x1:1,0=[fill\\:1x1\\:#00ff00";
        let mut form = Form::new(obj(&[square()]), &[half]);
        let shot = form.draw([0.0, 0.0], [100, 100]);
        assert_eq!([shot.at(30, 50), shot.at(49, 50), shot.at(50, 50)], [NONE, NONE, GREEN]);
        // The least there can be is enough.
        form.textures = vec!["[fill:1x1:#ff000001".into()];
        assert_eq!(form.draw([0.0, 0.0], [100, 100]).at(30, 50), RED);
        // What is behind a hole can be seen, whichever comes first.
        let behind = square().map(|corner| corner + Vec3::Z * 0.5);
        for (quads, textures) in [
            ([square(), behind], [half, "[fill:1x1:#0000ff"]),
            ([behind, square()], ["[fill:1x1:#0000ff", half]),
        ] {
            let shot = Form::new(obj(&quads), &textures).draw([0.0, 0.0], [100, 100]);
            assert_eq!([shot.at(30, 50), shot.at(70, 50)], [BLUE, GREEN]);
        }
    }

    #[test]
    fn a_model_is_not_stretched() {
        let mut form = Form::new(obj(&[square()]), &["[fill:1x1:#ff0000"]);
        // In a wide picture the height decides, in a high one the width.
        let [x, y] = form.draw([0.0, 0.0], [200, 100]).extent();
        assert_eq!([x, y], [[61, 138], [11, 88]]);
        let [x, y] = form.draw([0.0, 0.0], [100, 200]).extent();
        assert_eq!([x, y], [[6, 93], [56, 143]]);
        for size in [[333, 97], [64, 500], [31, 30]] {
            let [x, y] = form.draw([0.0, 0.0], size).extent();
            assert!((x[1] - x[0]).abs_diff(y[1] - y[0]) <= 1, "{size:?}: {x:?} and {y:?}");
            assert!(
                size[0].abs_diff(x[0] + x[1] + 1) <= 1 && size[1].abs_diff(y[0] + y[1] + 1) <= 1
            );
        }
    }

    #[test]
    fn materials_without_a_texture() {
        // Two squares side by side, but only one texture.
        let quads = [Vec3::NEG_X, Vec3::X].map(|to| square().map(|corner| corner + to));
        let mut form = Form::new(obj(&quads), &["[fill:1x1:#ff0000"]);
        // The other one is grey, which is what `.obj` files start from, and has no back.
        let shot = form.draw([0.0, 0.0], [100, 100]);
        assert_eq!([shot.at(30, 50), shot.at(70, 50)], [RED, [204, 204, 204, 255]]);
        let shot = form.draw([0.0, 180.0], [100, 100]);
        assert_eq!([shot.at(30, 50), shot.at(70, 50)], [NONE, RED]);
        // No name stands for no image, and that is black.
        form.textures = vec![String::new(); 2];
        for yaw in [0.0, 180.0] {
            let shot = form.draw([0.0, yaw], [100, 100]);
            assert_eq!([shot.at(30, 50), shot.at(70, 50)], [[0, 0, 0, 255]; 2]);
        }
    }

    #[test]
    fn a_frame_moves_the_model_but_not_the_camera() {
        // The square again. Within ten frames it goes half a unit to the right.
        let file = "xof 0303txt 0032
            Frame Sheet { FrameTransformMatrix { 1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1;; }
             Mesh { 4; -1;1;0;, 1;1;0;, 1;-1;0;, -1;-1;0;; 1; 4;0,1,2,3;;
              MeshTextureCoords { 4; 0;0;, 1;0;, 1;1;, 0;1;; } } }
            AnimationSet { Animation { { Sheet }
             AnimationKey { 2; 2; 0;3;0,0,0;;, 10;3;0.5,0,0;;; } } }";
        let mut form = Form::new(Vec::new(), &["[fill:1x1:#ff0000"]);
        form.files.insert("sheet.x".into(), file.into());
        let mut at = |frame: f32| {
            form.frame = frame;
            form.try_draw("sheet.x", [0.0, 0.0], [100, 100]).unwrap().extent()
        };
        assert_eq!(at(0.0), [[11, 88], [11, 88]]);
        // Half a unit is 19.7 pixels.
        assert_eq!(at(5.0), [[20, 98], [11, 88]]);
        assert_eq!(at(10.0), [[30, 99], [11, 88]]);
        // Before the first frame and after the last one it stays where it is there.
        assert_eq!([at(-3.0), at(f32::NAN)], [at(0.0); 2]);
        assert_eq!(at(1000.0), at(10.0));
    }

    #[test]
    fn what_is_too_near_or_too_far_is_not_seen() {
        let shot = |scale: f32| {
            let quad = square().map(|corner| corner * scale);
            Form::new(obj(&[quad]), &["[fill:1x1:#ff0000"]).draw([0.0, 0.0], [100, 100]).covered()
        };
        // The camera goes as near as 0.47 and as far as 4732 units. It sees from 1 to 3000.
        assert_eq!([shot(0.1), shot(1000.0)], [0, 0]);
        assert_eq!([shot(0.5), shot(600.0)], [78 * 78; 2]);
    }

    #[test]
    fn files_are_read_once_until_they_change() {
        let size = [20, 20];
        let mut form = Form::new(obj(&[square()]), &["[fill:1x1:#ff0000"]);
        assert_eq!(form.try_draw("other.obj", [0.0, 0.0], size), None);
        assert_eq!(form.try_draw("model.obj", [0.0, 0.0], [20, 0]), None);
        let before = form.draw([0.0, 0.0], size);
        assert!(before.covered() > 0);

        let wide = square().map(|corner| corner * Vec3::new(1.0, 0.2, 1.0));
        form.files.insert("model.obj".into(), obj(&[wide]));
        assert_eq!(form.draw([0.0, 0.0], size), before);
        form.previews.forget("other.obj");
        assert_eq!(form.draw([0.0, 0.0], size), before);
        form.previews.forget("model.obj");
        let after = form.draw([0.0, 0.0], size);
        assert!(after != before && after.covered() > 0);

        // The same goes for a file that cannot be read, and one that arrives late.
        form.files.insert("model.obj".into(), b"f 1 2 3".to_vec());
        form.previews.forget("model.obj");
        assert_eq!(form.try_draw("model.obj", [0.0, 0.0], size), None);
        form.files.insert("model.obj".into(), obj(&[square()]));
        form.previews.forget("model.obj");
        assert_eq!(form.draw([0.0, 0.0], size), before);
        form.files.insert("other.obj".into(), obj(&[square()]));
        assert_eq!(form.try_draw("other.obj", [0.0, 0.0], size), Some(before));
        // A file that is gone is not shown any more.
        form.files.clear();
        assert_eq!(form.try_draw("other.obj", [0.0, 0.0], size), None);
    }

    #[test]
    fn only_the_models_used_last_are_kept() {
        let mut form = Form::new(obj(&[square()]), &["[fill:1x1:#ff0000"]);
        let names: Vec<String> = (0..MAX_MODELS + 5).map(|i| format!("{i}.obj")).collect();
        for name in &names {
            form.files.insert(name.clone(), form.files["model.obj"].clone());
            form.try_draw(name, [0.0, 0.0], [4, 4]).unwrap();
            // Shown all the time.
            form.draw([0.0, 0.0], [4, 4]);
        }
        let kept = &form.previews.models;
        assert_eq!(kept.len(), MAX_MODELS);
        assert!(kept.contains_key("model.obj") && !kept.contains_key("0.obj"));
        assert!(names[6..].iter().all(|name| kept.contains_key(name)));
    }

    #[test]
    fn large_elements_get_a_smaller_picture() {
        for (element, want) in [
            ([1024, 1024], [1024, 1024]),
            ([1025, 1025], [1024, 1024]),
            ([2048, 1000], [1024, 500]),
            ([1000, 3000], [341, 1024]),
            ([5, u32::MAX], [1, 1024]),
            ([0, 5000], [0, 1024]),
            ([7, 0], [7, 0]),
        ] {
            let size = picture_size(element.into());
            assert_eq!(size.to_array(), want);
            assert_eq!(picture_size(size), size);
        }
        // The same picture at half the size.
        let mut form = Form::new(obj(&[square()]), &["[fill:1x1:#ff0000"]);
        let large = form.draw([0.0, 0.0], [2000, 1500]);
        assert_eq!(large.size, UVec2::new(1024, 768));
        assert_eq!(large, form.draw([0.0, 0.0], [1024, 768]));
    }

    #[test]
    fn nonsense_does_no_harm() {
        let mut form = Form::new(obj(&[square()]), &["[fill:1x1:#ff0000"]);
        let straight = form.draw([0.0, 0.0], [30, 30]);
        for rotation in [[f32::NAN, 0.0], [0.0, f32::INFINITY], [f32::NEG_INFINITY, f32::NAN]] {
            assert_eq!(form.draw(rotation, [30, 30]), straight);
        }
        for rotation in [[1e30, -1e30], [f32::MAX, f32::MIN], [-0.0, 1e-40]] {
            form.draw(rotation, [30, 30]);
        }
        for size in [[1, 1], [1, 5000], [5000, 1], [3, u32::MAX]] {
            form.draw([10.0, 10.0], size);
        }
        // All in one place, on a line, and too large for numbers.
        for scale in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z, Vec3::splat(1e38), Vec3::splat(1e-30)]
        {
            let quad = square().map(|corner| corner * scale + Vec3::Z * scale.z);
            let mut form = Form::new(obj(&[quad]), &["[fill:1x1:#ff0000"]);
            assert_eq!(form.draw([10.0, 10.0], [30, 30]).covered(), 0, "{scale}");
        }
    }

    #[test]
    fn too_much_work_is_cut_short() {
        // Squares that fill the picture, one before the other: too many to look at them all.
        let mut file = obj(&[square()]);
        for _ in 0..3000 {
            file.extend_from_slice(b"f 1/1 2/2 3/3 4/4 1/1 2/2 3/3 4/4 1/1 2/2 3/3 4/4\n");
        }
        let mut form = Form::new(file, &["[fill:1x1:#ff0000"]);
        assert!(form.draw([0.0, 0.0], [8, 8]).covered() > 0);
        assert!(!form.previews.models["model.obj"].reported);
        assert!(form.draw([0.0, 0.0], [64, 64]).covered() > 0);
        assert!(form.previews.models["model.obj"].reported);
    }

    const BUNDLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.run/demo-mcl/mcl.bundle");
    const CHARACTER: &str = "mcl_armor_character.b3d";

    /// The player of Mineclonia with its media. They are not part of the source code; without
    /// them there is nothing to test.
    fn character() -> Option<Form> {
        let Ok(bytes) = std::fs::read(BUNDLE) else {
            eprintln!("skipped, there is no {BUNDLE}");
            return None;
        };
        let bundle = Bundle::parse(&bytes).unwrap();
        let mut form = Form::new(Vec::new(), &["character.png", "blank.png", "blank.png"]);
        bundle.fill_textures(&mut form.source);
        let models = bundle.media.iter().filter(|m| MediaKind::of(m.0) == Some(MediaKind::Model));
        form.files = models.map(|(name, data)| ((*name).into(), data.to_vec())).collect();
        Some(form)
    }

    #[test]
    fn the_player_stands_in_the_middle() {
        let Some(mut form) = character() else { return };
        // Standing and walking, from the angle the inventory shows it and from others.
        for frame in [0.0, 40.5, 173.0] {
            form.frame = frame;
            for rotation in [[-10.0, 200.0], [0.0, 0.0], [0.0, 90.0], [25.0, 130.0]] {
                let shot = form.try_draw(CHARACTER, rotation, [256, 384]).unwrap();
                let share = shot.covered() as f32 / (256.0 * 384.0);
                assert!((0.03..0.25).contains(&share), "{frame} {rotation:?}: {share}");
                let [x, y] = shot.extent();
                let (width, height) = (x[1] - x[0] + 1, y[1] - y[0] + 1);
                assert!(height > width, "{frame} {rotation:?}: {width} x {height}");
                assert!((x[0] + x[1]).abs_diff(256) < 50, "{frame} {rotation:?}: {x:?}");
                assert!((y[0] + y[1]).abs_diff(384) < 80, "{frame} {rotation:?}: {y:?}");
                let solid = |p: &[u8; 4]| *p == NONE || p[3] == 255;
                assert!(shot.rgba.as_chunks::<4>().0.iter().all(solid));
            }
        }
        // Standing it is 17.7 units high. The camera is 57.4 away and sees 30.8 there.
        form.frame = 0.0;
        let [_, y] = form.try_draw(CHARACTER, [0.0, 180.0], [256, 384]).unwrap().extent();
        assert!((y[1] - y[0]).abs_diff(221) < 10, "{y:?}");
        // Sitting it is lower, and its legs are in front of it.
        let mut at = |frame: f32| {
            form.frame = frame;
            form.try_draw(CHARACTER, [0.0, 90.0], [256, 384]).unwrap().extent()
        };
        let ([stand_x, stand_y], [sit_x, sit_y]) = (at(0.0), at(120.0));
        assert!(sit_y[0] > stand_y[0] + 50, "{sit_y:?} and {stand_y:?}");
        assert!(sit_x[0] + 50 < stand_x[0], "{sit_x:?} and {stand_x:?}");
    }

    #[test]
    fn the_player_looks_at_the_viewer() {
        let Some(mut form) = character() else { return };
        // A skin that is red where the face is, blue on the back of the head, and white
        // elsewhere. The hat, which would cover all of the head, is left empty.
        let skin = "[combine:64x32:0,0=[fill\\:32x16\\:#ffffff:0,16=[fill\\:64x16\\:#ffffff\
                    :8,8=[fill\\:8x8\\:#ff0000:24,8=[fill\\:8x8\\:#0000ff";
        form.textures[0] = skin.into();
        let mut colors = |yaw: f32| {
            let shot = form.try_draw(CHARACTER, [-10.0, yaw], [256, 384]).unwrap();
            let count =
                |color| shot.rgba.as_chunks::<4>().0.iter().filter(|p| **p == color).count();
            [count(RED), count(BLUE)]
        };
        // The inventory's angle shows the face, a little from the side. Half a turn on it is the
        // back of the head.
        let [face, back] = colors(200.0);
        assert!(face > 2000 && back == 0, "{face} and {back}");
        let [face, back] = colors(20.0);
        assert!(face == 0 && back > 2000, "{face} and {back}");
    }

    #[test]
    #[ignore = "measures time"]
    fn how_long_a_picture_takes() {
        let Some(mut form) = character() else { return };
        // As in the inventory of a player with armour.
        form.textures[1] = "mcl_armor_chestplate_diamond.png^mcl_armor_leggings_iron.png".into();
        let mut times = Vec::new();
        for i in 0..200 {
            form.frame = i as f32 * 0.4;
            let start = std::time::Instant::now();
            let shot = form.try_draw(CHARACTER, [-10.0, 200.0 + i as f32], [256, 384]).unwrap();
            times.push(start.elapsed());
            assert!(shot.covered() > 0);
        }
        println!("the first picture, which reads the files: {:?}", times[0]);
        times.sort_unstable();
        println!("a picture of 256 x 384: {:?}, at worst {:?}", times[100], times[198]);
    }
}
