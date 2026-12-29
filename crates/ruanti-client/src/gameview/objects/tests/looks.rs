//! Which meshes, textures and switches each visual is drawn with.
use super::*;
use glam::I16Vec2;
use ruanti_types::{ItemDef, ItemImage, ItemType, NodeDef, NodeDefs};

const STONE: u16 = 300;

/// A model of three squares side by side, each a material of its own.
fn three_squares() -> Vec<u8> {
    let squares = [0.0, 10.0, 20.0].map(|x| [Vec3::X * x]);
    let materials: Vec<&[Vec3]> = squares.iter().map(|s| &s[..]).collect();
    b3d::file(b3d::joint("all", Vec3::ZERO, &[b3d::squares(&materials)]))
}

fn three_squares_with(textures: &[&str]) -> World {
    let mut world = World::with(ObjectProperties {
        mesh: "three.b3d".into(),
        ..looks(ObjectVisual::Mesh, textures)
    });
    world.files.insert("three.b3d".into(), three_squares());
    world
}

/// Gives the world a node and an item with pictures.
fn define_items(world: &mut World) {
    let mut stone = NodeDef { name: "test:stone".into(), ..Default::default() };
    for tile in &mut stone.tiles {
        tile.name = RED.into();
    }
    let mut nodes = NodeDefs::default();
    nodes.insert(STONE, stone);
    world.visuals = NodeVisuals::build(
        &nodes,
        &TextureSettings::default(),
        &mut world.node_textures.provider(&mut world.source),
        &(),
    );
    world.game.nodes = Arc::new(nodes);

    let picture = |name: &str| ItemImage { name: name.into(), ..Default::default() };
    let mut items = ItemDefs::default();
    for item in [
        ItemDef { name: "unknown".into(), inventory_image: picture(BLUE), ..Default::default() },
        ItemDef { name: "test:stone".into(), kind: ItemType::Node, ..Default::default() },
        ItemDef {
            name: "test:stick".into(),
            kind: ItemType::Craft,
            inventory_image: picture(RED),
            wield_image: picture("[fill:2x4:#00ff00"),
            wield_scale: Vec3::new(1.0, 2.0, 1.0),
            ..Default::default()
        },
    ] {
        items.items.insert(item.name.clone(), item);
    }
    items.aliases.insert("old:stick".into(), "test:stick".into());
    world.game.items = Arc::new(items);
}

#[test]
fn can_live_in_a_bevy_resource() {
    fn is_shareable<T: Send + Sync + 'static>() {}
    is_shareable::<ObjectView>();
}

#[test]
fn a_cube_shows_a_texture_on_each_side() {
    let textures =
        [RED, GREEN, BLUE, "[fill:1x1:#111111", "[fill:1x1:#222222", "[fill:1x1:#333333"];
    let mut world = World::with(ObjectProperties {
        visual_size: Vec3::new(2.0, 1.0, 0.5),
        ..looks(ObjectVisual::Cube, &textures)
    });
    let frame = world.draw();
    assert_eq!(world.shown(&frame), textures.map(|t| world.image(t)));
    let sides = [Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];
    for (draw, side) in frame.draws.iter().zip(sides) {
        for corner in world.corners(&frame, draw) {
            // One node is ten units, and the cube is ten nodes away.
            let place = (corner - Vec3::Z * 100.0) / Vec3::new(10.0, 5.0, 2.5);
            assert_near(place.abs(), Vec3::ONE);
            assert!((place.dot(side) - 1.0).abs() < 1e-3, "{place} is not on the side {side}");
        }
        assert_eq!(world.faces_camera(&frame, draw), side == Vec3::NEG_Z);
        assert_eq!((draw.stage, draw.blend), (Stage::Solid, Blend::Clip));
        assert!(draw.cull_back && draw.shaded && !draw.depth_bias && draw.bones.is_none());
        assert_eq!(draw.uv, WHOLE_TEXTURE);
    }

    world.change(1, |p| p.backface_culling = false);
    assert!(world.draw().draws.iter().all(|draw| !draw.cull_back));
    assert_eq!(world.sent, 1, "the mesh is the same all the time");
}

