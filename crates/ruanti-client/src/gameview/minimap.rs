//! The minimap: follows the map, the player and the mode the player chose, and leaves its
//! picture for the 2D layer, which draws it where the HUD wants it.
use crate::pictures::{MinimapPicture, Pictures};
use glam::{I16Vec3, Vec3};
use ruanti_fx::{Minimap, MinimapKind, MinimapMode};
use ruanti_game::{Game, GameEvent};
use ruanti_mesh::{Image, NodeVisuals};
use ruanti_tex::TextureSource;
use ruanti_types::{BS, Color};

/// Seconds between two looks at whether the map has to be drawn again. Walking changes it
/// with every node, and drawing it takes a few milliseconds.
const UPDATE_INTERVAL: f32 = 0.2;
/// How many blocks are taken over per frame, so that switching the map on stalls no frame.
const BLOCKS_PER_FRAME: usize = 48;
/// A round map is lit from another side once the player has turned this many degrees...
const RELIGHT_DEGREES: f32 = 2.0;
/// ...but not more often than this, in seconds.
const RELIGHT_INTERVAL: f32 = 1.0 / 30.0;
/// Sides of the picture: the smaller one is enough for a map of up to this many pixels.
const SIDES: [u32; 2] = [256, 512];

const MASK_ROUND: &str = "minimap_mask_round.png";
const MASK_SQUARE: &str = "minimap_mask_square.png";

/// What the picture was last made from.
#[derive(Clone, Copy)]
struct Made {
    revision: u32,
    side: u32,
    yaw: f32,
}

pub struct MinimapView {
    map: Minimap,
    /// The game's modes that `map` was given.
    seen: Option<ruanti_game::Minimap>,
    /// Whether the mode in use is made from the blocks of the map.
    follows_blocks: bool,
    /// Blocks to take over, the next one last.
    waiting: Vec<I16Vec3>,
    /// The images that give the map its shape may be other ones now.
    masks_due: bool,
    since_update: f32,
    since_light: f32,
    made: Option<Made>,
    version: u64,
    positions: Vec<Vec3>,
}

impl Default for MinimapView {
    fn default() -> Self {
        Self::new()
    }
}

fn image_of(source: &mut TextureSource, name: &str) -> Option<Image> {
    let image = source.get(name)?;
    let pixels = image.rgba.as_chunks().0.iter().map(|&[r, g, b, a]| Color::argb(a, r, g, b));
    Some(Image { size: glam::UVec2::new(image.width, image.height), pixels: pixels.collect() })
}

/// The game's mode for [`Minimap`]. A kind that this client does not know shows the frame
/// with nothing in it.
fn mode_of(mode: &ruanti_proto::MinimapMode) -> MinimapMode {
    let kind = MinimapKind::from_wire(mode.kind);
    MinimapMode {
        kind: kind.unwrap_or(MinimapKind::Surface),
        label: mode.label.clone(),
        size: if kind.is_some() { mode.size } else { 0 },
        texture: mode.texture.clone(),
        scale: mode.scale,
    }
}

fn yaw_distance(a: f32, b: f32) -> f32 {
    let turn = (a - b).rem_euclid(360.0);
    turn.min(360.0 - turn)
}

impl MinimapView {
    pub fn new() -> Self {
        MinimapView {
            // The shape comes from the game with the modes; scanning twice as high is
            // Luanti's default.
            map: Minimap::new(true, true),
            seen: None,
            follows_blocks: false,
            waiting: Vec::new(),
            masks_due: true,
            since_update: UPDATE_INTERVAL,
            since_light: RELIGHT_INTERVAL,
            made: None,
            version: 0,
            positions: Vec::new(),
        }
    }

    /// Call for every event of the game.
    pub fn event(&mut self, event: &GameEvent) {
        match event {
            GameEvent::BlockLoaded(position) if self.follows_blocks => self.waiting.push(*position),
            GameEvent::BlocksChanged(positions) if self.follows_blocks => {
                self.waiting.extend(positions);
            }
            GameEvent::BlocksUnloaded(positions) if self.follows_blocks => {
                positions.iter().for_each(|p| self.map.remove_block(*p));
            }
            GameEvent::Media(item) if item.name == MASK_ROUND || item.name == MASK_SQUARE => {
                self.masks_due = true;
            }
            _ => {}
        }
    }

