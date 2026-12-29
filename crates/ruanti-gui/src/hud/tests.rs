//! Expected places are worked out by hand from the formulas in `client/hud.cpp`.
use super::elements::{blank, c_float};
use super::*;
use crate::ctx::{GuiContext, GuiSettings, View};
use crate::font::Fonts;
use crate::paint::TextureSizes;
use crate::widgets::testing::FONTS;
use ruanti_types::{DrawCmd, Inventory, InventoryList, ItemDefs, ItemStack, Rect, UVec2};

struct Ctx {
    items: ItemDefs,
    inventory: Inventory,
}

impl TextureSizes for Ctx {
    fn texture_size(&self, texture: &str) -> Option<UVec2> {
        match texture {
            "" | "crosshair.png" | "object_crosshair.png" => None,
            "heart.png" | "gone.png" => Some(UVec2::new(18, 18)),
            "strip.png" => Some(UVec2::new(360, 10)),
            _ => Some(UVec2::new(16, 16)),
        }
    }
}

impl GuiContext for Ctx {
    fn inventory(&self, _: &InventoryLocation) -> Option<&Inventory> {
        Some(&self.inventory)
    }
    fn items(&self) -> &ItemDefs {
        &self.items
    }
}

fn ctx() -> Ctx {
    let stack = |name: &str| ItemStack { name: name.into(), count: 1, ..Default::default() };
    let mut items = vec![ItemStack::default(); 36];
    items[0] = stack("a");
    items[7] = stack("b");
    let main = InventoryList { name: "main".into(), width: 0, items };
    Ctx { items: ItemDefs::default(), inventory: Inventory { lists: vec![main] } }
}

struct Setup {
    ctx: Ctx,
    settings: GuiSettings,
    screen: UVec2,
    now: u64,
}

impl Setup {
    fn new(width: u32, height: u32) -> Self {
        Setup { ctx: ctx(), settings: GuiSettings::default(), screen: UVec2::new(width, height), now: 0 }
    }

    fn view<'a>(&'a self, fonts: &'a Fonts) -> View<'a> {
        View { ctx: &self.ctx, fonts, settings: &self.settings, screen: self.screen, now: self.now }
    }

    fn draw(&self, hud: &mut Hud, state: &HudState) -> DrawList {
        let mut out = DrawList::new();
        hud.draw(&self.view(&FONTS), state, &mut out);
        out
    }
}

/// No crosshair, so that the list holds only what a test adds.
fn state() -> HudState<'static> {
    HudState { crosshair: false, ..Default::default() }
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::from_size(Vec2::new(x as f32, y as f32), Vec2::new(w as f32, h as f32))
}

fn images(list: &DrawList) -> Vec<(&str, Rect, Option<Rect>)> {
    list.iter()
        .filter_map(|c| match c {
            DrawCmd::Image { texture, rect, src, .. } => Some((texture.as_str(), *rect, *src)),
            _ => None,
        })
        .collect()
}