#[test]
fn sides_with_the_same_texture_are_drawn_together() {
    let mut world = World::with(looks(ObjectVisual::Cube, &[RED, RED, RED, GREEN]));
    let frame = world.draw();
    // Nothing takes the place of textures that are missing, not even the last one.
    let expected = [RED, GREEN, "no_texture.png"].map(|t| world.image(t));
    assert_eq!(world.shown(&frame), expected);
    let counts: Vec<_> = frame.draws.iter().map(|draw| draw.indices.len()).collect();
    assert_eq!(counts, [18, 6, 12]);
}

#[test]
fn the_texture_modifier_goes_onto_every_texture() {
    let mut world = World::with(looks(ObjectVisual::Cube, &[RED, GREEN]));
    world.object(1).set_texture_modifier("^[opacity:0".into());
    let frame = world.draw();
    let expected = [RED, GREEN, "no_texture.png"].map(|t| world.image(&format!("{t}^[opacity:0")));
    assert_eq!(world.shown(&frame), expected);

    // The flash of damage comes and goes the same way.
    world.object(1).set_texture_modifier(String::new());
    world.object(1).hp = 10;
    world.game.objects.set_hp(1, 7);
    let frame = world.draw();
    assert_eq!(world.shown(&frame)[0], world.image(&format!("{RED}^[brighten")));
    world.step(1.0);
    let frame = world.draw();
    assert_eq!(world.shown(&frame)[0], world.image(RED));
}

#[test]
fn textures_can_change() {
    let mut world = World::with(looks(ObjectVisual::Sprite, &[RED]));
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image(RED)]);
    world.change(1, |p| p.textures = vec![GREEN.into()]);
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image(GREEN)]);
    world.change(1, |p| p.textures.clear());
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image("no_texture.png")]);
    // A visual that a later version may add.
    world.change(1, |p| p.visual = ObjectVisual::Unknown);
    world.object(1).set_texture_modifier("^[opacity:0".into());
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image("unknown_object.png")]);
}

#[test]
fn sprites_face_the_way_the_camera_looks() {
    for direction in [Vec3::Z, Vec3::new(1.0, 0.7, -2.0), Vec3::new(-3.0, -2.0, 0.1), Vec3::Y] {
        let mut world = World::new();
        // Far out, where positions are drawn relative to an offset.
        let eye = Vec3::new(-1234.0, 517.0, 4321.0);
        world.camera = camera(eye, direction);
        let place = eye + direction.normalize() * 8.0;
        world.add(
            1,
            place,
            ObjectProperties {
                visual_size: Vec3::new(3.0, 2.0, 7.0),
                ..looks(ObjectVisual::Sprite, &[RED])
            },
        );
        let frame = world.draw();
        let [draw] = &frame.draws[..] else { panic!("one sprite is one draw call") };
        assert!(world.faces_camera(&frame, draw) && draw.cull_back);
        assert!((draw.distance - 80.0).abs() < 0.1);

        let corners = world.corners(&frame, draw);
        let middle = corners.iter().fold(Vec3::ZERO, |sum, c| sum + *c) / 6.0;
        let across = world.camera.up.cross(world.camera.direction).normalize();
        let up = world.camera.direction.cross(across);
        for corner in &corners {
            let from_middle = *corner - place * BS;
            // Positions out there are only good to a thirtieth of a unit.
            assert!(from_middle.dot(world.camera.direction).abs() < 0.1);
            assert!((from_middle.dot(across).abs() - 15.0).abs() < 0.1);
            assert!((from_middle.dot(up).abs() - 10.0).abs() < 0.1);
        }
        assert!(middle.distance(place * BS) < 6.0);

        // The picture stands upright: its top left corner is the top left on the screen.
        let mesh = &world.gpu[&draw.mesh];
        let first = mesh.indices.iter().position(|i| mesh.vertices[*i as usize].uv == [0.0, 0.0]);
        let top_left = corners[first.unwrap()] - place * BS;
        assert!(top_left.dot(across) < 0.0 && top_left.dot(up) > 0.0);
    }
}

#[test]
fn a_sprite_without_a_size_is_one_unit() {
    let mut world = World::with(ObjectProperties {
        visual_size: Vec3::new(0.0, 2.0, 0.0),
        ..looks(ObjectVisual::Sprite, &[RED])
    });
    let frame = world.draw();
    let corners = world.corners(&frame, &frame.draws[0]);
    let size = corners[0] - corners[1];
    assert_near(size.abs(), Vec3::new(1.0, 20.0, 0.0));
}

