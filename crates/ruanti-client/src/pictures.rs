//! What the game draws itself for the 2D layer: the minimap, and the models that forms show.
//! The 2D layer only knows flat images, so a command for one of these is replaced by images
//! under names that no file has, and their pixels come from here when the layer asks for them.
use crate::gameview::preview::{Previews, Scene, picture_size};
use crate::hud::{ImageSource, ItemArt};
use crate::itemart::ItemArtist;
use glam::{UVec2, Vec2};
use ruanti_tex::TextureSource;
use ruanti_types::{Color, DrawCmd, ItemStack, Rect};
use std::collections::HashMap;

/// Starts the names of the images that are made here. No file of a server has such a name.
const OWN: char = '\u{1}';
/// The map itself.
const MINIMAP: &str = "\u{1}minimap";
/// The picture of a model. The place of the model among those of its list follows.
const MODEL: &str = "\u{1}model/";
/// The frames around the map.
const OVERLAY_ROUND: &str = "minimap_overlay_round.png";
const OVERLAY_SQUARE: &str = "minimap_overlay_square.png";
/// Covers the whole map and shows which way the player looks.
const PLAYER_MARKER: &str = "player_marker.png";
const OBJECT_MARKER: &str = "object_marker_red.png";
/// Half of an object's mark, as a share of the map's width.
const MARKER_HALF: f32 = 0.025;

/// The minimap as the game's view left it for the 2D layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MinimapPicture {
    /// Width and height of the picture.
    pub side: u32,
    /// RGBA, row by row from the top: the map with north up, already cut to its shape.
    pub rgba: Vec<u8>,
    /// Goes up whenever `rgba` changes.
    pub version: u64,
    pub round: bool,
    /// Degrees to turn the map and its frame, counter-clockwise.
    pub map_rotation: f32,
    /// Degrees to turn the mark of the player, counter-clockwise.
    pub player_rotation: f32,
    /// Centres of the marks of objects, as shares of the map's rectangle from its top left
    /// corner, already turned with the map.
    pub markers: Vec<Vec2>,
}

/// A model of the list that was drawn last.
struct ModelSlot {
    mesh: String,
    textures: Vec<String>,
    rotation: Vec2,
    frame: f32,
    /// Pixels of the element.
    size: UVec2,
    /// The 2D layer was told that the model looks like this now.
    told: bool,
}

impl ModelSlot {
    fn scene(&self) -> Scene<'_> {
        Scene {
            mesh: &self.mesh,
            textures: &self.textures,
            rotation: self.rotation,
            frame: self.frame,
            size: self.size,
        }
    }
}

/// The pictures that take the place of commands the 2D layer cannot draw.
#[derive(Default)]
pub struct Pictures {
    /// `None` while there is no map to show.
    pub minimap: Option<MinimapPicture>,
    /// Size in pixels of the minimap in the list that was drawn last, `None` if it had none:
    /// whoever makes the picture can leave it be then.
    pub minimap_shown: Option<Vec2>,
    /// The version of the map that the 2D layer was last told about.
    minimap_told: Option<u64>,
    /// The models of the list that was drawn last, in their order.
    models: Vec<ModelSlot>,
    previews: Previews,
}

/// An image over `rect`, drawn the way the reference draws the parts of the minimap: with a
/// linear filter. The 2D layer filters only turned images like that, and a full turn is as
/// good as none.
fn smooth(texture: &str, rect: Rect, degrees: f32) -> DrawCmd {
    let rotation = if degrees == 0.0 || !degrees.is_finite() { 360.0 } else { degrees };
    DrawCmd::Image { texture: texture.into(), rect, src: None, tint: Color::WHITE, rotation }
}

impl Pictures {
    /// Whether an image of this name is made here and not from a file.
    pub fn owns(name: &str) -> bool {
        name.starts_with(OWN)
    }