fn items(list: &DrawList) -> Vec<Rect> {
    list.iter()
        .filter_map(|c| match c {
            DrawCmd::Item { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

fn texts(list: &DrawList) -> Vec<(&str, Vec2, Color)> {
    list.iter()
        .filter_map(|c| match c {
            // Leave out the shadows.
            DrawCmd::Text { text, pos, color, .. } if color.0 & 0xffffff != 0 => {
                Some((text.as_str(), *pos, *color))
            }
            _ => None,
        })
        .collect()
}

fn image_element(texture: &str) -> HudElement {
    HudElement { text: texture.into(), scale: Vec2::ONE, ..blank(HudKind::Image) }
}

#[test]
fn image_placement_and_scaling() {
    let mut s = Setup::new(1000, 600);
    let mut hud = Hud::default();
    hud.add(
        1,
        HudElement {
            pos: Vec2::new(0.5, 0.5),
            align: Vec2::new(1.0, -1.0),
            offset: Vec2::new(10.0, -3.0),
            scale: Vec2::new(2.0, 3.0),
            ..image_element("a.png")
        },
    );
    // 16x16 scaled by (2, 3), right of and above the middle, then moved.
    let list = s.draw(&mut hud, &state());
    assert_eq!(images(&list), [("a.png", rect(510, 249, 32, 48), None)]);

    // Density 2 and hud_scaling 1.5 give a factor of 3 for sizes and offsets.
    s.settings.density = 2.0;
    hud.settings.scaling = 1.5;
    let list = s.draw(&mut hud, &state());
    assert_eq!(images(&list), [("a.png", rect(530, 147, 96, 144), None)]);

    // Negative scales are percentages of the screen and ignore the factor.
    hud.change(1, HudChange::Scale(Vec2::new(-100.0, -50.0)));
    hud.change(1, HudChange::Align(Vec2::ZERO));
    hud.change(1, HudChange::Offset(Vec2::ZERO));
    let list = s.draw(&mut hud, &state());
    assert_eq!(images(&list), [("a.png", rect(0, 150, 1000, 300), None)]);
}

#[test]
fn statbar_with_halves() {
    let s = Setup::new(1280, 720);
    let mut hud = Hud::default();
    let bar = HudElement {
        pos: Vec2::new(0.5, 1.0),
        text: "heart.png".into(),
        text2: "gone.png".into(),
        number: 3,
        item: 8,
        size: Vec2::splat(24.0),
        offset: Vec2::new(-265.0, -90.0),
        ..blank(HudKind::Statbar)
    };
    hud.add(1, bar.clone());
    let list = s.draw(&mut hud, &state());
    let src = |x, w| Some(rect(x, 0, w, 18));
    assert_eq!(
        images(&list),
        [
            ("heart.png", rect(375, 630, 24, 24), None),
            ("heart.png", rect(399, 630, 12, 24), src(0, 9)),
            ("gone.png", rect(411, 630, 12, 24), src(9, 9)),
            ("gone.png", rect(423, 630, 24, 24), None),
            ("gone.png", rect(447, 630, 24, 24), None),
        ]
    );

    // Right to left the bar starts at the same place and grows leftwards.
    hud.change(1, HudChange::Dir(1));
    hud.change(1, HudChange::Item(3));
    let list = s.draw(&mut hud, &state());
    assert_eq!(
        images(&list),
        [("heart.png", rect(375, 630, 24, 24), None), ("heart.png", rect(363, 630, 12, 24), src(9, 9))]
    );

    // Without a size the picture's own is used, scaled like the offset.
    hud.change(1, HudChange::Size(Vec2::ZERO));
    hud.change(1, HudChange::Number(2));
    hud.change(1, HudChange::Item(2));
    hud.settings.scaling = 2.0;
    let list = s.draw(&mut hud, &state());
    assert_eq!(images(&list), [("heart.png", rect(110, 540, 36, 36), None)]);
}

#[test]
fn legacy_hotbar_and_parameters() {
    let s = Setup::new(1280, 720);
    let mut hud = Hud::default();
    let old = HudState { protocol: 45, wield_index: 7, ..state() };
    // Slots of 48 with a padding of 4: 8 * 56 = 448 wide, 4 above the bottom.
    let list = s.draw(&mut hud, &old);
    assert_eq!(items(&list), [rect(420, 664, 48, 48), rect(812, 664, 48, 48)]);
    // The selected slot has a red frame, and every slot a dark ground.
    let fills = |c: Color| {
        list.iter().filter(|d| matches!(d, DrawCmd::Fill { colors, .. } if colors[0] == c)).count()
    };
    assert_eq!((fills(Color::argb(255, 255, 0, 0)), fills(Color::argb(128, 0, 0, 0))), (4, 8));

    hud.set_param(HudParam::HotbarImage("bar.png".into()));
    hud.set_param(HudParam::HotbarSelectedImage("sel.png".into()));
    hud.set_param(HudParam::HotbarItemCount(33));
    let list = s.draw(&mut hud, &old);
    assert_eq!(
        images(&list),
        [("bar.png", rect(414, 658, 452, 60), None), ("sel.png", rect(804, 656, 64, 64), None)]
    );

    hud.set_param(HudParam::HotbarItemCount(1));
    assert_eq!(items(&s.draw(&mut hud, &old)), [rect(616, 664, 48, 48)]);

    // Newer servers send the hotbar themselves, and the flag removes the legacy one.
    assert!(s.draw(&mut hud, &state()).is_empty());
    hud.set_flags(0, hud_flags::HOTBAR);
    assert!(s.draw(&mut hud, &old).is_empty());
}

#[test]
fn hotbar_wraps_on_a_narrow_screen() {
    let s = Setup::new(400, 600);
    let mut hud = Hud::default();
    hud.add(
        1,
        HudElement { pos: Vec2::new(0.5, 1.0), align: Vec2::new(0.0, -1.0), ..blank(HudKind::Hotbar) },
    );
    // Two rows of four, the upper one by a slot and a padding higher.
    let list = s.draw(&mut hud, &state());
    assert_eq!(items(&list), [rect(92, 496, 48, 48), rect(260, 548, 48, 48)]);
}

#[test]
fn order_flags_and_hiding() {
    let s = Setup::new(100, 100);
    let mut hud = Hud::default();
    let at = |z, t: &str| HudElement { z_index: z, ..image_element(t) };
    hud.add(10, at(5, "c.png"));
    hud.add(11, at(0, "a.png"));
    hud.add(12, at(0, "b.png"));
    // An id in use is not overwritten.
    hud.add(11, at(0, "no.png"));
    let order =
        |hud: &mut Hud| images(&s.draw(hud, &state())).iter().map(|i| i.0.to_owned()).collect::<Vec<_>>();
    assert_eq!(order(&mut hud), ["a.png", "b.png", "c.png"]);
    // A new element takes the freed place.
    hud.remove(11);
    hud.add(13, at(0, "d.png"));
    assert_eq!(order(&mut hud), ["d.png", "b.png", "c.png"]);

    hud.change(12, HudChange::Hideable(false));
    hud.toggle_hud(0);
    let list = s.draw(&mut hud, &HudState { crosshair: true, ..Default::default() });
    assert_eq!(images(&list).len(), 1);
    // Besides it only the notice about it.
    assert_eq!(texts(&list)[0].0, "HUD hidden");
}

#[test]
fn a_compass_without_size_ends_the_hud() {
    let s = Setup::new(100, 100);
    let mut hud = Hud::default();
    hud.add(1, HudElement { text: "a.png".into(), ..blank(HudKind::Compass) });
    hud.add(2, HudElement { z_index: 1, ..image_element("b.png") });
    assert!(s.draw(&mut hud, &state()).is_empty());
}

#[test]
fn compass_modes() {
    let s = Setup::new(800, 600);
    let mut hud = Hud::default();
    hud.add(
        1,
        HudElement {
            text: "strip.png".into(),
            size: Vec2::new(200.0, 20.0),
            scale: Vec2::ONE,
            dir: 2,
            ..blank(HudKind::Compass)
        },
    );
    // Looking along -X the picture is shifted by a quarter turn: 720 wide tiles of
    // 360x10 at height 20, centred at -360.
    let looking_west = HudState { camera_yaw: 90.0, ..state() };
    let list = s.draw(&mut hud, &looking_west);
    // The angle is -270, a shift of -540 to -900; the tile covering the element's left
    // edge at -100 starts one width further right.
    let shown = images(&list);
    assert_eq!(shown, [("strip.png", rect(-900 + 720, -10, 720, 20), None)]);
    assert!(matches!(&list[0], DrawCmd::Clip(Some(c)) if *c == rect(-100, -10, 200, 20)));

    hud.change(1, HudChange::Dir(1));
    let list = s.draw(&mut hud, &looking_west);
    assert!(matches!(&list[0], DrawCmd::Image { rotation, .. } if *rotation == 270.0));
}

#[test]
fn waypoints_and_inventory() {
    let s = Setup::new(800, 600);
    let mut hud = Hud::default();
    hud.add(
        1,
        HudElement {
            name: "home".into(),
            text: " m".into(),
            number: 0x00ff00,
            world_pos: Vec3::new(3.0, 4.0, 0.0),
            offset: Vec2::new(2.0, 1.0),
            align: Vec2::new(1.0, 1.0),
            ..blank(HudKind::Waypoint)
        },
    );
    // Everything projects to a quarter right of and above the middle.
    let projection = |p: Vec3| ClipPoint { x: 1.0, y: 1.0, w: if p.x > 0.0 { 4.0 } else { -1.0 } };
    let looking = HudState { projection: &projection, player_pos: Vec3::new(0.0, 0.0, 10.0), ..state() };
    let list = s.draw(&mut hud, &looking);
    let line = FONTS.line_height(FONTS.default_font()) as f32;
    // Distance from (0, 0, 1) to (3, 4, 0) is the square root of 26.
    assert_eq!(
        texts(&list),
        [
            ("home", Vec2::new(502.0, 226.0), Color(0xff00ff00)),
            ("5 m", Vec2::new(502.0, 226.0 + line), Color(0xff00ff00)),
        ]
    );
    hud.change(1, HudChange::Item(1001));
    assert_eq!(texts(&s.draw(&mut hud, &looking))[1].0, "5.099 m");
    hud.change(1, HudChange::WorldPos(Vec3::new(-1.0, 0.0, 0.0)));
    assert!(s.draw(&mut hud, &looking).is_empty());

    hud.remove(1);
    hud.add(
        2,
        HudElement {
            text: "main".into(),
            number: 2,
            item: 1,
            dir: 2,
            offset: Vec2::new(100.0, 10.0),
            align: Vec2::new(1.0, 1.0),
            ..blank(HudKind::Inventory)
        },
    );
    assert_eq!(items(&s.draw(&mut hud, &state())), [rect(104, 14, 48, 48)]);
}

#[test]
fn numbers_as_streams_print_them() {
    for (v, s) in [(0.0, "0"), (12.3, "12.3"), (100.0, "100"), (1234567.0, "1.23457e+06"), (0.00001, "1e-05")]
    {
        assert_eq!(c_float(v), s);
    }
}

#[test]
fn text_lines_colour_and_alignment() {
    let s = Setup::new(1000, 600);
    let mut hud = Hud::default();
    hud.add(
        1,
        HudElement {
            text: "ab\nabcdef".into(),
            number: 0x102030,
            pos: Vec2::new(0.5, 0.5),
            offset: Vec2::new(0.0, 20.0),
            ..blank(HudKind::Text)
        },
    );
    let list = s.draw(&mut hud, &state());
    let font = FONTS.default_font();
    let line = FONTS.line_height(font);
    let width = |t: &str| FONTS.width(font, t.chars());
    let at = |x: i32, y: i32| Vec2::new(x as f32, y as f32);
    let top = 300 - line + 20;
    let color = Color(0xff102030);
    assert_eq!(
        texts(&list),
        [
            ("ab", at(500 - width("ab") / 2, top), color),
            ("abcdef", at(500 - width("abcdef") / 2, top + line), color),
        ]
    );
}

#[test]
fn crosshairs_status_and_chat() {
    let mut s = Setup::new(1280, 720);
    let mut hud = Hud::default();
    let fills = |list: &DrawList| {
        list.iter()
            .filter_map(|c| match c {
                DrawCmd::Fill { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let list = s.draw(&mut hud, &HudState::default());
    assert_eq!(fills(&list), [rect(630, 360, 21, 1), rect(640, 350, 1, 21)]);
    let pointing = HudState { pointing_at_object: true, ..Default::default() };
    // An X with arms of 8 pixels.
    assert_eq!(fills(&s.draw(&mut hud, &pointing)).len(), 34);

    hud.show_status("Fog enabled", 0);
    s.now = 750;
    let chat = crate::text::EnrichedString::plain("<a> hi");
    let list = s.draw(&mut hud, &HudState { recent_chat: Some(&chat), ..state() });
    let shown = texts(&list);
    assert_eq!(shown[0], ("<a> hi", Vec2::new(10.0, 5.0), Color::WHITE));
    // A quarter of the way down a quadratic fade, 150 above the bottom.
    assert_eq!((shown[1].0, shown[1].2), ("Fog enabled", Color::WHITE.with_alpha(191)));
    let size = FONTS.dimension(FONTS.default_font(), "Fog enabled".chars());
    assert_eq!(shown[1].1, Vec2::new(((1280 - size.x) / 2) as f32, (570 - size.y) as f32));
    s.now = 1500;
    assert!(texts(&s.draw(&mut hud, &state())).is_empty());
}

#[test]
fn name_tags_shrink_with_distance() {
    let s = Setup::new(800, 600);
    let mut hud = Hud::default();
    let tag = Nametag {
        text: "bob".into(),
        color: Color::WHITE,
        background: None,
        font_size: None,
        scale_with_distance: true,
        pos: Vec3::ZERO,
    };
    let projection = |_| ClipPoint { x: 0.0, y: 0.0, w: 70.0 };
    let tags = [tag];
    let list = s.draw(&mut hud, &HudState { projection: &projection, nametags: &tags, ..state() });
    // 40 units past the near distance halve 51 and round to 26.
    assert!(list.iter().any(|c| matches!(c, DrawCmd::Text { size, .. } if *size == 26.0)));
    let font = FONTS.font(crate::font::FontSpec { size: Some(26), style: Default::default() });
    let extent = FONTS.dimension(font, "bob".chars());
    let (x, y) = (400 - extent.x / 2, 300 - extent.y / 2);
    assert!(list.iter().any(|c| matches!(c, DrawCmd::Fill { rect: r, colors }
        if *r == rect(x - 2, y, extent.x + 4, extent.y) && colors[0] == Color::argb(50, 50, 50, 50))));
}

#[test]
fn coordinates() {
    let s = Setup::new(800, 600);
    // Standing on the node at height 10, half a node to the west of the middle.
    let at = Vec3::new(-0.4, 10.5, 200.0) * ruanti_types::BS;
    let list = s.draw(&mut Hud::default(), &HudState { coordinates: true, player_pos: at, camera_yaw: 90.0, ..state() });
    let texts: Vec<_> = list.iter().filter_map(|c| match c {
        // The other one is its shadow.
        DrawCmd::Text { text, color, .. } if color.a() == 255 => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(texts.join(" "), "X 0  Y 11  Z 200  West -X");
}