#[test]
fn a_sprite_sheet_shows_one_cell() {
    for visual in [ObjectVisual::Sprite, ObjectVisual::UprightSprite] {
        let mut world = World::with(ObjectProperties {
            spritediv: I16Vec2::new(4, 2),
            initial_sprite_basepos: I16Vec2::new(3, 1),
            ..looks(visual, &[RED])
        });
        assert_eq!(world.draw().draws[0].uv, [0.25, 0.5, 0.75, 0.5]);
        world.object(1).set_sprite(I16Vec2::new(1, 0), 2, 0.1, false);
        assert_eq!(world.draw().draws[0].uv, [0.25, 0.5, 0.25, 0.0]);
        world.step(0.11);
        assert_eq!(world.draw().draws[0].uv, [0.25, 0.5, 0.25, 0.5]);
    }
    // Servers can send anything.
    let mut world = World::with(ObjectProperties {
        spritediv: I16Vec2::ZERO,
        ..looks(ObjectVisual::Sprite, &[RED])
    });
    assert_eq!(world.draw().draws[0].uv, WHOLE_TEXTURE);
}

#[test]
fn an_upright_sprite_has_a_front_and_a_back() {
    let mut world = World::with(ObjectProperties {
        visual_size: Vec3::new(1.0, 3.0, 1.0),
        ..looks(ObjectVisual::UprightSprite, &[RED, GREEN])
    });
    // Its front looks along +Z, away from the camera.
    let frame = world.draw();
    let images = [world.image(RED), world.image(GREEN)];
    assert_eq!(world.shown(&frame), images);
    let facing: Vec<_> = frame.draws.iter().map(|d| world.faces_camera(&frame, d)).collect();
    assert_eq!(facing, [false, true]);
    world.camera = camera(Vec3::new(0.0, 0.0, 20.0), Vec3::NEG_Z);
    let frame = world.draw();
    let facing: Vec<_> = frame.draws.iter().map(|d| world.faces_camera(&frame, d)).collect();
    assert_eq!(facing, [true, false]);
    let size = |corners: &[Vec3]| {
        let low = corners.iter().fold(Vec3::INFINITY, |a, b| a.min(*b));
        let high = corners.iter().fold(Vec3::NEG_INFINITY, |a, b| a.max(*b));
        (low, high)
    };
    let (low, high) = size(&world.corners(&frame, &frame.draws[0]));
    assert_near(low, Vec3::new(-5.0, -15.0, 100.0));
    assert_near(high, Vec3::new(5.0, 15.0, 100.0));

    // Without a second texture the first is on both sides.
    world.change(1, |p| p.textures.truncate(1));
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [images[0]]);
    assert_eq!(frame.draws[0].indices.len(), 12);

    // Players stand on their feet. Backfaces are never shown, whatever the properties say.
    let properties = ObjectProperties {
        backface_culling: false,
        visual_size: Vec3::new(1.0, 2.0, 1.0),
        ..looks(ObjectVisual::UprightSprite, &[RED])
    };
    world.add_named(2, "someone", Vec3::new(5.0, 0.0, 10.0), properties);
    let frame = world.draw();
    let draw = &frame.draws[1];
    assert!(draw.cull_back);
    let (low, high) = size(&world.corners(&frame, draw));
    assert_near(low, Vec3::new(45.0, 0.0, 100.0));
    assert_near(high, Vec3::new(55.0, 20.0, 100.0));
}