    /// Whether `list` has anything that [`Pictures::rewrite`] replaces. Other lists can be
    /// drawn as they are, after [`Pictures::nothing_shown`].
    pub fn concerns(list: &[DrawCmd]) -> bool {
        list.iter().any(|cmd| matches!(cmd, DrawCmd::Minimap { .. } | DrawCmd::Model { .. }))
    }

    /// The list that is drawn now has nothing for [`Pictures::rewrite`].
    pub fn nothing_shown(&mut self) {
        self.minimap_shown = None;
        self.models.clear();
    }

    /// A file of the server arrived or changed: a model, or an image that a model may wear.
    pub fn media_changed(&mut self, file: &str) {
        self.previews.forget(file);
        for model in &mut self.models {
            model.told = false;
        }
    }

    /// Copies `list` to `out`, with every command that is drawn from here replaced by
    /// images. `stale` gets the names of images whose pixels have changed since the 2D layer
    /// last asked for them.
    pub fn rewrite(&mut self, list: &[DrawCmd], out: &mut Vec<DrawCmd>, stale: &mut Vec<String>) {
        out.clear();
        stale.clear();
        self.minimap_shown = None;
        let mut models = 0;
        for cmd in list {
            match cmd {
                DrawCmd::Minimap { rect } => self.minimap_at(*rect, out, stale),
                DrawCmd::Model { mesh, textures, rect, rotation, frame } => {
                    let scene = Scene {
                        mesh,
                        textures,
                        rotation: if rotation.is_finite() { *rotation } else { Vec2::ZERO },
                        frame: if frame.is_finite() { *frame } else { 0.0 },
                        size: rect.size().round().as_uvec2(),
                    };
                    self.model_at(models, scene, *rect, out, stale);
                    models += 1;
                }
                other => out.push(other.clone()),
            }
        }
        self.models.truncate(models);
    }

    /// Luanti's `GUIScene`: a picture of the model as large as the element, made again
    /// whenever the model moves or the camera does.
    fn model_at(
        &mut self,
        index: usize,
        scene: Scene,
        rect: Rect,
        out: &mut Vec<DrawCmd>,
        stale: &mut Vec<String>,
    ) {
        let name = format!("{MODEL}{index}");
        let known = self.models.get(index).is_some_and(|m| m.told && m.scene() == scene);
        if !known {
            let slot = ModelSlot {
                mesh: scene.mesh.to_owned(),
                textures: scene.textures.to_vec(),
                rotation: scene.rotation,
                frame: scene.frame,
                size: scene.size,
                told: true,
            };
            // The models before this one have their slots already.
            match self.models.get_mut(index) {
                Some(old) => *old = slot,
                None => self.models.push(slot),
            }
            stale.push(name.clone());
        }
        // One pixel of the picture for each of the element: nothing to filter.
        out.push(DrawCmd::Image {
            texture: name,
            rect,
            src: None,
            tint: Color::WHITE,
            rotation: 0.0,
        });
    }

    /// Luanti's `Minimap::drawMinimap`: the map, its frame, the mark of the player, and the
    /// marks of objects on top.
    fn minimap_at(&mut self, rect: Rect, out: &mut Vec<DrawCmd>, stale: &mut Vec<String>) {
        self.minimap_shown = Some(rect.size());
        let Some(map) = &self.minimap else { return };
        if map.side == 0 || map.rgba.len() != (map.side as usize).pow(2) * 4 {
            return;
        }
        if self.minimap_told != Some(map.version) {
            self.minimap_told = Some(map.version);
            stale.push(MINIMAP.into());
        }
        out.push(smooth(MINIMAP, rect, map.map_rotation));
        let overlay = if map.round { OVERLAY_ROUND } else { OVERLAY_SQUARE };
        out.push(smooth(overlay, rect, map.map_rotation));
        out.push(smooth(PLAYER_MARKER, rect, map.player_rotation));
        let size = rect.size();
        // Whole pixels, as the reference has them. The marks are not cut off at the map's
        // edge there either.
        let half = (MARKER_HALF * size.x).trunc();
        for at in &map.markers {
            let centre = rect.min + *at * size;
            out.push(DrawCmd::Image {
                texture: OBJECT_MARKER.into(),
                rect: Rect::new((centre - half).trunc(), (centre + half).trunc()),
                src: None,
                tint: Color::WHITE,
                rotation: 0.0,
            });
        }
    }