    /// Call once per frame. Leaves the picture in `pictures` while the 2D layer shows a
    /// minimap, and nothing otherwise.
    pub fn frame(
        &mut self,
        dtime: f32,
        game: &Game,
        visuals: &NodeVisuals,
        source: &mut TextureSource,
        base_loaded: bool,
        pictures: &mut Pictures,
    ) {
        if self.seen.as_ref() != Some(&game.minimap) {
            let modes = game.minimap.modes.iter().map(mode_of);
            self.map.set_modes(modes, game.minimap.selected);
            self.map.set_round(game.minimap.round);
            self.seen = Some(game.minimap.clone());
            // Whatever the mode is now, it is to show at once.
            self.since_update = UPDATE_INTERVAL;
        }
        self.follow_blocks(game);

        let shown = pictures.minimap_shown.filter(|_| self.map.is_visible());
        let Some(shown) = shown else {
            // Nobody looks at it. The blocks are still followed, so that it is right as
            // soon as somebody does.
            pictures.minimap = None;
            self.made = None;
            self.since_update = UPDATE_INTERVAL;
            return;
        };
        if std::mem::take(&mut self.masks_due) && base_loaded {
            let mut mask =
                |name| source.is_known_source_image(name).then(|| image_of(source, name)).flatten();
            let (round, square) = (mask(MASK_ROUND), mask(MASK_SQUARE));
            self.map.set_masks(round.as_ref(), square.as_ref());
        } else if !base_loaded {
            self.masks_due = true;
        }

        let yaw = game.player.yaw;
        self.map.set_player(game.player.position(), yaw);
        self.since_update += dtime;
        if self.since_update >= UPDATE_INTERVAL
            && self.map.update(&game.nodes, visuals, &mut |name| image_of(source, name))
        {
            self.since_update = 0.0;
        }

        // The picture: made again for another map, another size, or another light.
        let side = if shown.max_element() <= SIDES[0] as f32 { SIDES[0] } else { SIDES[1] };
        let now = Made { revision: self.map.revision(), side, yaw };
        self.since_light += dtime;
        let is_due = match self.made {
            None => true,
            Some(made) if (made.revision, made.side) != (now.revision, now.side) => true,
            Some(made) => {
                self.map.is_round()
                    && self.map.mode().kind == MinimapKind::Surface
                    && self.since_light >= RELIGHT_INTERVAL
                    && yaw_distance(made.yaw, yaw) >= RELIGHT_DEGREES
            }
        };
        let picture = pictures.minimap.get_or_insert_with(MinimapPicture::default);
        if is_due || picture.side != side {
            self.made = Some(now);
            self.since_light = 0.0;
            self.version += 1;
            self.map.picture(side as usize, &mut picture.rgba);
            picture.side = side;
            picture.version = self.version;
        }
        picture.round = self.map.is_round();
        picture.map_rotation = self.map.map_rotation();
        picture.player_rotation = self.map.player_rotation();

        // Marks for players and whatever else asks for one.
        self.positions.clear();
        // An object that is switched off has nothing in the scene that a mark could follow.
        let marked = |o: &&ruanti_sim::objects::Object| {
            o.properties.show_on_minimap && o.properties.is_visible
        };
        let marked = game.objects.iter().filter(marked);
        self.positions.extend(marked.map(|o| Vec3::from(o.pose().translation)));
        self.map.markers(self.positions.iter().copied(), &mut picture.markers);
    }