#[test]
fn a_model_takes_its_textures_by_slot() {
    let mut world = three_squares_with(&[RED, "", BLUE]);
    let frame = world.draw();
    // What has no texture is black.
    let expected = [RED, NOTHING, BLUE].map(|t| world.image(t));
    assert_eq!(world.shown(&frame), expected);
    assert!(frame.draws.iter().all(|draw| draw.cull_back && draw.shaded));
    assert!(frame.draws.iter().all(|draw| world.faces_camera(&frame, draw)));
    let repeats =
        |draw: &ModelDraw| matches!(draw.texture, ModelTexture::Image { repeat: true, .. });
    assert!(frame.draws.iter().all(repeats));

    // An empty string leaves the texture that is there, until the visual is made again.
    world.change(1, |p| p.textures = ["", GREEN, ""].map(String::from).into());
    let frame = world.draw();
    let expected = [RED, GREEN, BLUE].map(|t| world.image(t));
    assert_eq!(world.shown(&frame), expected);
    world.change(1, |p| p.backface_culling = false);
    let frame = world.draw();
    let expected = [NOTHING, GREEN, NOTHING].map(|t| world.image(t));
    assert_eq!(world.shown(&frame), expected);
    assert!(frame.draws.iter().all(|draw| !draw.cull_back));
}

#[test]
fn the_last_texture_covers_what_is_left_of_a_model() {
    let mut world = three_squares_with(&[RED]);
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image(RED)]);
    assert_eq!(frame.draws[0].indices.len(), 18);
    let mut world = three_squares_with(&[RED, GREEN]);
    let frame = world.draw();
    let expected = [RED, GREEN].map(|t| world.image(t));
    assert_eq!(world.shown(&frame), expected);
    let mut world = three_squares_with(&[]);
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image(NOTHING)]);
}

#[test]
fn only_textures_one_can_see_through_are_blended() {
    let glass = format!("{GREEN}^[opacity:100");
    let mut world = three_squares_with(&[RED, &glass, BLUE]);
    let kinds = |frame: &ModelFrame| -> Vec<_> {
        frame.draws.iter().map(|draw| (draw.stage, draw.blend)).collect()
    };
    let solid = (Stage::Solid, Blend::Clip);
    assert_eq!(kinds(&world.draw()), [solid; 3]);
    world.change(1, |p| p.use_texture_alpha = true);
    let frame = world.draw();
    assert_eq!(kinds(&frame), [solid, (Stage::Blended, Blend::Alpha), solid]);
    assert_eq!(frame.draws[1].distance, 100.0);

    // An image that comes late may turn out to be one of them. This one is a single texel, red
    // and half transparent.
    world.change(1, |p| p.textures = ["late.png", GREEN, BLUE].map(String::from).into());
    assert_eq!(kinds(&world.draw()), [solid; 3]);
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 208,
        0, 0, 4, 129, 1, 128, 44, 85, 206, 176, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    world.arrive("late.png", MediaKind::Image, png.to_vec());
    assert_eq!(kinds(&world.draw()), [(Stage::Blended, Blend::Alpha), solid, solid]);
}

#[test]
fn light_and_shading() {
    let mut world = World::with(looks(ObjectVisual::Cube, &[RED]));
    let color = |world: &mut World, param1| {
        world.light(param1);
        world.step(1.0);
        world.draw().draws[0].color
    };
    // Half of the brightness is kept for mixing, and alpha is the share of daylight.
    const FULL: f32 = 127.0 / 255.0;
    assert_eq!(color(&mut world, 0x0F), [FULL, FULL, FULL, 1.0]);
    assert_eq!(color(&mut world, 0xF0), [FULL, FULL, FULL, 0.0]);
    assert_eq!(color(&mut world, 0x00), [0.0; 4]);
    assert!(world.draw().draws[0].shaded);

    world.change(1, |p| p.shaded = false);
    assert!(!world.draw().draws[0].shaded);
    // What glows is not shaded either, and shines by itself.
    world.change(1, |p| (p.shaded, p.glow) = (true, 5));
    let glowing = color(&mut world, 0x00);
    assert!(glowing[0] > 0.02 && glowing[3] == 0.0, "{glowing:?}");
    assert!(!world.draw().draws[0].shaded);

    // A negative glow leaves the light out from the beginning.
    let properties = ObjectProperties { glow: -1, ..looks(ObjectVisual::Cube, &[RED]) };
    let mut world = World::with(properties);
    assert_eq!(color(&mut world, 0x00), [1.0; 4]);
    assert!(!world.draw().draws[0].shaded);
}