    /// The number of the last frame of a model's animation, 0 for a model that has none, and
    /// `None` when there is no such model or its file cannot be read: what a form asks before
    /// it shows the model. `models` are the model files of the server by name.
    pub fn mesh_frames(&mut self, mesh: &str, models: &HashMap<String, Vec<u8>>) -> Option<f32> {
        self.previews.last_frame(mesh, models)
    }

    /// Size and RGBA pixels of an image that [`Pictures::rewrite`] named. `models` are the
    /// model files of the server by name, and `source` makes the textures they wear.
    pub fn image(
        &mut self,
        name: &str,
        models: &HashMap<String, Vec<u8>>,
        source: &mut TextureSource,
    ) -> Option<(UVec2, Vec<u8>)> {
        if name == MINIMAP {
            let map = self.minimap.as_ref()?;
            return Some((UVec2::splat(map.side), map.rgba.clone()));
        }
        let index: usize = name.strip_prefix(MODEL)?.parse().ok()?;
        let scene = self.models.get(index)?.scene();
        let rgba = self.previews.draw(&scene, models, source)?;
        Some((picture_size(scene.size), rgba))
    }
}

/// Answers the 2D layer's questions: about the images that are made here, and through
/// `artist` about all others and about items.
pub struct Painter<'a> {
    pub artist: ItemArtist<'a>,
    pub pictures: &'a mut Pictures,
    /// The model files of the server by name.
    pub models: &'a HashMap<String, Vec<u8>>,
}