    /// Keeps the minimap's copy of the map up to date while a mode needs it.
    fn follow_blocks(&mut self, game: &Game) {
        let mode = self.map.mode();
        let needed =
            matches!(mode.kind, MinimapKind::Surface | MinimapKind::Radar) && mode.size > 0;
        if needed != self.follows_blocks {
            self.follows_blocks = needed;
            self.waiting.clear();
            self.map.clear_blocks();
            if needed {
                // What is near the player shows first.
                let here = (game.player.position() / (16.0 * BS)).floor().as_i16vec3();
                let far = |p: &I16Vec3| (p.as_ivec3() - here.as_ivec3()).length_squared();
                self.waiting.extend(game.map.iter().map(|(position, _)| position));
                self.waiting.sort_unstable_by_key(|p| std::cmp::Reverse(far(p)));
            }
        }
        for _ in 0..BLOCKS_PER_FRAME {
            let Some(position) = self.waiting.pop() else { break };
            if let Some(block) = game.map.block(position) {
                self.map.update_block(position, block.data(), &game.nodes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texarray::TextureFilter;
    use crate::textures::NodeTextures;
    use glam::Vec2;
    use ruanti_game::{Display, Login, Settings};
    use ruanti_mesh::TextureSettings;
    use ruanti_sim::objects::ObjectInit;
    use ruanti_types::{
        CONTENT_AIR, CONTENT_UNKNOWN, MapBlock, MapNode, NODES_PER_BLOCK, ObjectProperties,
    };
    use std::collections::HashMap;

    struct World {
        game: Game,
        visuals: NodeVisuals,
        source: TextureSource,
        view: MinimapView,
        pictures: Pictures,
    }

    fn block(content: u16) -> MapBlock {
        MapBlock {
            nodes: Box::new([MapNode { content, param1: 0, param2: 0 }; NODES_PER_BLOCK]),
            is_underground: false,
            generated: true,
            lighting_complete: 0xFFFF,
            meta: HashMap::new(),
        }
    }

    impl World {
        /// Flat ground of four by four blocks under the player, who stands at the origin
        /// and has not asked for the minimap yet.
        fn new() -> Self {
            let login =
                Login { protocol_version: 51, serialization_version: 29, send_interval: 0.09 };
            let mut source = TextureSource::default();
            let mut node_textures = NodeTextures::new(256, TextureFilter::default());
            let mut game = Game::new("me", login, Settings::default(), Display::default());
            let visuals = NodeVisuals::build(
                &game.nodes,
                &TextureSettings::default(),
                &mut node_textures.provider(&mut source),
                &(),
            );
            for x in -2..2 {
                for z in -2..2 {
                    game.map.insert_block(I16Vec3::new(x, -1, z), block(CONTENT_UNKNOWN));
                    game.map.insert_block(I16Vec3::new(x, 0, z), block(CONTENT_AIR));
                }
            }
            let (view, pictures) = (MinimapView::new(), Pictures::default());
            World { game, visuals, source, view, pictures }
        }

        fn frame(&mut self, dtime: f32) {
            let (game, source) = (&self.game, &mut self.source);
            self.view.frame(dtime, game, &self.visuals, source, true, &mut self.pictures);
        }

        fn picture(&self) -> &MinimapPicture {
            self.pictures.minimap.as_ref().unwrap()
        }

        /// The colour in the picture over a place of the map, given in nodes from the player
        /// towards east and north.
        fn pixel(&self, east: i32, north: i32) -> [u8; 4] {
            let picture = self.picture();
            let side = picture.side as i32;
            let (x, y) = (side / 2 + east * side / 256, side / 2 - 1 - north * side / 256);
            let at = ((y * side + x) * 4) as usize;
            picture.rgba[at..at + 4].try_into().unwrap()
        }
    }

    #[test]
    fn the_picture_is_made_while_a_minimap_is_drawn() {
        let mut world = World::new();
        // The 2D layer draws a minimap, but the player has it switched off.
        world.pictures.minimap_shown = Some(Vec2::splat(200.0));
        world.frame(0.02);
        assert!(world.pictures.minimap.is_none());
        assert!(!world.view.follows_blocks);

        // Surface mode, 256 nodes across: the blocks are taken over and the map shows.
        world.game.minimap.selected = 1;
        world.game.player.yaw = 30.0;
        world.frame(0.02);
        assert!(world.view.follows_blocks && world.view.waiting.is_empty());
        let picture = world.picture();
        assert_eq!((picture.side, picture.rgba.len()), (256, 256 * 256 * 4));
        assert_eq!((picture.version, picture.round), (1, true));
        assert_eq!((picture.map_rotation, picture.player_rotation), (330.0, 0.0));
        assert!(picture.markers.is_empty());
        // Ground where there are blocks, nothing known beyond them; it does not let the
        // world behind it through entirely, and neither does the reference.
        assert_eq!(world.pixel(0, 0)[3], 240);
        assert_ne!(&world.pixel(0, 0)[..3], [0; 3]);
        assert_eq!(world.pixel(20, -20), world.pixel(0, 0));
        assert_eq!(world.pixel(40, 0), [0, 0, 0, 240]);
        // Outside of the round shape.
        assert_eq!(world.pixel(-125, 125), [0; 4]);

        // A small turn moves the map but not the light on it.
        world.game.player.yaw = 31.0;
        world.frame(0.05);
        assert_eq!((world.picture().version, world.picture().map_rotation), (1, 329.0));
        // A larger one does, once.
        world.game.player.yaw = 36.0;
        world.frame(0.05);
        assert_eq!(world.picture().version, 2);
        world.frame(0.05);
        assert_eq!(world.picture().version, 2);

        // A larger minimap on the screen gets the larger picture.
        world.pictures.minimap_shown = Some(Vec2::splat(300.0));
        world.frame(0.02);
        assert_eq!((world.picture().side, world.picture().version), (512, 3));
        assert_eq!(world.picture().rgba.len(), 512 * 512 * 4);
        assert_eq!(world.pixel(0, 0)[3], 240);

        // The world changes: a block of the ground is dug away.
        let gone = I16Vec3::new(0, -1, 0);
        world.game.map.insert_block(gone, block(CONTENT_AIR));
        world.view.event(&GameEvent::BlocksChanged(vec![gone]));
        world.frame(0.3);
        assert_eq!(world.picture().version, 4);
        assert_eq!(world.pixel(5, 5), [0, 0, 0, 240]);
        assert_eq!(world.pixel(-5, 5)[3], 240);
        assert_ne!(&world.pixel(-5, 5)[..3], [0; 3]);
        // Unloaded blocks leave the map as well.
        world.view.event(&GameEvent::BlocksUnloaded(vec![I16Vec3::new(-1, -1, 0)]));
        world.frame(0.3);
        assert_eq!(world.pixel(-5, 5), [0, 0, 0, 240]);
        assert_ne!(&world.pixel(-5, -5)[..3], [0; 3]);

        // A square map stays as it is while the player turns; the player's mark turns.
        world.game.minimap.round = false;
        world.frame(0.02);
        let version = world.picture().version;
        assert!(!world.picture().round);
        assert_eq!((world.picture().map_rotation, world.picture().player_rotation), (0.0, 36.0));
        world.game.player.yaw = 150.0;
        world.frame(0.3);
        assert_eq!((world.picture().version, world.picture().player_rotation), (version, 150.0));

        // Objects that ask for it are marked, unless they are switched off: only the one
        // that stands ten nodes to the north.
        let mut add = |id, east: f32, north: f32, marked: bool, visible: bool| {
            let position = Vec3::new(east, 0.0, north) * BS;
            let init = ObjectInit { id, position, ..Default::default() };
            let properties = ObjectProperties {
                show_on_minimap: marked,
                is_visible: visible,
                ..Default::default()
            };
            world.game.objects.add(init).unwrap().set_properties(properties, true);
        };
        add(7, 0.0, 10.0, true, true);
        add(8, 30.0, 0.0, true, false);
        add(9, -30.0, 0.0, false, true);
        world.frame(0.02);
        assert_eq!(world.picture().markers, [Vec2::new(0.5, 0.5 - 10.0 / 256.0)]);

        // Nobody draws it any more: no picture, but the blocks are still followed.
        world.pictures.minimap_shown = None;
        world.frame(0.02);
        assert!(world.pictures.minimap.is_none() && world.view.follows_blocks);
        world.pictures.minimap_shown = Some(Vec2::splat(200.0));
        world.frame(0.02);
        assert_eq!(world.picture().side, 256);

        // Switched off: the copy of the map goes too.
        world.game.minimap.selected = 0;
        world.frame(0.02);
        assert!(world.pictures.minimap.is_none() && !world.view.follows_blocks);
    }

    #[test]
    fn switching_on_takes_the_blocks_over_bit_by_bit() {
        let mut world = World::new();
        for x in -8..8 {
            for z in -8..8 {
                world.game.map.insert_block(I16Vec3::new(x, -1, z), block(CONTENT_UNKNOWN));
            }
        }
        world.pictures.minimap_shown = Some(Vec2::splat(200.0));
        world.game.minimap.selected = 1;
        world.game.minimap.round = false;
        world.frame(0.02);
        // 256 blocks of ground and 16 of air: the nearest ones first.
        assert_eq!(world.view.waiting.len(), 272 - BLOCKS_PER_FRAME);
        assert_ne!(&world.pixel(0, 0)[..3], [0; 3]);
        assert_eq!(world.pixel(120, 120), [0, 0, 0, 240]);
        // Blocks that arrive meanwhile come in as well.
        world.game.map.insert_block(I16Vec3::new(0, -2, 0), block(CONTENT_UNKNOWN));
        world.view.event(&GameEvent::BlockLoaded(I16Vec3::new(0, -2, 0)));
        for _ in 0..40 {
            world.frame(0.02);
        }
        assert!(world.view.waiting.is_empty());
        assert_ne!(&world.pixel(120, 120)[..3], [0; 3]);
    }

    #[test]
    fn modes_this_client_does_not_know_show_nothing() {
        let mode = |kind| ruanti_proto::MinimapMode {
            kind,
            label: "x".into(),
            size: 64,
            texture: "t.png".into(),
            scale: 2,
        };
        let known = mode_of(&mode(2));
        assert_eq!((known.kind, known.size, known.scale), (MinimapKind::Radar, 64, 2));
        assert_eq!((known.label.as_str(), known.texture.as_str()), ("x", "t.png"));
        let unknown = mode_of(&mode(9));
        assert_eq!((unknown.kind, unknown.size), (MinimapKind::Surface, 0));

        assert_eq!(yaw_distance(350.0, 10.0), 20.0);
        assert_eq!(yaw_distance(-170.0, 170.0), 20.0);
        assert_eq!(yaw_distance(725.0, 5.0), 0.0);
    }
}