#[test]
fn textures_are_smooth_only_if_the_user_wants_it() {
    let is_linear = |world: &mut World| {
        matches!(world.draw().draws[0].texture, ModelTexture::Image { linear: true, .. })
    };
    let mut world = World::with(looks(ObjectVisual::Sprite, &[RED]));
    assert!(!is_linear(&mut world));
    let filter = TextureFilter { bilinear: true, ..Default::default() };
    world.node_textures.reset(filter, &mut world.cmds);
    world.source.set_mesh_filter(NodeTextures::mesh_filter(filter));
    assert!(is_linear(&mut world));
    let filtered = |name: &str| format!("{name}^[applyfiltersformesh");
    let frame = world.draw();
    assert_eq!(world.shown(&frame), [world.image(&filtered(RED))]);
    // What has no texture is still black.
    world.files.insert("three.b3d".into(), three_squares());
    world.change(1, |p| {
        (p.visual, p.mesh) = (ObjectVisual::Mesh, "three.b3d".into());
        p.textures = ["", RED, ""].map(String::from).into();
    });
    let frame = world.draw();
    let expected = [NOTHING.to_owned(), filtered(RED), NOTHING.to_owned()].map(|t| world.image(&t));
    assert_eq!(world.shown(&frame), expected);
}

/// Servers can send any numbers and any text. The result need not make sense.
#[test]
fn nonsense_does_no_harm() {
    let mut world = World::new();
    define_items(&mut world);
    world.files.insert("three.b3d".into(), three_squares());
    let visuals = [
        ObjectVisual::Cube,
        ObjectVisual::Sprite,
        ObjectVisual::UprightSprite,
        ObjectVisual::Mesh,
        ObjectVisual::Item,
        ObjectVisual::WieldItem,
        ObjectVisual::Node,
        ObjectVisual::Unknown,
    ];
    let texts =
        ["", "^", "[", "^[", "test:stick 99999", "return {\"\\0\"}", "three.b3d", "\u{1F411}"];
    let numbers = [0.0, -1.0, f32::NAN, f32::INFINITY, f32::MIN_POSITIVE, f32::MAX];
    let mut id = 0;
    for visual in visuals {
        for (i, number) in numbers.into_iter().enumerate() {
            id += 1;
            let text = |n: usize| texts[(usize::from(id) + n) % texts.len()].to_owned();
            let whole = [0, -1, i16::MIN, i16::MAX][i % 4];
            let properties = ObjectProperties {
                visual,
                visual_size: Vec3::new(number, 1.0, number),
                textures: (0..i).map(text).collect(),
                mesh: if i % 2 == 0 { "three.b3d".into() } else { text(7) },
                wield_item: text(8),
                node: MapNode::new(whole as u16),
                spritediv: I16Vec2::new(whole, 1),
                initial_sprite_basepos: I16Vec2::splat(whole),
                glow: whole as i8,
                use_texture_alpha: i % 3 == 0,
                ..Default::default()
            };
            let place = if i == 5 { Vec3::splat(f32::NAN) } else { Vec3::Z * 10.0 };
            world.add(id, place, properties);
            world.object(id).set_texture_modifier(text(9));
        }
    }
    let mut out = ModelFrame::default();
    for _ in 0..3 {
        world.draw_into(&mut out);
        world.step(0.3);
    }
    assert!(!out.draws.is_empty());
}