impl ImageSource for Painter<'_> {
    fn image(&mut self, name: &str) -> Option<(UVec2, Vec<u8>)> {
        if Pictures::owns(name) {
            self.pictures.image(name, self.models, self.artist.source)
        } else {
            self.artist.image(name)
        }
    }

    fn item(&mut self, stack: &ItemStack, size: UVec2) -> Option<ItemArt> {
        self.artist.item(stack, size)
    }

    fn time(&self) -> f32 {
        self.artist.time()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, side: f32) -> Rect {
        Rect::new(Vec2::new(x, y), Vec2::new(x + side, y + side))
    }

    fn fill() -> DrawCmd {
        DrawCmd::Fill { rect: rect(0.0, 0.0, 5.0), colors: [Color::WHITE; 4] }
    }

    /// Asks for an image as the 2D layer does, on a server without any files.
    fn image(pictures: &mut Pictures, name: &str) -> Option<(UVec2, Vec<u8>)> {
        pictures.image(name, &HashMap::new(), &mut TextureSource::default())
    }

    fn images(list: &[DrawCmd]) -> Vec<(&str, Rect, f32)> {
        list.iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Image { texture, rect, rotation, src: None, tint }
                    if *tint == Color::WHITE =>
                {
                    Some((texture.as_str(), *rect, *rotation))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_minimap_becomes_images() {
        let mut pictures = Pictures::default();
        let list = [fill(), DrawCmd::Minimap { rect: rect(1000.0, 10.0, 200.0) }, fill()];
        assert!(Pictures::concerns(&list) && !Pictures::concerns(&list[..1]));
        let (mut out, mut stale) = (vec![fill()], vec!["old".to_owned()]);

        // No picture yet: nothing in its place, but the size is known for whoever makes it.
        pictures.rewrite(&list, &mut out, &mut stale);
        assert_eq!(out, [fill(), fill()]);
        assert!(stale.is_empty());
        assert_eq!(pictures.minimap_shown, Some(Vec2::splat(200.0)));
        assert_eq!(image(&mut pictures, MINIMAP), None);

        pictures.minimap = Some(MinimapPicture {
            side: 2,
            rgba: vec![9; 16],
            version: 1,
            round: true,
            map_rotation: 330.0,
            player_rotation: 0.0,
            markers: vec![Vec2::new(0.5, 0.5), Vec2::new(0.25, 1.0)],
        });
        pictures.rewrite(&list, &mut out, &mut stale);
        assert_eq!(stale, [MINIMAP]);
        assert_eq!(out.len(), 7);
        assert_eq!((&out[0], &out[6]), (&fill(), &fill()));
        let whole = rect(1000.0, 10.0, 200.0);
        // An image that is not turned still gets the linear filter: a full turn.
        assert_eq!(
            images(&out),
            [
                (MINIMAP, whole, 330.0),
                (OVERLAY_ROUND, whole, 330.0),
                (PLAYER_MARKER, whole, 360.0),
                (OBJECT_MARKER, rect(1095.0, 105.0, 10.0), 0.0),
                (OBJECT_MARKER, rect(1045.0, 205.0, 10.0), 0.0),
            ]
        );
        assert_eq!(image(&mut pictures, MINIMAP), Some((UVec2::splat(2), vec![9; 16])));
        assert!(Pictures::owns(MINIMAP) && !Pictures::owns("minimap.png"));
        assert_eq!(image(&mut pictures, "\u{1}other"), None);

        // The same picture again: nothing to fetch.
        pictures.rewrite(&list, &mut out, &mut stale);
        assert!(stale.is_empty() && out.len() == 7);

        // A square map does not turn; the player's mark does.
        let map = pictures.minimap.as_mut().unwrap();
        (map.round, map.map_rotation, map.player_rotation) = (false, 0.0, 45.0);
        map.version = 2;
        map.markers.clear();
        pictures.rewrite(&list, &mut out, &mut stale);
        assert_eq!(stale, [MINIMAP]);
        assert_eq!(
            images(&out),
            [(MINIMAP, whole, 360.0), (OVERLAY_SQUARE, whole, 360.0), (PLAYER_MARKER, whole, 45.0)]
        );

        // A picture that does not hold what it says is left out.
        pictures.minimap.as_mut().unwrap().rgba.pop();
        pictures.rewrite(&list, &mut out, &mut stale);
        assert_eq!(out, [fill(), fill()]);

        // A list without a minimap says so.
        pictures.nothing_shown();
        assert_eq!(pictures.minimap_shown, None);
    }

    /// A square of two units that faces the camera, with a red texture.
    const SQUARE: &str = "v -1 1 0\nvt 0 1\nv 1 1 0\nvt 1 1\nv 1 -1 0\nvt 1 0\nv -1 -1 0\nvt 0 0\n\
                          f -1/-1 -2/-2 -3/-3 -4/-4\n";
    const RED: &str = "[fill:1x1:#ff0000";

    fn model(x: f32, width: f32, height: f32, yaw: f32) -> DrawCmd {
        DrawCmd::Model {
            mesh: "square.obj".into(),
            textures: vec![RED.into()],
            rect: Rect::new(Vec2::new(x, 20.0), Vec2::new(x + width, 20.0 + height)),
            rotation: Vec2::new(0.0, yaw),
            frame: 0.0,
        }
    }

    #[test]
    fn a_model_becomes_a_picture() {
        let mut pictures = Pictures::default();
        let mut files = HashMap::from([("square.obj".to_owned(), SQUARE.as_bytes().to_vec())]);
        let mut source = TextureSource::default();
        let (first, second) = ("\u{1}model/0", "\u{1}model/1");
        let list = [fill(), model(100.0, 40.0, 60.0, 0.0), model(300.0, 20.0, 20.0, 0.0)];
        assert!(Pictures::concerns(&list[1..2]));
        let (mut out, mut stale) = (Vec::new(), Vec::new());

        pictures.rewrite(&list, &mut out, &mut stale);
        assert_eq!(stale, [first, second]);
        assert_eq!(out[0], fill());
        let (large, small) = (rect(100.0, 20.0, 40.0), rect(300.0, 20.0, 20.0));
        let large = Rect::new(large.min, large.max + Vec2::new(0.0, 20.0));
        assert_eq!(images(&out), [(first, large, 0.0), (second, small, 0.0)]);

        // Each picture is as large as its element, and shows the model in its middle.
        let (size, rgba) = pictures.image(first, &files, &mut source).unwrap();
        assert_eq!(size, UVec2::new(40, 60));
        let pixel = |x: usize, y: usize| rgba.as_chunks::<4>().0[y * 40 + x];
        assert_eq!([pixel(20, 30), pixel(20, 2)], [[255, 0, 0, 255], [0; 4]]);
        let (size, _) = pictures.image(second, &files, &mut source).unwrap();
        assert_eq!(size, UVec2::splat(20));
        for name in ["\u{1}model/2", "\u{1}model/", "\u{1}model/-1", "\u{1}model/0 "] {
            assert_eq!(pictures.image(name, &files, &mut source), None, "{name:?}");
        }

        // Nothing moved: the pictures stay.
        pictures.rewrite(&list, &mut out, &mut stale);
        assert!(stale.is_empty() && out.len() == 3);

        // A form asks whether the model is there, and how long its animation is.
        assert_eq!(pictures.mesh_frames("square.obj", &files), Some(0.0));
        assert_eq!(pictures.mesh_frames("other.obj", &files), None);

        // The camera of the second went on: only that one is made again.
        let turned = [fill(), model(100.0, 40.0, 60.0, 0.0), model(300.0, 20.0, 20.0, 90.0)];
        pictures.rewrite(&turned, &mut out, &mut stale);
        assert_eq!(stale, [second]);
        // From the side nothing of the square is seen.
        let (_, rgba) = pictures.image(second, &files, &mut source).unwrap();
        assert!(rgba.iter().all(|byte| *byte == 0));

        // A file arrived: whatever is shown may look different now.
        pictures.media_changed("some.png");
        pictures.rewrite(&turned, &mut out, &mut stale);
        assert_eq!(stale, [first, second]);

        // A list with fewer models forgets the others.
        pictures.rewrite(&list[..2], &mut out, &mut stale);
        assert!(stale.is_empty());
        assert_eq!(pictures.image(second, &files, &mut source), None);
        pictures.nothing_shown();
        assert_eq!(pictures.image(first, &files, &mut source), None);

        // Without its file there is no picture, until the file arrives.
        files.clear();
        pictures.rewrite(&list[..2], &mut out, &mut stale);
        assert_eq!(stale, [first]);
        assert_eq!(pictures.image(first, &files, &mut source), None);
        files.insert("square.obj".into(), SQUARE.as_bytes().to_vec());
        pictures.media_changed("square.obj");
        pictures.rewrite(&list[..2], &mut out, &mut stale);
        assert_eq!(stale, [first]);
        assert!(pictures.image(first, &files, &mut source).is_some());

        // Numbers that are none do no harm, and do not make a new picture in every frame.
        let mut odd = model(100.0, f32::NAN, 60.0, f32::NAN);
        if let DrawCmd::Model { frame, .. } = &mut odd {
            *frame = f32::INFINITY;
        }
        pictures.rewrite(std::slice::from_ref(&odd), &mut out, &mut stale);
        assert_eq!(stale, [first]);
        assert_eq!(pictures.image(first, &files, &mut source), None);
        pictures.rewrite(std::slice::from_ref(&odd), &mut out, &mut stale);
        assert!(stale.is_empty());
    }
}