#[test]
fn items_and_nodes() {
    let mut world = World::new();
    define_items(&mut world);
    let size = Vec3::splat(0.4);
    let item = |visual, name: &str| ObjectProperties {
        wield_item: name.into(),
        visual_size: size,
        // These settings are for other visuals.
        shaded: false,
        backface_culling: false,
        use_texture_alpha: true,
        ..looks(visual, &[])
    };
    let width = |draw: &ModelDraw| draw.world.x_axis.length();

    world.add(1, Vec3::Z * 10.0, item(ObjectVisual::WieldItem, "test:stick 5"));
    let frame = world.draw();
    assert!(!frame.draws.is_empty());
    for draw in &frame.draws {
        assert!(matches!(draw.texture, ModelTexture::Tiles { .. }));
        assert!(draw.shaded && draw.stage == Stage::Solid);
        // Images are 40 units wide, and the visual size counts half.
        assert!((width(draw) - 40.0 * 0.2).abs() < 1e-3);
        assert!((draw.world.y_axis.length() - 80.0 * 0.2).abs() < 1e-3);
        assert_near(draw.world.w_axis.truncate(), Vec3::Z * 100.0);
    }
    // The same item once more needs no other mesh, whatever name it goes by.
    let sent = world.sent;
    world.add(2, Vec3::Z * 10.0, item(ObjectVisual::WieldItem, "old:stick"));
    let twice = world.draw();
    assert_eq!((world.sent, twice.draws.len()), (sent, 2 * frame.draws.len()));
    assert_eq!(twice.draws[0].mesh, twice.draws[frame.draws.len()].mesh);
    // The visual `item` does not use the wield image.
    world.change(2, |p| p.visual = ObjectVisual::Item);
    let other = world.draw();
    assert_ne!(other.draws[0].mesh, other.draws.last().unwrap().mesh);

    // The item can be named by the first texture, as in old mods.
    world.change(2, |p| {
        *p = item(ObjectVisual::WieldItem, "");
        p.textures = vec!["old:stick".into()];
    });
    let legacy = world.draw();
    assert_eq!(legacy.draws[0].mesh, legacy.draws.last().unwrap().mesh);
    world.change(2, |p| p.textures = vec!["test:stone".into()]);
    let stone = world.draw();
    assert_ne!(stone.draws[0].mesh, stone.draws.last().unwrap().mesh);
    // Nodes are 30 units wide, and their meshes have a size of ten.
    assert!((width(stone.draws.last().unwrap()) - 3.0 * 0.2).abs() < 1e-3);

    // A node as an object takes the whole visual size.
    world.change(2, |p| {
        *p = item(ObjectVisual::Node, "");
        p.node = MapNode::new(STONE);
    });
    let node = world.draw();
    let last = node.draws.last().unwrap();
    assert!((width(last) - 0.4).abs() < 1e-3 && last.shaded && last.cull_back);

    // The meshes belong to someone else, who may throw them away.
    let before = world.sent;
    let mut items = std::mem::take(&mut world.items);
    world.with_assets(|assets| items.clear(assets));
    world.receive();
    assert!(!world.draw().draws.is_empty());
    assert!(world.sent > before);
}

#[test]
fn an_item_can_change_or_be_empty() {
    let mut world = World::new();
    define_items(&mut world);
    // Mineclonia shows what a player holds like this, and nothing for an empty hand.
    let properties =
        ObjectProperties { wield_item: "test:stone".into(), ..looks(ObjectVisual::WieldItem, &[]) };
    world.add(1, Vec3::Z * 10.0, properties);
    let stone = world.draw().draws[0].mesh;
    world.change(1, |p| (p.wield_item, p.is_visible) = (String::new(), false));
    assert!(world.draw().draws.is_empty());
    world.change(1, |p| (p.wield_item, p.is_visible) = ("test:stick".into(), true));
    assert_ne!(world.draw().draws[0].mesh, stone);
    world.change(1, |p| p.wield_item = "test:stone".into());
    assert_eq!(world.draw().draws[0].mesh, stone);
    // An unknown item has a picture of its own.
    world.change(1, |p| p.wield_item = "gone:thing".into());
    assert_ne!(world.draw().draws[0].mesh, stone);
}

#[test]
fn nothing_is_drawn_without_item_definitions() {
    let mut world = World::with(looks(ObjectVisual::WieldItem, &["test:stick"]));
    world.game.items = Arc::default();
    assert!(world.draw().draws.is_empty());
}

#[test]
fn a_visual_can_become_another() {
    let mut world = three_squares_with(&[RED, GREEN, BLUE]);
    define_items(&mut world);
    assert_eq!(world.draw().draws.len(), 3);
    world.change(1, |p| p.visual = ObjectVisual::Cube);
    assert_eq!(world.draw().draws.len(), 4);
    world.change(1, |p| (p.visual, p.wield_item) = (ObjectVisual::Item, "test:stick".into()));
    assert!(matches!(world.draw().draws[0].texture, ModelTexture::Tiles { .. }));
    world.change(1, |p| p.visual = ObjectVisual::Mesh);
    let frame = world.draw();
    let expected = [RED, GREEN, BLUE].map(|t| world.image(t));
    assert_eq!(world.shown(&frame), expected);
}
